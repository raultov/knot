# Changelog

All notable changes to **knot** are documented here, ordered from most recent to oldest.
For the upcoming roadmap see [README.md → Upcoming](README.md#-roadmap).

---

## Unreleased

- **Changed(performance)**: With fastembed 9 (#319), a full index of 10,000 entities peaks at 0.6 GiB of memory instead of 1.3 with the default model, and at 1.2 GiB instead of 1.9 with BGE-base. On 16 cores it takes 55 s instead of 68, and 274 s instead of 331. fastembed 9 has the threads of the model spin while they wait for work, which took twice the time there: knot turns it off. The vectors are the same: no new index is needed for it. A search takes the same time.
- **Fixed(download)**: A model download that was cut off failed the run (#319). It is now tried again up to three times, and goes on where it stopped.
- **Fixed(download)**: Behind a proxy that inspects TLS, the model could not be downloaded since v1.10.0, not even with `KNOT_CUSTOM_CA_CERTS`. It can, with that setting on Linux and with the CA in the certificate store of the system on macOS and Windows.
- **Fixed(rust)**: Since v1.41.0, a call on a value whose type its file does not tell was lost when only a library, indexed as another repository, has a method of that name (#320). With `let client = BidiClient::connect(&url).await?;`, nothing linked `client.status()` to the `status` of bidi-lite, and `knot callers` said that it may be unused. Such calls are linked again, never when two types have the method. Between five repositories, 1,756 calls are linked instead of 1,530.
- **Fixed(incremental)**: After an edit of a class, a call on a variable named after it stayed on its former superclass (#313). With `class BigDisk extends Load` edited to `extends Save`, `bigDisk.fetch()` in a file that writes no type called `Load.fetch` until a `--clean`, and so it did when `BigDisk` was added or deleted. Only Rust was right, since v1.41.1. An incremental run now binds such files again in every language. On 450 such edits in 22 repositories it reads 1% more files, in the same time.
- **Fixed(incremental)**: Calls also stayed on the former superclass when the class gets it through something else than its name: a module that exports all of another (`export * from "./load"`), a class without a name (`export default class extends Load {}`), another repository, or an import edited to a class of the same name (`import save.Base` for `import load.Base`).
- **Fixed(k8s)**: What a CronJob, a Pod or a `projected` volume uses looked unused (#314): the ConfigMaps and Secrets they mount had no reference, nor had the Service of the `defaultBackend` of an Ingress. They have it now, and a CronJob and a Pod tell their containers and images, as a Deployment does.
- **Fixed(k8s)**: A ConfigMap, a Secret or a Service added in a file of its own had no reference from the resources already indexed until a `--clean`.
- **Fixed(config)**: A `tsconfig.json` with a comment or a trailing comma, which TypeScript accepts, was left out of the index, and nothing said so (#315). Of 885 such files of packages and projects, 882 are read instead of 327. A JSON file that still cannot be read is named in a warning, with the line of the error.
- **Fixed(vcl)**: An ACL or a probe declared in another file looked unused (#316): `client.ip ~ purgers` was linked only to an ACL of its own file. Each name is now looked for in every file, among the declarations of its kind, and the nearest one is taken.
- **Fixed(vcl)**: A call of a VMOD counted only at the top of a subroutine, not in the condition or the body of an `if`, in a `return` nor in an argument (#318). It counts wherever it is written, and goes to the VMOD that the file imports, under an alias or through an object too: `std.log()` could be linked to the `log` of another one.
- **Fixed(vcl)**: The comments that start with `#` were read as code. In the `example.vcl` that Varnish ships, `vcl_backend_response` and `vcl_deliver` were not indexed, and a file with the word `error` in a comment or a string was taken for one of Fastly and left out. A comment right before the closing brace of an ACL, a backend or a probe hid the declaration after it.
- **Fixed(vcl)**: Nearly every entity of a VCL file was shown at the first line.
- **Fixed(helm)**: `{{ .Values.port -}}` was indexed as a variable named `port -` (#317). The `-` of `-}}` is no longer part of it. `.Release.Name` has its dot back: `helm:template:<chart>.Release.Name`.
- **Changed(build)**: Building knot takes Rust 1.94, the minimum of fastembed 9.
- **Changed(ci)**: The jobs of a release that ran on `ubuntu-22.04`, which GitHub retires in April 2027, run on `ubuntu-24.04`. The Linux binaries were built there already.
- **Test**: `run_k8s_helm_e2e.sh` for the resources that CronJobs, Pods and `projected` volumes name and for the trim markers, `run_config_e2e.sh` for a `tsconfig.json` with comments, `run_varnish_e2e.sh` for the other files and the VMODs, `run_incremental_e2e.sh` Tests 47 and 48 for the superclasses, `run_cross_repo_dep_e2e.sh` for the methods of a dependency, and `run_index_lifecycle_e2e.sh` Test 40 for the downloads.
- **Upgrade**: Index with `--clean` every repository with Varnish files, Kubernetes manifests or Helm charts, those with a `tsconfig.json` that has comments, and each Rust repository that depends on another one, if v1.41.0 or v1.41.1 indexed any of its files. An incremental run gives the fixes to the files it re-indexes only.
- **Library**: `EmbedModelChoice::model`, `text_init_options` and `with_legacy_tokenization` use types of fastembed 9: a crate that names them must move to it too. `DeclarationExt::declared_types` takes several repositories, and its supertypes are now `Supertype`. Also new: `EntityMappings::associated_functions` and `VMOD_RECEIVER`.

---

## v1.41.1

- **Fixed(csharp)**: A name alone in a pattern, `x is Limit` or `case Limit:`, was taken for a class even when it is a constant of another file (#307). With `using static Qa.Shared.Limits;`, or in a subclass of the class declaring `Limit`, the reference went to an unrelated `Qa.Billing.Limit`, and the constant looked unused. It goes to the constant or the type of the innermost scope that has one, as in C#. A name before `&&` or `||` (`x is Circle && y`) is read too: ILSpy has 118 more references, jellyfin 82 and EF Core 34.
- **Fixed(csharp)**: An alias of a type that its outer type does not declare stopped the whole run: `using Deep = Qa.Outer.Missing.Deep;` with a call `Deep.Make().Go()`, as when a generator writes the rest of `Outer`.
- **Fixed(rust)**: After an edit of an `impl` block, a call on a variable named after its type stayed on the old trait (#308). With `impl Load for Disk` replaced by `impl Save for Disk`, `disk.fetch()` in a file that names neither `Disk` nor the trait called `Load::fetch` until a `--clean`. An incremental run now binds such files again when a type gains or loses a trait, when its `Deref` target, the type an alias names or a supertrait changes, and when a trait is implemented for any type or for a primitive one such as `str`. An edit that only adds a method reads no more files than before.
- **Fixed(build)**: A `build.gradle.kts` was only a Kotlin source, so a repository built with the Kotlin DSL, the default of new Gradle builds, was linked to no other (#309). `knot deps` found nothing in either direction, and `knot callers` said that what its consumers call may be unused. Its project, dependencies, plugins and tasks are now read as those of a `build.gradle`, in any mix of the two languages, and its functions keep their callers. A `core/core.gradle.kts`, named after its directory, is read so too. A `build.gradle` also gives the plugins of `apply plugin:`, the tasks of `tasks.register` and `tasks.create`, and the dependencies in `platform(...)` or over several lines: 165 entities in Kafka instead of 41.
- **Fixed(build)**: The `group` and the `version` that `gradle.properties` gives a Gradle project were not read (#310). A project that sets them nowhere else, as Kafka does, was indexed as `unknown:<name>`: no dependency on it was linked, and `knot callers` said that what other repositories call may be unused. What no build file sets now comes from the `gradle.properties` beside the build file, else from the one at the root of the build. `GROUP` and `VERSION_NAME`, which some publishing plugins read, do not count. An edit of the file alone is followed, in watch mode too.
- **Fixed(build)**: A dependency that a Gradle build file takes from the version catalog, `implementation libs.nacos.client`, was not indexed (#309). It is now the library that `gradle/libs.versions.toml` declares, a bundle is each of its libraries, and `alias(libs.plugins.boot)` is the plugin. reactor-core has 71 dependencies instead of 5. A catalog of another name, or one that a settings file declares, is not read.
- **Fixed(deps)**: A dependency that only a test fixture or an example declares counted as one of the repository (#311). With lodash indexed beside it, knot depended on lodash because of a `package.json` in its tests. `knot deps` no longer lists it, in either direction: the JSON leaves it out, and the text names it in a line of its own. The calls made from the fixture stay linked, but what the fixtures of a library depend on no longer counts for the repositories using it. A repository that holds examples alone keeps their dependencies.
- **Fixed(ci)**: The performance job could not fail (#312): its baseline held zeros, every suite indexed the same file of 37 entities, and it looked for times that knot never logs. It now times each commit against the last release, in turns on the same runner and databases: the fixtures of Rust, Java, Kotlin and Python, and a part of knot's own sources with about 1,250 entities. It fails when the median of a suite takes over 20% and 1 s longer, or over 15% and 100 MiB more memory. v1.40.0 against v1.41.0 fails, with 2.8 times the time and 7.2 times the memory (#306). By hand: `tests/benchmark_e2e.sh --base <dir>`, then `scripts/compare_perf_metrics.sh <dir>`.
- **Test**: `run_csharp_e2e.sh` for the patterns on constants, `run_incremental_e2e.sh` Test 46 for the traits of Rust types, `run_build_systems_e2e.sh` Test 28 for a `build.gradle.kts`, and `run_cross_repo_dep_e2e.sh` for the Gradle builds in Kotlin, `gradle.properties`, the version catalog and the dependencies of fixtures and examples.
- **Upgrade**: Index with `--clean` every repository with a Gradle build, in Kotlin above all, and every one in C#. An incremental run gives the fixes to the files it re-indexes only. A dependency that only fixtures declare is corrected at the next run of either side, even with no file changed.
- **Library**: `RepoQueryExt::find_dependency_edges`, which returns the new `RepoDependency`, takes the place of `find_direct_dependencies`, `find_repo_dependencies`, `find_repo_dependents` and `traverse_depends_on`. `UpsertExt::upsert_repo_dependency` takes `by_fixtures`. Also new: `RepoQueryExt::find_manifests`, `BuildDependencyRow::manifests`, `cli_tools::describe_deps` and `ReferenceIntent::PatternReference`. `discover_files` and `is_supported_file` count `gradle.properties` and `libs.versions.toml` without configuration files.

---

## v1.41.0

- **Changed(performance)**: The embedding model ran the 128 entities of a batch together, each padded to the longest of them, so most of its work was padding (#306). It now runs at most 16 at a time, those of like length together, with fastembed 8.2. On 16 cores, a full index of 1,942 entities takes 18 s instead of 62, and 1.2 GiB of memory instead of 8.3. With `KNOT_BATCH_SIZE=64`, as in `.env.example`, there was less padding to save: it takes about 0.6 of the time, and 1.3 GiB instead of 4.3. The vectors are the same: no new index is needed for it. A search takes the same time.
- **Fixed(index)**: An `.ignore` file in a directory above a repository, such as the `~/.ignore` that some keep for ripgrep, left files of the repository out of the index, and a run took out those already indexed (#295). Only the ignore files of the repository count now, as was already so for `.gitignore`, also when a directory inside it is indexed.
- **Fixed(index)**: In a class whose name is too long for Neo4j, the calls to its own methods were lost when another class had a method of the same name, and in C++ could go to that class (#305). So were those from other files and subclasses. A name of more than 2,000 bytes is now shortened wherever it is written, so its edges are those of a short name, in every run.
- **Fixed(deps)**: Only a dependency on the root artifact of another repository linked to it, not one on a module (#296). Dubbo declares `nacos-client`, a module of Nacos: `knot deps dubbo` listed nothing, and `knot callers` said that what it calls may be unused. A Maven module, a Gradle subproject, a member of an npm or Cargo workspace and any NuGet package now link to their repository. When several build the same one, the consumer comes first, then the repository known by it, then the one with the manifest nearest to its root. Fixtures, examples and nested private npm packages do not count.
- **Fixed(build)**: A Gradle subproject without a `group` was indexed as `unknown:<name>`. It has the one that `subprojects` or `allprojects` sets in a `build.gradle` above it.
- **Fixed(rust)**: In a package with `src/lib.rs` and `src/main.rs`, a call in the binary to its own function went to the library's function of the same name (#297), and the one of `main.rs` looked unused. The library and each binary, those of `src/bin` included, now use what they declare: functions, types, macros, trait implementations and methods. In rustfmt, 231 wrong references to the `Config` of a binary are gone.
- **Fixed(rust)**: Calls, types and trait implementations written through a raw identifier, `crate::r#type::parse()`, were lost when another module declares the same names (#302). `r#type` and `type` are now one name: `fn r#match()` is indexed as `match`, and `knot callers` takes either spelling.
- **Fixed(rust)**: After an edit of a `pub use`, files that get their names through another one kept their old edges (#303). With `pub use prelude::*;` in `lib.rs`, a `prelude.rs` that re-exports `beta` instead of `alpha` left the callers of `open` on `alpha::open` until a `--clean`. An incremental run now follows re-exports at any depth, with globs, renames, macros and other crates of the workspace, and reads again only the files whose names lead elsewhere.
- **Fixed(rust)**: In the `else` of an `if let`, a call on a variable that the pattern hides went to the type of the pattern, or had no edge (#304). With `p: &Pcm`, `if let Some(p) = ring { 0 } else { p.size() }` calls `Pcm::size`, and so does the condition of an `else if`.
- **Fixed(csharp)**: A `using static` written inside a namespace was not read from there: in `Qa.Orders.Setup`, with `using static Topology.Helpers;`, the call `Link()` could go to `Other.Topology.Helpers` (#298). It goes to the class that the namespace leads to, or to none when the repository does not have it, and so do the methods handed over and the nested types. The `using`s under an `#if` are read too.
- **Fixed(search)**: An identifier was looked for by name only in lowercase or capitalized (#299). Beside other words, `zorbifyLedger`, `HTTPServer2` or `refund_order` could be missing from the results. Each is looked for as the query writes it, `LookupMaps::build` too: of 280 such queries, 254 return it among the first five results, where 114 did.
- **Fixed(search)**: Only the first four words of a query were looked for by name (#300). The fifth is too, unless it names more than three entities, as `socket` does in an HTTP client. Of 104 queries whose fifth word is a name in lowercase, 64 return it among the first five results, where 40 did. Of 210 descriptions of up to eight words, 1 no longer returns its entity there.
- **Fixed(search)**: When more results tied than a search reads, indexing the same files again gave others (#301). The first by path, line and UUID are kept, and `knot endpoints` orders endpoints of one name by path.
- **Test**: `run_index_lifecycle_e2e.sh` Tests 36 and 39 for the long names and the ignore files, and Test 22 for the batches of the model, `run_cross_repo_dep_e2e.sh` for the modules of a repository, `run_rust_e2e.sh` Tests 61–64 and `run_incremental_e2e.sh` Test 45 for Rust, `run_csharp_e2e.sh` for `using static`, and `run_typescript_e2e.sh` for the searches.
- **Upgrade**: Index with `--clean` every repository in Rust, those in C# with a `using static` or with `using`s under an `#if`, those in Java with a class named as one it takes from a library through `import static` (`Assert` beside `org.junit.Assert.*`), those in Gradle whose subprojects take their `group` from a file above, and those with a name of more than 2,000 bytes. An incremental run gives the fixes to the files it re-indexes only. The link to the repository of a module appears at the next run of either side, and the calls into it once the consumer is indexed with `--clean` after its library.
- **Library**: `RepoQueryExt::find_dependency_candidates` takes several names, and `find_repository_by_artifact`, `delete_stale_repo_dependencies` and `delete_stale_repo_dependents` are gone. New there: `find_declared_dependencies`, `find_repository_identities`, `find_built_artifacts`, `find_direct_dependencies`, `delete_repo_dependency` and `BuiltArtifact`. `EntityMappings::rust_files` and `rust_types` have new types. Also new: `RustFileFacts::targets`, `RustFile`, `TraitImplInputs::members`, `DeclarationExt::rust_files`, `RustFiles`, `DeclaringFile`, `ImportScope::static_usings` (C# no longer fills `static_wildcards`) and `MAX_INFERENCE_BATCH`. `rank::significant_query_tokens` returns up to five words, and `discover_files` nothing for the path of a regular file.

---

## v1.40.0

- **Fixed(jvm,csharp)**: When several modules of a repository declare a class of the same package and name, or several projects in C#, the edges of all of them went to the first by path (#289). The calls that `orders` makes to its own `Service` were listed under that of `billing`, and what this `Service` inherits looked unused. Calls, superclasses, interfaces, overrides and references now go to the class of the own module, else to that of the nearest one, in any run. A method that only the class of another module has gets no edge, and in C# a class no longer holds (`CONTAINS`) the members of its namesakes in other projects. Edges to the class of another module where the own one declares it too:

  | Repository | 1.39.4 | now |
  |---|---|---|
  | Grails (Groovy, Java) | 7,698 | 0 |
  | EF Core (C#) | 3,377 | 7 |
  | Keycloak (Java) | 3,272 | 0 |
  | Baeldung tutorials (Java) | 2,186 | 0 |
  | ktor (Kotlin) | 1,056 | 124 |
  | Dubbo (Java) | 711 | 0 |
  | Nacos (Java) | 215 | 0 |

  Those left are right: in ktor, code of `jvm` uses the class or the overload that `common` declares, where `jvm` has a function of the same name; in EF Core, files under no `.csproj` use the classes of the projects.
- **Fixed(index)**: A run stopped after it wiped the repository, while another one of the same directory went on, left entities out of the index for good, and the next runs reported nothing to do (#290). The runs of a directory now wait for one another, `--watch` included, and a run says so when it waits. The lock is `.knot/index.lock`. Two directories indexed under one repository name still do not wait for one another.
- **Fixed(index)**: One name of more than 8 KB, as a paragraph written as a Markdown heading, stopped every run, and the error did not name the file (#291). The entity is indexed under the beginning of its name and a hash of the whole, with a warning that names the file.
- **Fixed(config)**: With `.env.example` copied as the README says, `KNOT_EMBED_MODEL=BGEBaseENV15` stopped every program, and once the line the error names was removed, `knot-indexer` used the collection of the other model (#292). The file no longer sets `KNOT_EMBED_DIM` nor `KNOT_QDRANT_COLLECTION`, and the runbook says to remove both from an earlier copy.
- **Fixed(config)**: `RUST_LOG` in `~/.config/knot/.env` was ignored (#293). It sets the log level of the three programs, unless the shell sets another. `.env.example` leaves it out, so that each program keeps its own: `error` for `knot`, `info` for the others.
- **Fixed(csharp)**: A `using` written inside a namespace was not read from there: in `Qa.Orders.Setup`, `using Topology;` did not bring in the types of `Qa.Orders.Topology`. When another namespace had a type of the same name, the calls and the references to it were missing, or went to the other one. MassTransit, which writes its files so, gets 3,650 more edges, 640 of them calls.
- **Fixed(csharp)**: Indexed again alone, a subclass of a `partial` class could lose the `OVERRIDES` of its methods, when another part than the first names the superclass. So could a class implementing `IStore<int>`, when `IStore<T>` extends `IStore`. Every part is read, as in a full index. Where nothing tells which of several types a name means, such a run no longer adds calls that a full index does not have.
- **Fixed(endpoints)**: Text such as `<Canary.A>` in the pattern of a path variable was replaced by the constant `Canary.A` when another file holds the path (#294). It is text.
- **Changed(performance)**: The references of a C# repository are resolved faster: in 3.4 s instead of 9.7 for EF Core, in 0.8 s instead of 3.3 for MassTransit. Those of a Java, Kotlin or Groovy one take about a fifth longer: 1.5 s instead of 1.3 for Keycloak.
- **Test**: `run_java_e2e.sh` Test 84, `run_kotlin_e2e.sh` Test 40, `run_groovy_e2e.sh` Group N, `run_csharp_e2e.sh` and `run_incremental_e2e.sh` Test 44 for the classes of several modules, `run_csharp_e2e.sh` for the `using`s and the `partial` classes, `run_index_lifecycle_e2e.sh` Tests 35–38 for the runs, the long names and the `.env` file, and `run_java_e2e.sh` for the patterns.
- **Upgrade**: Index with `--clean` every repository in C#, those holding several modules in Java, Kotlin or Groovy, and those whose routes take a pattern with a `<` from a constant of another file. An incremental run gives the fixes to the files it re-indexes only. Remove `RUST_LOG=info` from a `~/.config/knot/.env` copied from an earlier `.env.example`: it is read now, so `knot` would log its `INFO` lines, on stderr.
- **Library**: `UpsertExt::link_members` takes the new `Member`, which tells the files that may declare the type, and `members_of` returns the file of each member. New: `UpsertExt::unlink_csharp_members`, `EntityMappings::supertypes`, `DeclaredSupertypes` and `EntityKind::is_namespace`.

---

## v1.39.4

- **Fixed(endpoints)**: A constant built from those of a third file had no value in another one (#286). With `ITEMS = Base.API + "/items"` in `Paths`, `@GetMapping(Paths.ITEMS)` was listed as `/<Paths.ITEMS>`, and an HTTP client call was missing from the index or linked to another service. Each name is now looked for from the file that writes it, through as many files as it takes, what `Paths` inherits from a class of another file included. A property of the configuration that such a constant holds is read too: a route shows it as `<api.base>`, and a declarative client takes its URL from it.
- **Fixed(endpoints)**: When two modules of a repository declare a class of the same package and name, a route took its constants from the first of them by path (#287). `orders` could be listed under the paths of `billing`, and its HTTP clients linked to that service. A route or a client now has the constants of its own module, else those of the nearest one, in Java and in Kotlin, whatever files the run indexes.
- **Fixed(endpoints)**: A constant whose regular expression has a `<`, as in `{path: (?<=/).*}`, had no value (#288). Its route was listed as `/<BrowseResource.URI>`, and its HTTP client calls were lost. It has its path, without the patterns.
- **Test**: `run_java_e2e.sh` has a case for each of the three, `run_http_clients_e2e.sh` Tests 410 and 411 for the clients, and `run_incremental_e2e.sh` Tests 42 and 43 for the edits of the other files. `run_index_lifecycle_e2e.sh` Test 7 no longer reads the log of the run before, which made it fail at times on a busy machine.
- **Upgrade**: Index with `--clean` the Java and Kotlin repositories whose routes or HTTP clients are built from constants. An incremental run gives the fixes to the files it re-indexes only.

---

## v1.39.3

- **Fixed(endpoints)**: A route built from a constant of another type, `Api.BASE`, had the value of the `BASE` that its own file declares (#279). It has that of `Api`, however `Api` is named: alone, with its package or by an import under another name. What the file builds from it follows, `ROOT = Api.BASE + "/root"`, and so do HTTP clients, which could get the host of another service.
- **Fixed(endpoints)**: Two controllers of a file, each with a `BASE` of its own, were listed under the same path (#283). A constant is now the one `javac` and `kotlinc` take: that of the type naming it, or one it inherits, from another file too, else that of a type around it, else the imported one. The clients of a file each have their own as well, `@Value` fields included.
- **Fixed(endpoints)**: A constant of a type nested in another file was never found through its outer type, `ApiPaths.Items.ALL`, and was lost when its controller was re-indexed alone (#284). It has its value in every run, through any import.
- **Fixed(build)**: A `<PackageReference>` with a `VersionOverride` was indexed with the central version (#280, #281, thanks to @DBrotkatze). It has its own, and an empty version counts as none, as in MSBuild.
- **Fixed(endpoints)**: A few constants, each twice the one before, filled the memory of the indexer. One longer than a class file holds has no value.
- **Chore(deps)**: The grouped Dependabot update (#282): tokio 1.55, qdrant-client 1.21, uuid 1.30 and async-trait 0.1.95.
- **Test**: `run_java_e2e.sh` has a case for each of the forms of a constant, `run_http_clients_e2e.sh` Tests 408 and 409 for the clients, `run_incremental_e2e.sh` Test 41 for the edits of the other file, and `run_build_systems_e2e.sh` Test 27 for `VersionOverride`.
- **Upgrade**: Index with `--clean` the Java and Kotlin repositories whose routes or HTTP clients are built from constants, and those with a `VersionOverride`. An incremental run gives the fixes to the files it re-indexes only.
- **Library**: New `ImportScope::imported_member`.

---

## v1.39.2

- **Fixed(deps)**: A Maven dependency written `${project.groupId}:core` was linked to nothing (#270). An expression naming the project (`${project.groupId}`, `${project.version}`), its parent (`${project.parent.version}`) or a property of the same `pom.xml` has its value in the coordinates of the project, of its dependencies and of its plugins: `checkstyle:12.3.1` where it was `checkstyle:${checkstyle.version}`. A property that only a parent POM declares stays as it is written.
- **Fixed(deps)**: The `group` or the `version` a task sets above those of the project in a `build.gradle` was taken for the project's, whose consumers were not linked (#273). Only what the project sets counts, in `allprojects`, an `if` or a `try` too, and what `subprojects` sets when nothing else does.
- **Fixed(deps)**: The dependencies of some targets alone, `[target.'cfg(unix)'.dependencies]` in a `Cargo.toml` (#276), and the `optionalDependencies` of a `package.json` (#277) were not dependencies. Their signature tells them from the others: `target: cfg(unix)`, `scope: optional`.
- **Fixed(build)**: A Maven plugin without a `groupId` was not indexed (#271). It is one of `org.apache.maven.plugins`.
- **Fixed(build)**: The `<Version>` nested in a `<PackageReference>` was shown as the version of the project, and the package had none (#278). It is that of the package, in a `Directory.Packages.props` too, and what identifies a project is read from its `<PropertyGroup>`s alone.
- **Fixed(endpoints)**: A comment in a mapping annotation hid the endpoint or was part of its path (#272). `@GetMapping(/* don't cache */ "/owners")` is `GET /owners`, in Spring and in JAX-RS, in Java and in Kotlin, and a comment in the value of a constant is left out as well.
- **Fixed(endpoints)**: `@GetMapping("/$metadata")` was listed as `/<metadata>` (#275). A `$` stays in the path in Java, and in Kotlin where it starts no template: `\$`, `${'$'}` and `$$"…"` are read, in the attributes and the URLs of HTTP clients too. A property of the configuration, `"${api.base}/x"`, is still listed as `/<api.base>/x`.
- **Fixed(endpoints)**: A Java route built from a top-level constant of Kotlin, `@GetMapping(RoutesKt.ITEMS)`, was listed as `/<RoutesKt.ITEMS>` (#274). It has the value of the constant, also through `import static` or with a class named by `@file:JvmName`, and follows the Kotlin file on incremental runs.
- **Test**: `run_cross_repo_dep_e2e.sh` and `run_build_systems_e2e.sh` Tests 25–26 have a case for each of the manifests, `run_java_e2e.sh`, `run_http_clients_e2e.sh` Test 407 and `run_incremental_e2e.sh` Test 40 for the endpoints.
- **Upgrade**: Index with `--clean` the repositories whose manifests or routes have one of the forms above. An incremental run gives the fixes to the files it re-indexes only.
- **Library**: `HttpLinkExt::application_path_decorators` gives the language of each type with its decorators.

---

## v1.39.1

- **Fixed(deps)**: A Maven project that leaves its `groupId` to its `<parent>` had no build identity, so `knot deps` linked none of its consumers (#261). It has the `groupId` and the `version` of its parent when it writes none of its own.
- **Fixed(deps)**: A dependency inside a `/* … */` block of several lines in a `build.gradle` was linked as if it were live (#263). Nothing is read from a comment any more: dependencies, plugins, tasks, `group`, `version`, `rootProject.name`, and the stages and steps of a `Jenkinsfile`.
- **Fixed(deps)**: A renamed dependency was linked to the repository called like its alias, not to the one it is on. `net = { package = "acme-net" }` in a `Cargo.toml` is on `acme-net`, also when a workspace renames it for its members (#264), and `"kit": "npm:@acme/ui-kit@^1.0.0"` in a `package.json` on `@acme/ui-kit`, whose functions the files importing `kit` call (#265). The signature of the dependency tells its alias. A dependency taken with `workspace = true` has the version its workspace gives it, `serde:1.0` where it was `serde:unknown`.
- **Fixed(cli,mcp)**: With `KNOT_REPO_PATH` set, an absolute path under the current directory was read as one of the checkout, so `knot files --path` listed every file for a directory outside it (#266). The current directory is the root when `KNOT_REPO_PATH` is unset, and only then.
- **Fixed(python)**: `@router.delete("/items")` was a call of the `delete` its file declares or imports (#267). A decorator read from an object is a call on that object: `@registry.register("a")` is the `register` of the type of `registry`, and one read from a value of an unknown type is bound to nothing.
- **Fixed(python)**: The calls on the `as` name of a `with` had no caller when the `@contextmanager` is annotated with what it yields, `Iterator[Repo]` or `Generator[Repo, None, None]` (#262). Neither had those on what a method annotated `-> Self` returns, when another class has a method of that name (#268).
- **Fixed(python)**: What one function imports was seen by the whole file, and hid what the module or another function imports under the same name (#269). It is known in that function alone, and in those written in it.
- **Fixed(python)**: Reading an attribute of a function (`wrapper.reset`) was a reference to the `reset` that a class of its file declares.
- **Test**: `run_cross_repo_dep_e2e.sh` has a case for each of the manifests, `run_value_calls_e2e.sh` Tests 18–20 for Python, and `run_index_lifecycle_e2e.sh` Test 10 for `KNOT_REPO_PATH`.
- **Upgrade**: Index with `--clean` every repository holding Python, and those whose manifest has one of the forms above. An incremental run gives the fixes to the files it re-indexes only.
- **Library**: New constant `DECORATOR_RECEIVER`.

---

## v1.39.0

- **Fixed(js,ts)**: A method that a constructor function lacks was bound to that of another function of its file when its parent is not in the file (#253). The parent is now followed to where it is declared: through imports and `require`, in a package (`util.inherits(Valve, events.EventEmitter)`), through the variables holding it and, between scripts, by its global name. `valve.run()` is bound to the `run` it inherits, wherever that is, or has no edge; only a parent the file does not tell (`util.inherits(Valve, make())`) leaves the method looked for by its name. What a prototype is given (`Object.assign(Valve.prototype, base)`, `$.extend(…)`) hides what it inherits, and a method of an object nested in it is none of its function.
- **Fixed(js)**: A script using the name of a Python class (`new Tank().spin()`) was bound to the methods of that class.
- **Fixed(callers)**: `knot callers Motor.boost`, the dotted name of a method of Objective-C without arguments, found nothing (#254).
- **Fixed(cli,mcp)**: `knot files --path .` listed nothing, and neither did the absolute path of the root, given to `knot search` too (#255). Both restrict nothing now, in the tools of the MCP server as well.
- **Fixed(mcp)**: `list_repo_dependencies` answered a blank `repo_name` as a repository that is not indexed (#256). It is an error, as in the other tools.
- **Fixed(objc)**: A method with a name of one or two letters and no space around it was indexed under its type, `- (void)go;` as `void` (#257).
- **Fixed(objc)**: A message with `i++`, `i--` or `1.` before another part of its selector had no `CALLS` edge (#258).
- **Fixed(objc)**: The methods after an `#if` and an `#else` that each open a brace were not indexed (#259).
- **Fixed(objc)**: Only the first name of `@property int width, height;` was indexed (#260).
- **Fixed(index)**: An incremental run could give the callers of a method to another one of its file with the same name and signature, as the methods of two objects may have, when lines were added above them or the objects changed places. With a thousand of them, it ran out of the memory of Neo4j.
- **Test**: One E2E case or more per issue: `run_value_calls_e2e.sh` Test 17, `run_objc_e2e.sh`, `run_index_lifecycle_e2e.sh`, `run_repo_scope_e2e.sh` and `run_incremental_e2e.sh` Tests 38–39.
- **Upgrade**: Index with `--clean` every repository holding JavaScript, TypeScript or Objective-C. An incremental run gives the fixes to the files it re-indexes only.
- **Library**: New fields: `IncomingEdge::homonyms`, `IncomingEdge::place`, `Declaration::place`.

---

## v1.38.0

- **Added(objc)**: Objective-C and Objective-C++ (#244): `.m`, `.mm` and the headers holding Objective-C. Classes, protocols, categories, methods and properties are entities (`objc_class`, `objc_protocol`, `objc_category`, `objc_method`, `objc_property`), and messages, property accesses, `@selector`s, superclasses and protocols are edges, across Objective-C, C and C++. A method is named by its selector, `Motor::startWithSpeed:`, with the `::` of the other C languages; `knot callers` takes `Motor.startWithSpeed:` too. On the sources of AFNetworking, SDWebImage, fmdb and ComponentKit, 790 files, less than 0.03 % of the bytes are not read. A header holding Objective-C used to be read as C or C++. MATLAB files, which have the extension `.m` too, declare nothing.
- **Fixed(csharp)**: A type found through a `using` was bound to a type of the same name in TypeScript, Python or C++ (#245). A type is now looked for among those of the languages the file can use, in every language.
- **Fixed(js,ts)**: A method an object or a constructor function lacks was bound to that of another object of its file (#246). It is that of what the object is made of (`{ ...base }`) or of the prototype it inherits (`Object.create`, `util.inherits`), or no edge.
- **Fixed(js,ts)**: `p.store.open()`, on an object in a class field, had no caller when it is written in the file of the class (#247).
- **Fixed(cli)**: A `|` in a repository name or in a file path ended the cell of the Markdown tables of `knot repos`, `knot files` and `knot endpoints` (#248).
- **Fixed(mcp)**: A `repo_name` holding no name (`""`, `[""]`, `[" "]`, `[","]`) answered from every repository (#249), and a filter that is no string (`path: ["api"]`) was ignored (#250). Both are errors.
- **Fixed(mcp)**: `list_repo_dependencies` said it returns JSON, and `list_files` and `list_endpoints` listed columns they do not have (#251).
- **Docs**: The README said that the functions of an object, those of a prototype and JSX components get no edge; they do since 1.37.0 (#252).
- **Test**: New suite `run_objc_e2e.sh`; `run_value_calls_e2e.sh` Tests 15–16, `run_incremental_e2e.sh` Test 38 and `run_repo_scope_e2e.sh` Group J.
- **Upgrade**: Index with `--clean` every repository holding JavaScript, TypeScript or C#, and those whose headers hold Objective-C. An incremental run adds the `.m` and `.mm` files, and gives the fixes to the files it re-indexes only.
- **Library**: New `EntityKind`s: `ObjcClass`, `ObjcProtocol`, `ObjcCategory`, `ObjcMethod`, `ObjcProperty`. `RepoScope::from_json` refuses a value holding no name.

---

## v1.37.0

- **Fixed(calls)**: The type of a field or of a return value written in another file was not followed, nor the items of a container (#235). `r.getUsage().total()` calls the `total` of the type `getUsage` returns, whatever other types declare one, and `o.log.info()`, `all[0].info()`, `all.forEach((it) => it.info())` and `for (var u : r.getAll()) u.total()` the method of the member or of the item. Inherited members, properties and their getters, constants and functions imported from another file, and C# `partial` classes are followed too, in every language but Rust. A value of a type of a library is no longer taken for one of the repository. Edges of 1.36.0 and now:

  | Repository | `CALLS` edges, 1.36.0 | now |
  |---|---|---|
  | spring-ai (Java) | 53,215 | 57,134 |
  | okhttp (Kotlin) | 22,373 | 24,961 |
  | esphome (C++, Python) | 65,509 | 68,956 |
  | nextflow (Groovy) | 27,779 | 28,548 |
  | LlamaFactory (Python) | 2,223 | 2,381 |

  Not followed: a member of a type of another repository, a library indexed as a dependency included.
- **Fixed(callers)**: A function handed over as a value (`register(handle)`) had no edge in C, C++, C#, Kotlin, Python and Rust (#237). It has a `REFERENCES` one, also when it is given to a field, an event (`bus.Done += OnDone`), a list or the caller.
- **Fixed(js,ts)**: The arrow functions of an object, those given to a prototype and `declare function` were no entities, and what they call was called by the constant holding them (#236). A function given as a JSX attribute (`onClick={onSave}`) has its edge. A method of an object that is a class field is `Page.store.open`; it was `Page.open`.
- **Fixed(cpp)**: A `typedef` or a `using` name of a header was not followed in the files including it (#240). A function of K&R C without a type had no entity, and the assembler of a header took the functions after it: in the headers of Linux 7.0, 137 functions and 130 macros more are found.
- **Fixed(rust)**: A method called on a value of another crate was bound to the only type of the repository declaring one of that name (#238). The type of what a function, a field or a container of the file gives is now read.
- **Fixed(kotlin)**: The members of an object expression were named after the class around it, and their calls were also given to the function around (#239). They are `qb.Page.start.<anonymous@5>.run`, and alone in calling what they call.
- **Fixed(index)**: An incremental run kept the callers of a method moved between two factories of one JavaScript or TypeScript file (#242).
- **Fixed(storage)**: Of two runs started at once on a Qdrant collection that does not exist, one failed (#241). It uses the collection the other created.
- **Fixed(config)**: A YAML or JSON key holding a dot was named after what follows it: `1.10` was `10` (#243). Its name is the whole key.
- **Test**: One E2E case or more per issue: `run_value_calls_e2e.sh` Tests 8–14, `run_incremental_e2e.sh` Tests 36–37, `run_config_e2e.sh` Test 11 and `run_index_lifecycle_e2e.sh` Test 34.
- **Upgrade**: Index with `--clean` every repository holding source code, and those indexed with `--include-config-files`. An incremental run gives the fixes to the files it re-indexes only, and the types an unchanged file writes are not known until it is indexed again. FQNs change: the members of a Kotlin object expression and of an object in a JavaScript or TypeScript class field.
- **Library**: New fields: `ParsedEntity::value_types`, `ResolutionEntity::value_types`, `StoredEntity::value_types`. New item: `ReferenceIntent::PassedFunction`. `DeclarationExt` has a new method, `told_types_in_files`.

---

## v1.36.0

- **Fixed(java,kotlin)**: `super.m()` written in an override of `m` was bound to that override, so the method above lost its caller (#221, #227). It now starts above the class, or at the type it names (`Left.super.m()`, `super<Left>.m()`, `super@Outer.m()`), and is bound to nothing when no indexed supertype declares `m`, where it used to reach any type that does.
- **Fixed(kotlin)**: `repo!!.find()` lost its receiver and was bound to the caller's own `find` (#227). It binds as `repo?.find()` does.
- **Fixed(kotlin)**: `class Screen : LoginContract.View` was linked to `LoginContract`, and its methods to nothing (#226). A supertype written through its outer type or with its package is now that type, and the methods of the class override its own. An annotated, `fun`, `expect` or `external` interface was indexed as a class; it is an interface.
- **Fixed(java)**: An enum had no `IMPLEMENTS` edge to its interfaces, nor its methods an `OVERRIDES` one (#220).
- **Fixed(java,kotlin)**: `@qa.ann.Audit` and a type written with its package were linked to the type of the same name the file imports (#229).
- **Fixed(jvm,csharp)**: A method implementing the interface of a library had no `OVERRIDES` edge when the library is another repository, so `knot callers` on the interface method listed neither its implementations nor the calls made through them (#224, #225). The supertypes are now read from every repository in the scope of the run.
- **Fixed(js)**: The fields of a JavaScript class were not indexed, although those of a TypeScript one are (#222).
- **Fixed(js,ts)**: Generator functions and `#private` methods were not indexed, and the calls they make were given to `<module>` (#231). A function or a constant declared in the body of another one took the lines of the outermost, and with them all of its calls: it now has its own. The local variables of a function assigned to a constant are no longer indexed.
- **Fixed(js,ts)**: A default import was followed only under the name the class or function is declared with, in JavaScript (#230). `import Power from "./engine"` is now what `engine.js` exports by default, however the export is written, in both languages. In TypeScript it could also be a class member of the exported name, or, for a package (`import go from "react"`), what a file of that name beside the import exports: it is neither.
- **Fixed(ts)**: `import UserService from './user.service'` was bound to `user.ts` when both files exist (#232). The dots of a module's name are now part of it.
- **Fixed(web)**: `classList.add('a', 'b')` was linked to the first class only, and `className = 'a b'` to none (#223).
- **Fixed(groovy)**: A method written on one line kept its class open: the properties after it, and their accessors, were not indexed, and a script variable after the class became one of its members (#228). So did a brace in a string. The text of a `"""` block is no longer read as code either: a class or a method written in one was indexed.
- **Fixed(config)**: A YAML key that is a number or a boolean was named after its value: `0x1F` was `31`, `True` was `true` and `1.10` was `1.1` (#233). It has the text it has in the file. In the `values.yaml` of a Helm chart those keys were all named `?`, so `404` and `500` could not be told apart; they have their text too. A document with two keys of one value, `1.1` and `1.10`, or with one key written twice was not indexed at all: it is, the last value of a repeated key being kept.
- **Fixed(index)**: One file could end a whole run. A panic while parsing emptied the repository, whose data had been deleted by then, or left the run waiting for ever with one parse thread; some Kotlin files of 1 KB kept the parser busy for minutes, with gigabytes of memory, and one ending in an annotation without a last line break for ever. Such a file is now skipped with a warning, like one that cannot be parsed.
- **Fixed(config)**: A syntax error in an `application*.yml` or a `bootstrap*.yml` took a CPU for ever, even without `--include-config-files`. The documents of the file that parse keep their keys.
- **Fixed(index)**: A source file in UTF-16, or in UTF-8 with a NUL or an invalid byte, was not indexed. It is read as what it is.
- **Fixed(index)**: A file of a few hundred KB with many fields, methods or macros could take minutes: 200 s for a Java class of 490 KB, 4 s at most now for a file of that size in any language.
- **Changed(calls)**: A method called on a value is that of the type of the value, in every language. knot used to know the declared type of some variables, and looked any other call up by its name in the whole repository: `items.push(x)` was a call of the only `push` declared there. It now reads the type each field, parameter, variable and return value of a file is written with, or shown to have by what it is given (`new Repo()`, a cast, a function of the file), each in its own scope. A value whose type the file does not tell is taken for one of the type it is named after (`userRepo.find()`), then for one of the only type declaring the method, never when the standard library of the language has a method of that name (`push`, `map`, `get`, `trim`). A repository has fewer `CALLS` edges for it, and few wrong ones: opencode, in TypeScript, goes from 137,000 edges to 69,000. Judged by the compilers and by jedi, on the calls of what a repository declares:

  | Repository | Calls with an edge, 1.35.1 | now | Edges denied, 1.35.1 | now |
  |---|---|---|---|---|
  | opencode `app` (TypeScript) | 77.0 % | 90.5 % | 16.0 % | 1.3 % |
  | opencode `core` (TypeScript) | 55.1 % | 98.9 % | | |
  | spring-ai (Java) | 69.2 % | 90.7 % | 12.9 % | 8.3 % |
  | mcp-atlassian (Python) | 89.1 % | 96.4 % | | |
  | LlamaFactory (Python) | 80.3 % | 90.9 % | | |
  | knot (Rust) | 98.3 % | 98.4 % | 3.6 % | 2.4 % |
  | knot-server (Rust) | 97.7 % | 97.5 % | 0.8 % | 0.3 % |

  Not followed yet: the type of a field or of a return value written in another file (`o.log.info()` where `log` is a field of a type declared elsewhere), and that of the elements of a container.
- **Fixed(calls)**: A type parameter was the class of its name, or nothing; it is its bound. `type Users = Repo<User>`, `typealias`, `using` and `typedef` names are the type they stand for within their file. A declared name, a label or a named argument spelled as a class was a reference to it. An entity no longer refers to itself.
- **Fixed(calls)**: A builder is followed: in `Request.builder().url(u).build().send()`, `send` is a method of `Request`.
- **Fixed(calls)**: A function, a class or a constant declared in the body of a function was seen by every file. It is seen in its block only, and two functions may each have their own `helper` (JavaScript, TypeScript, Python, Kotlin, C#).
- **Fixed(js,ts)**: An import by an alias of the project or by the name of a package of the repository (`@/db`, `~/db`, `#db`, `@acme/db`, `src/db`) was looked up by name, and with several packages declaring `Button` or `useCommand` was most often bound to the wrong one. It is now the module the specifier names, a package being imported as what the `source`, `main`, `module`, `types` or `exports` of its `package.json` names, else as its index. What a package outside the repository gives is bound to nothing.
- **Fixed(js,ts)**: What a function or an object literal gives is followed: `const clock = makeClock(); clock.start()` calls the `start` that `makeClock` returns, and `api.open()` the `open` of `const api = { open() {}, stop: halt }`, `stop` being `halt`. So are destructured results (`const { copy } = useCopy()`), fields, `ReturnType<typeof makeClock>`, `as const`, `Object.freeze(…)`, objects and factories imported from another file, and a function returning what another one of its file does. `await load<T>(x)` was read as a comparison and is a call.
- **Fixed(js,ts)**: `import * as db from './db'; db.open()`, `require('./db').open()`, `export * from './store'`, `export { open as run } from './db'`, `module.exports = require('./store')` and `{ ...require('./other') }` lead to what the other module declares, through any number of modules.
- **Fixed(js,ts)**: `exports.run = function () {}`, `module.exports = function () {}`, `module.exports = Object.is || function () {}` and `export default class {}` declared nothing, and their calls were those of `<module>`. Each is a function or a class now, named `default` when it has no name.
- **Fixed(js,ts)**: The names of `export const { use: useLanguage, provider: LanguageProvider } = createContext()` and of `const [store, setStore] = createStore()` were not indexed. They are constants. A call of a constant (`const buttonVariants = cva(…)`, `const useStore = create(…)`) had no edge, so `knot callers buttonVariants` listed nobody; it has a `CALLS` edge. A constant or a field given as an argument has a `REFERENCES` one.
- **Fixed(js,ts)**: An exported function, class or constant had no docstring: the comment above `export` was lost. In TypeScript, an `id` or a class set by code (`getElementById('app')`, `classList.add('on')`) had no edge to the page nor to the stylesheet, as it has in JavaScript.
- **Fixed(python)**: `import app.codegen as cg; cg.add(x)`, `from . import db`, `from ..core import ID` and what a package gives from its modules (`from .generator import add` in `__init__.py`, `from .gen import *`) lead to the function, class or constant declared, where a name declared twice was bound to the wrong one or to none. An attribute read (`self.repo.name`) is that of the type of its receiver. A constant of a class is `P.LIMIT` (it was `LIMIT`), and a function declared in a method is no method of the class (`boom`, it was `P.boom`). A class may extend one of its own name (`class User(models.User)`). In `try: from fast import load` / `except ImportError: def load(): …`, a call of `load` is one of the function of the file when `fast` is a package outside the repository.
- **Fixed(kotlin)**: The grammar does not know some forms of the language, and one was enough to lose the classes around it, or half of the file: a member on the line of a closing brace, a function or a variable named as a soft keyword (`open(file)`, `val data`), `$$"…"` strings, context parameters, guards of `when`, `suspend` lambdas, a delegation (`by lazy { }`) before a body, annotations of a file, a negated call (`!close(1)`, read as a call of `!close`). They are now read. `companion object` members, extension functions and anonymous objects are resolved as the language does.
- **Fixed(jvm,csharp)**: A nested type extending one its outer type inherits (`class Builder extends AbstractBuilder` in a class whose superclass declares `AbstractBuilder`) was bound to any type of that name, and the calls of its methods with it.
- **Fixed(groovy)**: Declarations and calls are read from the tokens of a file, not from its lines: a declaration over several lines, several on one line, a call without parentheses, a call in a `"${…}"` string, a generic method, an annotation with arguments and a script variable are read wherever they are written. A private field has no accessor.
- **Fixed(csharp)**: The name of a property, of a namespace and of an argument was taken for a type. A type named with its namespace, or with an alias (`using R = Qa.Repo;`), is that one.
- **Fixed(c,cpp)**: What a file declares was missed or misread: a method returning a pointer or a reference (`Repo* find()`), a nested namespace (`namespace a::b`), a union, an enum and a `typedef struct` had no entity; each mention or forward declaration of a `struct` had one; `class API Repo {` was a function, and `Repo r(buffer);` a method. A `friend` function is no member, and a member defined out of its class is linked to it.
- **Fixed(cpp)**: A class had no `EXTENDS` edge to its bases, and a call of an inherited method no edge. Names are now looked up as the language does: in the class and its bases, in the namespaces around, in those the file uses, with the types of the arguments. A type that is only named (`Repo* r`) is a reference and not a call; an object made by a declaration, by `new`, by `make_unique` or in a constructor's list is a call of the constructor.
- **Fixed(c,cpp)**: Macros made files unreadable: one before a declaration (`API int open();`), as an attribute, in a string or around a block (`TEST(a, b) { … }`), an `#if` in the middle of a statement. They are now read, and a function called by the text of a macro is called by the macro. The language of a `.h` is told by its code, not by its comments.
- **Fixed(rust)**: A path is followed as the compiler does: `use` declarations in any scope, `self`, `super` and `crate`, `[lib] name`, `[[bin]] path` and `#[path]`, glob imports and `pub use` of another crate. A name that is of no crate of the index is bound to nothing: `Result`, `Error` and `spawn()` were often those of the repository. A macro call is one of a macro, never of a function of that name. A method a trait defines is named after the trait (`store::Store::describe`), and a file outside a crate has its own root.
- **Fixed(jvm)**: An apostrophe or a comma in a comment of a parameter list gave the method another arity, so its calls went to another overload.
- **Fixed(index)**: An incremental run binds again the files that use what changed under another name: through a re-export, a default export, an alias, a base class imported under another name, a package added, renamed or removed. An edited C++ class whose bases changed binds the calls of its methods again.
- **Changed(search)**: A React hook is found by that word: `useCommand` is embedded, and matched, as "use command hook".
- **Docs**: The README installs knot with `cargo install --locked`, which builds the embedding stack knot was tested with (#234). It names the package too: without it the command has failed since 1.29.0, the repository holding a second one with a binary.
- **Test**: One E2E case or more per issue, each failing without its fix: `run_java_e2e.sh` Tests 81–83, `run_kotlin_e2e.sh` Tests 38–39, `run_javascript_e2e.sh` Tests 9–10, `run_typescript_e2e.sh` (modules with dots in their name), `run_web_e2e.sh` Test 8e, `run_groovy_e2e.sh` Group M, `run_config_e2e.sh` Test 9, `run_k8s_helm_e2e.sh` Test 14 and `run_cross_repo_dep_e2e.sh` (overrides of a library's interface). `run_value_calls_e2e.sh`, new, covers the calls on values and the names followed through modules of each language, `run_incremental_e2e.sh` Tests 34–35 their incremental runs. In twelve repositories, an incremental run after random edits left the edges of a full index.
- **Upgrade**: Index with `--clean` every repository holding source code, a library before the repositories depending on it, and those indexed with `--include-config-files` whose YAML files have numbers or booleans for keys. An incremental run gives the fixes to the files it re-indexes only. FQNs change: a Rust method defined by a trait is named after the trait, a Rust file outside a crate has its own root, a Python constant of a class carries the class, a function declared in a Python method does not. A Kotlin interface indexed as a class becomes a `kotlin_interface`, and an annotated enum a `kotlin_enum`. A JavaScript or TypeScript module exporting something by default always has a `<module>` entity.
- **Library**: `SupertypeContextExt::supertype_context` takes the names of the repositories to read and returns `OutsideDeclaration`, an entity and its repository. `ImportScope::imported_names` holds default imports too, under the name `default`. New fields: `StoredEntity::is_member` and `end_line`, `ParsedEntity::scope_lines` and `given_names`, `ProjectIdentityRow::given_names`, `ResolutionContext::namespace_aliases`. New items: `ReferenceIntent::line`, `EntityKind::is_value`, `GLOBAL_RECEIVER`, `MACRO_RECEIVER`. `CrateRoot`, `RustType`, `CrateDiscovery` and `ObjectTypes` changed. `ReferenceIntent::RustPathCall` takes the place of `RustGenericPathCall`, and `collect_rust_type_references` is gone.

---

## v1.35.1

- **Added(callers,search)**: An embedder can name the repositories an answer may show, besides those of the scope (`ReferenceOptions::allowed_repos`, `SearchOptions::allowed_repos`). knot-server keeps a registry, and its answers used repositories that had left it and were still in the graph (knot-server#94): `callers` since 1.35.0 as the declaring dependency, and in every version as the callers of a declaration in scope; search in the callers, subclasses and usages it counts with each result. Such a repository is no longer looked in, crossed to reach another one, listed nor counted, and `total_targets` and `truncated` leave it out. The CLI and the MCP server answer from every repository, as before.
- **Test**: Two ignored database tests (`test_find_references_from_allowed_repositories_only`, `test_enrich_from_allowed_repositories_only`) cover a dependency and a consumer left out, and a call bound to an override in one. knot-server's `run_cross_repo_search_e2e.sh` (D2–D4) covers its routes.
- **Upgrade**: Nothing to index again. Library callers: `run_find_callers`, `run_search_hybrid_context` and `QueryExt::find_references` are unchanged; `run_find_callers_with`, `run_search_hybrid_context_with` and `QueryExt::find_references_with` are new and take the options.

---

## v1.35.0

- **Fixed(rust)**: The written type of a variable was ignored (#206). `v.len()` with `v: &Vec<u8>` or `&str` was bound to the only `len` of the repository, and `p.len()` with `p: &Pcm` to nothing once a second type declared `len`, unless the variable was called `pcm`. The type a parameter or `let` writes, or the one a constructor or struct literal shows, now decides the target, inside macro bodies too. The methods of a trait are found on the types implementing it, where the trait is in scope, and on `dyn Trait`, `impl Trait` and bounded type parameters. A function or method without `pub` is called only from its module and those below it, a call of a closure variable names no function, `x.load()` no associated function without `self`, and `std::thread::spawn` no `spawn` of the repository. A method called inside a macro body follows the same rules as outside one: on a call chain (`assert!(state.lock().await.is_ready())`) it is no longer bound by its name alone, which linked every `x.iter().len()` to the only `len` of the repository.
- **Fixed(rust)**: `use crate::prelude::Store; impl Store for Disk {}` made no `IMPLEMENTS` edge when the prelude re-exports `Store` (`pub use`) and another module declares a trait of that name (#219). A trait is now followed through the `pub use` of the repository, glob and chained ones included, and so are the types a file references or calls methods on.
- **Fixed(calls)**: A call was bound to a same-named entity of another language, such as a Python `len(x)` to a Rust `Pcm::len` or `frame.page()` to a Markdown heading, and a homonym in another language left the calls of both unbound (#205). A call now stays within the languages that call each other (JavaScript and TypeScript, the JVM ones, C and C++). Rust still calls the C functions an `extern` block declares, C those Rust exports with `#[no_mangle]` or `#[export_name = "x"]`, Python those of PyO3, and JavaScript those of `wasm_bindgen` and `napi`.
- **Fixed(js)**: A JavaScript or TypeScript file re-indexed alone lost its edges to what it imports under another name (`const Motor = require("./engine")`, `import { Pump as Inlet }`) until a `--clean` run (#204). Import aliases are now followed into the files the run does not read.
- **Fixed(c)**: A call to a `static` function reached through two or more `#include "x.c"` made no `CALLS` edge (#212). Every file compiled together, at any depth, now sees it, and an edited `#include` binds those files again.
- **Fixed(callers)**: `knot callers "TokenVerifier.verify" --repo my-app` answered that no such entity exists when a dependency of `my-app` declares it, although the guides give that use (#207). A name the scope does not declare is now looked up in the repositories it depends on, up to three levels away. Only the references made from the scope are listed, with a note, and the JSON output names those repositories in `resolution.in_dependencies_of`.
- **Fixed(search)**: `knot search --path src/app` found nothing when enough closer matches existed outside the path (#208). The path now filters the vector and the name lookups themselves instead of their results.
- **Fixed(search)**: Two same-named classes or functions of different files starting at the same line were returned as one (#209).
- **Fixed(index)**: A file edited or deleted, then put back as it was after an incremental run that failed, stayed out of the index while the run reported "No files changed" (#210). The state file now forgets the files of a run before it touches the databases.
- **Fixed(index)**: Deleting the last file of a repository and switching Qdrant collection in one run left the deleted entities in Neo4j (#214).
- **Fixed(cli)**: `knot repos`, `files`, `endpoints`, `deps`, `callers` and `explore` failed without the embedding model, which only `knot search` uses (#215). They no longer load it nor connect to Qdrant, and start faster.
- **Fixed(mcp)**: A `repo_name` the schema forbids (`[]`, `[42]`, `42`, an object) searched every repository (#216). It is now an error saying what is expected. `null` or no `repo_name` still means every repository.
- **Docs**: The agent skills gave `knot-indexer index <path>` to re-index, which is a usage error; it is `knot-indexer --repo-path <path>` (#211). The signature fragments of `callers.md` that matched nothing are replaced by forms that do (#213). The `echo … | knot-mcp` examples of the README are complete JSON-RPC requests (#217). The README states the 500 KiB limit of a source file (#218).
- **Fixed(test)**: An E2E run removed the databases of any other one on the machine, knot-server's included: the Compose project, the container names and the ports were fixed, and `run_all_e2e_fast.sh` stopped whatever container held its ports. Each checkout now has its own Compose project, on free ports picked for each run (`tests/lib/e2e_db.sh`), and a second run within one checkout stops with an error.
- **Changed(test)**: `tests/docker-compose.e2e.yml` starts only through the E2E scripts. `./tests/e2e_db.sh up` and `down` start and remove the databases by hand. `up` prints the addresses the ignored tests need, which have no default any more. `KNOT_E2E_EXTERNAL_DB=1` keeps its default ports, and `KNOT_E2E_*_PORT` name others.
- **Added(docker)**: `docker-compose.yml` takes its ports from `KNOT_NEO4J_HTTP_PORT`, `KNOT_NEO4J_BOLT_PORT`, `KNOT_QDRANT_REST_PORT` and `KNOT_QDRANT_GRPC_PORT`, with the same defaults, so that it can run next to knot-server's stack or another knot's.
- **Test**: One E2E case or more per issue, each failing without its fix: `run_rust_e2e.sh` Tests 59–60, `run_cpp_e2e.sh` Test 24, `run_cross_lang_ref_e2e.sh` Test M, `run_cross_repo_dep_e2e.sh` (the callers of one consumer), `run_python_e2e.sh` Tests 38–39, `run_index_lifecycle_e2e.sh` Tests 31–33, `run_repo_scope_e2e.sh` H6–H7 and `run_incremental_e2e.sh` Tests 32–33.
- **Upgrade**: Index with `--clean` the repositories holding Rust, C or C++ sources, JavaScript or TypeScript. What a file tells about the calls of others (visibility, traits, re-exports, foreign functions, default exports) is recorded as it is indexed: until then, an incremental run can miss calls to the methods of a trait, and wrong edges stay. Library callers: `RepoScope::from_json` returns a `Result`; `IndexState::begin_run` takes the repository path and the files of the run; the vector search takes the `files` to look in, and `find_entities_by_name_prefix` too; `ReferenceIntent` has a new variant `RustTypedCall`; `ParsedEntity` and `ResolutionEntity` have a new field `rust_file` (`RustFileFacts`), and `EntityMappings`, `StoredEntity`, `Declaration` and `TraitImplInputs` have new ones.
- **Upgrade**: The containers and the network of `docker-compose.yml` are now named after the Compose project, by default the directory's name. Nothing changes in a directory called `knot`. In another one, `docker compose up -d` replaces `knot_neo4j` and `knot_qdrant` with `<directory>_neo4j` and `<directory>_qdrant`, which keep the data, and leaves an unused `knot_network`.

---

## v1.34.0

- **Fixed(rust)**: One Rust file with a very long literal, such as a generated table of 100,000 elements, aborted `knot-indexer` with a stack overflow, and nothing of the repository was indexed (#197). The pass looking for macro invocations called itself for every sibling; it now loops over them.
- **Fixed(rust)**: `impl Store for Disk {}` written in another file than `Disk` made no `IMPLEMENTS` edge, so `knot callers Store` missed the implementer; nor did a trait or a type written as a path (`impl crate::store::Store for crate::Disk {}`) (#198). Each file now records its `impl` blocks, and after every run the edges are made from those of all files, for the traits of an indexed dependency too. A trait of a crate outside the index (`std::error::Error`) is not taken for a type of the repository with the same name.
- **Fixed(rust)**: A call or macro invocation written after a `const`, `static` or `fn` declared in a function body was attributed to that item, and the function was missing from the callers (#201). It now belongs to the innermost entity whose lines hold it.
- **Fixed(rust)**: `Widget::make::<u8>()`, `Self::make::<u8>()` and `crate::parse::<u8>()` made no `CALLS` edge (#202). They bind like their plain forms. A path into a crate outside the index (`serde_yaml::from_str::<T>()`) still binds to nothing.
- **Fixed(cpp)**: A call to a function the repository does not define was bound to a `static` function of that name in another file (#200). A `static` function of a source file, or one of an unnamed namespace, is now called only from its own file and from the files compiled with it (`#include "impl.c"`). A function defined in a header can still be called from every file.
- **Fixed(index)**: A reference to what several files declare under one FQN (a C# namespace, a `partial` class) went to an arbitrary one of them, which changed with the files a run re-indexed and between two `--clean` runs (#195). It now always goes to the first one by file path and line. The parts of a `partial` class are also one type for `OVERRIDES`: a method overrides what the base list of any part names.
- **Fixed(index)**: `CONTAINS` edges were lost when a member was written before its type: a few at random in every `--clean` run, whose batches are written concurrently, and all those from a type re-indexed without the files holding its members (Rust `impl` blocks, the other parts of a C# `partial` class, C++ definitions outside the header). They are now made once every entity of the run is written.
- **Fixed(varnish)**: A VCL file added after the files including it got no `INCLUDES` edge until a `--clean` run (#203). An `include` could also be linked to another `include` line naming the same file instead of the file itself, and `include "extra.vcl"` to a file named `myextra.vcl`.
- **Fixed(index)**: A repository was reported up to date when its Qdrant collection held none of its vectors, so `knot search` found nothing (#199). A run that names another collection than the last one, or finds none of the repository's vectors in it, now indexes every file again and says why.
- **Security(ci)**: The token of the CI workflow is read-only, and the ignored database tests hold no password any more (#196). They connect to the E2E databases through `KNOT_TEST_*` variables, where `cargo test -- --ignored` used to write to the developer's own index. Ten of them could not pass (Qdrant collections nothing created, an invalid query, a limit Qdrant refuses) and now do.
- **Chore(deps)**: The grouped Dependabot update (#194): ignore 0.4.35, tree-sitter 0.27.3, clap 4.6.10, tracing 0.1.45 and tracing-subscriber 0.3.24.
- **Test**: One E2E case or more per issue, each failing without its fix: `run_rust_e2e.sh` Tests 55–58, `run_cpp_e2e.sh` Test 23, `run_index_lifecycle_e2e.sh` Test 30 and `run_incremental_e2e.sh` Tests 28–31.
- **Upgrade**: #199 applies from the next run. The other fixes reach an existing index as its files are re-indexed; `--clean` applies them all at once. An `IMPLEMENTS` edge missing from a Rust repository appears when the file with the `impl` block is re-indexed. A C or C++ repository with a file including its source files (`#include "impl.c"`) should be indexed with `--clean`: until that file is re-indexed, calls to the `static` functions of the files it includes can be lost. Library callers: `UpsertExt::upsert_entities` no longer creates `CONTAINS` edges, the new `UpsertExt::link_members` does; `ReferenceIntent` has a new variant `RustGenericPathCall`; `ParsedEntity` has new fields `trait_impls`, `internal_linkage` and `included_sources`, and `ResolutionEntity` the last two and `start_line`, as have `EntityMappings`, `StoredEntity` and `Declaration`; `VectorSearchExt` and `RepoQueryExt` have a new method `holds_repo`; `StoredEdge` lost `target_name` and `target_fqn`, and `DeclarationExt` lost `fqns_of`.

---

## v1.33.1

- **Fixed(index)**: A caller indexed before its callee, or a class before its superclass, was never linked by incremental runs, only by `--clean` (#192). References were resolved for the files of a run only. A run now compares what its files declared before and after it, parses again (without embedding) the unchanged files mentioning a name that was added, removed or declared otherwise, and creates or deletes the edges that differ. A run that only edits function bodies reads no other file.
- **Fixed(index)**: Editing a signature dropped the edges of every unchanged caller until a `--clean` run (#193). They are now bound again in the same way, so an overload added or removed also moves the calls it suits better. An edge of another repository, whose files the run does not read, stays on the entity when its parameter types are the same or when it had no overload before nor after the edit.
- **Fixed(index)**: What an unchanged file inherits follows the other files too: a superclass replaced or deleted, a Python `__init__` added or removed, a homonym declared elsewhere, the default export of a JavaScript or TypeScript module. A run cut short is recorded in the state file (`unfinished_run`), and the next one binds the references it left behind.
- **Changed(performance)**: A Tree-sitter query is compiled once instead of once per file, and a call through a receiver looks its method up by name instead of scanning every FQN of the repository. The edges are the same; `--clean` runs are faster too.
- **Limits**: A library declaration added after its consumer was indexed is linked when the consumer is re-indexed: index libraries first.
- **Test**: `run_incremental_e2e.sh` Tests 25–27, each comparing the edges of an incremental run with those of a `--clean` one.
- **Upgrade**: Edges missing from an existing index come back when a run changes the declaration they lead to, or on a `--clean` run. Library callers: `IndexState` has a new field `unfinished_run`, and `IncomingEdge` has `source_repo` and `overloads`.

---

## v1.33.0

- **Fixed(security)**: A tree without a `.git` directory (a release tarball, a `git archive` export, a Docker context) was indexed gitignored files included, secrets and build output among them (#188). Its `.gitignore` files now apply as they do in a git work tree; those of the directories above it do not. Files already indexed that way leave Neo4j and Qdrant on the next run.
- **Fixed(index)**: Moving a class out of a file that stays into another one lost its callers on an incremental run, since an edge was re-pointed within its file or, only when that file was deleted, to another one (#176). It now follows the declaration to the file it moved to, whether both files are saved in the same run or one a run after the other. A same-named JavaScript or TypeScript function that another module already declared is not taken for it.
- **Fixed(index)**: A file deleted in one run and restored in a later one never got its unchanged callers back until a `--clean` run (#182). An edge whose target is declared nowhere is now kept aside in the graph (a `LOST_EDGE` to a `:MissingEntity` node, which no query lists) and restored by the run that declares the target again, for callers of other repositories too.
- **Fixed(watch)**: One unreadable directory (a container's data volume) left every directory listed after it unwatched (#189). It is now skipped with a warning naming it, and every other one stays watched, those added later included.
- **Fixed(deps)**: A repository kept the identity of a `pom.xml` deleted or gitignored since, even after `--clean`, and its consumers stayed linked (#185). The identity goes with the manifest, and so do the `DEPENDS_ON` edges of the consumers that no longer resolve to it, also when the coordinates change.
- **Fixed(deps)**: A Maven dependency whose groupId holds no dot linked to a crate named like the groupId instead of the Maven library (#186). A declared dependency is now read by the manifest it comes from and matched within its own ecosystem; a Helm chart dependency no longer links to a crate of the same name either.
- **Fixed(gradle)**: A `build.gradle` at the repository root gave the artifact `unknown`, so no consumer was ever linked to it (#184). It now takes the `rootProject.name` of `settings.gradle` or `settings.gradle.kts`, whose edits it follows, else the name of the repository's directory.
- **Fixed(gradle)**: Only `implementation 'g:a:v'` was read (#183). Double quotes, a parenthesised call and the `group:`/`name:`/`version:` map on one line are too, for every configuration, and double quotes for `group`, `version` and plugin ids. In a `Jenkinsfile`, `stage("Build")` was dropped and `sh "./gradlew build"` cut at its first space; both read as their single-quoted forms, and a parenthesised step is named after its argument alone (`dir: reports`, not `dir: 'reports') {`).
- **Fixed(csharp)**: `foreach`, pattern, `out`, `catch` and lambda variables took the type of a same-named field, two same-named locals of sibling blocks both took the last one's type, and a parameter re-typed `this.x` (#178). Each variable is now visible in its own scope, and `this.x` is always the field. A local function sees the variables of the method around it.
- **Fixed(python)**: `class Model(Base, metaclass=Meta)` extended `Meta` and `class UserRepo(Repo[User])` extended `User`, and `Model()` could be linked to `Meta.__init__` (#187). Only the positional bases are extended, a dotted one by its class (`models.Model` → `Model`); the metaclass and the type arguments are referenced.
- **Fixed(http)**: A client path built from a constant of another file (`@GetMapping(ApiPaths.ITEMS + "/{id}")` on a Feign client, `restTemplate.getForObject(host + ApiPaths.ITEMS + "/export", …)`) stayed unresolved and unlinked, or was not indexed at all (#190). Clients now resolve the same constants as endpoints, in the other annotation attributes and in `baseUrl(…)` too, and are re-indexed when the constants file changes.
- **Fixed(callers)**: `knot callers` merged the callers of two repositories' homonyms at the same path and line under one `### Target:` header (#179). Each target has its own.
- **Fixed(callers)**: `Max(int?)` and `Max(int)` each resolved both C# overloads (#180). Among the overloads of one FQN, those matching `?` for `?` win; without one, `?` is still optional. Overload labels keep the `?`.
- **Fixed(explore)**: An exact path of one repository was reported as ambiguous when another repository in scope held a longer path ending with it (#181). `ambiguous_path_candidates` now lists the exact path's repositories, when there are several.
- **Fixed(repos)**: The `className` tokens of a `.tsx` file, stored as `javascript`, counted as code, so a small React repository was reported as JavaScript (#177).
- **Fixed(config)**: `KNOT_FASTEMBED_CACHE_DIR=~/.cache/knot/fastembed_cache`, as `.env.example` writes it, created a directory named `~` in the working directory and downloaded the model again (#191). A leading `~/` is now the home directory.
- **Test**: One E2E case or more per issue, each failing without its fix: `run_incremental_e2e.sh` Tests 23–24, `run_index_lifecycle_e2e.sh` Tests 27–29, `run_http_clients_e2e.sh` Test 405, `run_build_systems_e2e.sh` Test 24, `run_repo_scope_e2e.sh` group I and scratch tests in `run_csharp_e2e.sh`, `run_python_e2e.sh`, `run_typescript_e2e.sh` and `run_cross_repo_dep_e2e.sh`.
- **Upgrade**: #177, #179–#181, #185, #186 and #188 apply to an existing index, the last three from the next run of the repository concerned, changed or not. The entities and edges of #178, #183, #184, #187 and #190 appear on a `--clean` run, or on the next run that re-parses the file. An edge lost by an earlier version was not recorded: `--clean` brings it back. Library callers: `RepoQueryExt::find_build_dependency_names` is now `find_build_dependencies` and returns the manifest's language with each name, `UpsertExt::upsert_repository_node` clears the stored identity, `IncomingEdgeExt::restore_incoming_edges` returns a `RestoredEdges`, and `IncomingEdge` has two new fields.

---

## v1.32.0

- **Fixed(csharp)**: A call through a parameter or local typed by an interface (`void UseArchive(IArchive a) { a.Save(2); }`) was bound by name, so with two interfaces declaring `Save` it could land on the other one: `knot callers IStore.Save` listed `UseArchive` and `IArchive.Save` listed nothing (#172). Parameters and locals now give a receiver its declared type, as fields already did; a `var` local takes the type its `new T(...)` creates, and either shadows a same-named field.
- **Changed(deps)**: `knot deps` / `list_repo_dependencies` listed direct and transitive dependencies in one flat list (#173). A transitive dependency is now nested under the repository it comes through, each repository listed once under its shortest path, and every JSON row carries `depth` and `via` (`null` when direct) beside `repo_name`.
- **Fixed(repos)**: The LANGUAGE of `knot repos` / `list_repositories` was the most common language of all entities, so puppeteer was `markdown`, spring-petclinic `css` and a Rust crate vendoring C++ `cpp` (#174). It is now the most common language of source code, within the family of the build system when present (`cargo` → Rust, `maven`/`gradle` → Java, Kotlin, Groovy, `npm` → TypeScript, JavaScript, `nuget` → C#); documentation, markup and stylesheets count only in a repository without code. A tie goes to the first name alphabetically instead of a random one.
- **Changed(files)**: The Markdown answer of `knot files` / `list_files` names a single repository once above a `| File | Entities |` table instead of on every row (#175); a scope of several repositories keeps the column. `-o json` is unchanged.
- **Test**: Scratch tests in `run_csharp_e2e.sh` (#172), `run_cross_repo_dep_e2e.sh` (tree and JSON of a transitive chain, #173), `run_markdown_e2e.sh` Test 9 (#174) and `run_rust_e2e.sh` Test 32 (#175).
- **Upgrade**: The C# edges of #172 appear on a `--clean` run, or on the next run that re-parses the file. The other changes need no re-index.

---

## v1.31.1

- **Changed(endpoints)**: The Markdown answer of `knot endpoints` / `list_endpoints` names the repository once, above the table, when every endpoint belongs to one repository, instead of in a column on every row, and prints a handler without its package (`OwnerController.showOwner`), which the Location column already shows and `knot callers` resolves as an FQN suffix. The spring-petclinic catalogue drops from 912 to 725 tokens. With several repositories the `Repository` column stays; `-o json` is unchanged.
- **Docs**: The token-efficiency table covers `endpoints`, `deps` and `repos` too: 14 tasks instead of 9, on spring-ai, puppeteer, knot, spring-petclinic (endpoints) and the knot and browser-control-mcp dependency graphs. 22 320 knot tokens against 257 326 read-the-code tokens, 91.3% less (≈ 11.5×). `deps` and an endpoint lookup save 94–99%, the endpoint catalogue of spring-petclinic 43% and `repos` 64%. `files` is left out of the table: it saves no tokens (its answer cost 14–23% more than `rg --files | xargs wc -l`), and the README says so.
- **Chore(bench)**: `scripts/token_savings_benchmark.py` gains the `files`, `endpoints`, `deps` and `repos` task types (no `files` task is configured). Its greps run from the repository root, so they print relative paths: absolute ones had added 6 082 tokens to the read-the-code side of the nine original tasks. A knot command that fails or answers nothing now stops the run, where it was counted as a near-zero answer.

---

## v1.31.0

- **Fixed(cli)**: `knot` panicked with exit status 101 ("failed printing to stdout: Broken pipe") when the reader of its output quit early, as in `knot repos | head` or `knot deps R -o json | grep -q x` (#168). Output is now written through `utils::print_stdout`, which ends the process quietly with status 0 on a closed pipe.
- **Fixed(typescript)**: A lowercase decorator (`@logged`, `@cached(60)`) was not referenced by the method or class it decorates, so `knot callers "@logged"` listed nothing; only capitalised ones were (#169). The function a decorator names or calls is now referenced whatever its case; identifiers in its arguments still only when capitalised. JavaScript too.
- **Fixed(config)**: A `.properties` value ending in an escaped backslash (`win.path=C:\\dir\\`) swallowed the next key as a continuation (#170). As `java.util.Properties` reads it, a line now continues only when it ends in an odd number of backslashes, and a comment line ending in one no longer swallows the next key either.
- **Fixed(varnish)**: A `(` inside a quoted VCC default value (`STRING open = "("`) left the parameter list open, so every following directive was joined into it and lost (#171). Parentheses inside double-quoted strings are no longer counted.
- **Docs**: The README's token-efficiency table, measured with knot 1.15.1 on 2026-11-01, is re-measured on current snapshots of spring-ai, puppeteer and knot: 21 161 knot tokens against 254 933 read-the-code tokens for the nine tasks, 91.7% less (≈ 12×). The raw figures are in `.perf_metrics/token_savings.json`.
- **Test**: `run_index_lifecycle_e2e.sh` Test 26 (`knot repos`, `files` and `deps -o json` on a closed pipe), a scratch test in `run_typescript_e2e.sh` (`@logged` and `@Logged`), `run_config_e2e.sh` Test 8 and `run_varnish_e2e.sh` Test 28, each on the case its issue reports.
- **Upgrade**: The new edges and entities of #169–#171 appear on a `--clean` run, or on the next run that re-parses the file.

---

## v1.30.0

- **Fixed(callers)**: `knot callers "@Transactional"` and `knot callers "CacheEvict"`, the decorator and annotation examples of `docs/agent-skills/callers.md`, found nothing (#161). A query starting with `@` now resolves the name after it. A Java annotation type (`public @interface CacheEvict`) is indexed as an interface, and the method an annotation or a TypeScript/JavaScript decorator is written on references it (a member decorator sits beside the method in the class body, so only the class did).
- **Fixed(csharp)**: A class implementing two same-named interfaces of different namespaces (`: Qa.A.IStore, Qa.B.IStore`) got `IMPLEMENTS` and `OVERRIDES` edges for the first only (#162). A base written with its namespace keeps it, so each resolves to its own interface; generic arguments and `global::` are still dropped, and the `IPascalCase` heuristic reads the last segment.
- **Fixed(indexer)**: Files with the `.markdown` extension were never discovered, although the Markdown parser handles them (#163).
- **Fixed(varnish)**: VCC `$Event` and `$Restrict` reached nothing in the index (#165). `$Event` is now appended to its module's signature and `$Restrict` to the signature of the function, object or method before it; a `$Restrict` no longer closes the `$Object` its methods belong to.
- **Fixed(varnish)**: A VCC `$Function`, `$Object` or `$Method` whose parameter list spans several lines kept only its first line, and the rest became the next entity's docstring (#166). The lines are joined until the list closes, and the entity's end line is the last of them.
- **Fixed(config)**: YAML integer, float, boolean and null mapping keys became `?`, so the leaves under `200:` and `404:` shared one FQN (#167). They keep their text (`codes.200.description`). A `.properties` key now ends at its first unescaped `=`, `:` or whitespace, as `java.util.Properties` reads it, so `url: jdbc:mysql://db:3306/shop?useSSL=false` keeps its whole value.
- **Docs**: The README said the MCP server exposes five tools; it exposes seven (#164).
- **Test**: Scratch tests in `run_java_e2e.sh` and `run_typescript_e2e.sh` (callers of an annotation and a decorator), `run_csharp_e2e.sh` (homonym interfaces, full and incremental), `run_markdown_e2e.sh` Test 8, `run_varnish_e2e.sh` Test 27 and `run_config_e2e.sh` Test 7, each on the case its issue reports.
- **Upgrade**: The new entities, edges and FQNs appear on a `--clean` run, or on the next run that re-parses the file. Configuration properties under non-string YAML keys change FQN.

---

## v1.29.0

- **Fixed(csharp)**: A call through the null-conditional operator (`_repo?.Find()`, `this._maybe?.Lookup(3)`, the statement `_maybe?.Touch();`) got no `CALLS` edge, while `_repo.Find()` on the same field did (#155). It is now read the same way: the receiver is the condition, replaced by the field's declared type, so the call binds to the implementation method.
- **Fixed(cpp)**: A call with explicit template arguments (`make<int>()`, `qa::clamp_to<int>(5, 0, 3)`, `r.get<int>(7)`) got no `CALLS` edge (#156). The template arguments are dropped from the callee, whether bare, qualified or reached through a member. A template scope keeps its name (`std::vector<int>::size()` → receiver `std::vector`).
- **Fixed(cpp)**: Destructors were not indexed, whether declared in their class (`~Pump();`) or defined out of it (`Pump::~Pump() {}`) (#157). They are now `cpp_method` entities named `~Pump`, FQN `Pump::~Pump`. A definition qualified by four scopes or more (`void a::b::C::D::run() {}`) is indexed too: `queries/cpp.scm` now takes a qualified name at any depth.
- **Fixed(csharp)**: An explicit interface implementation (`void IStore.Save(int x)`) got an `OVERRIDES` edge to every implemented interface declaring the same method, so `find_callers` also listed the calls dispatched through the other interface (#158). Its signature now carries the interface it names (`IStore.Save(int x)`), and it overrides that interface only, generic (`IRepo<User>.Put`) or not. A public method of the same name beside it overrides only the other interfaces.
- **Fixed(rust)**: Deleting or renaming the `Cargo.toml` of a crate whose directory name holds a `=` (`crates/a=b`) left its files on the old crate FQNs after an incremental run (#159). The recorded `rust-crate:<manifest>=<name>` dependency is now split at its last `=`: a crate name never holds one.
- **Chore(deps)**: fastembed 8.0 and tokenizers 1.0 (#160). Token IDs and vectors are identical to 1.28's for both models over a 625-text corpus, and so is every top-10 retrieval, so existing indexes need no re-index. Tokenization is 4.7–7× faster, but it is under 0.2% of embedding time: indexing and search speed are unchanged (`docs/measurements/fastembed8_parity.md`). A tokenizers 1.0 tokenizer is read-only, so BGE's special tokens are re-registered through a JSON round trip. The parity gate and benchmark are committed under `tools/embed-parity`, a workspace of its own.
- **Chore(deps)**: The grouped Dependabot update (#154: tokio 1.54, qdrant-client 1.20, uuid 1.29, rayon 1.12, clap 4.6.7, toml 1.2 and others), with rustls on 0.23.49 and rustls-webpki on 0.103.17 instead of the older, advisory-affected releases the update had resolved. log4j-core 2.25.4 in a test fixture (#153).
- **Test**: `run_csharp_e2e.sh` scratch tests for `?.` calls and explicit interface implementations, `run_cpp_e2e.sh` Tests 21–22 (destructors and deep qualifications, calls with template arguments) and `run_rust_e2e.sh` Test 54 (a crate in `crates/a=b`, renamed then deleted). Each fails without its fix.
- **Upgrade**: The new entities and edges of #155–#158 appear on a `--clean` run, or on the next run that re-parses the file; until then a C# explicit implementation keeps its extra `OVERRIDES` edge. Library callers: `pipeline::embed::text_init_options` and `with_legacy_tokenization` are new, and `tokenizers` is 1.0 for anyone exchanging tokenizer types with knot (`Embedder::init` exposes none).

---

## v1.28.0

- **Fixed(mcp)**: `knot-mcp` left a request sent before `initialize` unanswered when it failed, so the Antigravity CLI (agy 1.5.31), which sends `server/discover` first, waited forever for the server to connect ("MCP: 3 server(s) still connecting" with knot-mcp among them). It now answers with a JSON-RPC `-32601` error and serves `initialize` and `tools/list` on the same connection. The cause was in `rust-mcp-sdk` 1.1.0; the minimum is now 1.1.1 (#143).
- **Fixed(indexer)**: `--rayon-threads 0` / `KNOT_RAYON_THREADS=0` hung the run forever after an incremental run had deleted the modified files' entities: the parse stage runs that many files at a time (#145). A value given must now be at least 1 and at most what a Rayon pool runs (65535 on 64-bit targets); one outside is rejected at startup naming the option, and so is a `Config` a library caller builds. Unset, the default is unchanged (logical CPUs − 1, at least 2).
- **Fixed(rust)**: `use crate::beta::{Config, Error}` produced no `REFERENCES` edge when another module declared a `Config` or an `Error`, nor did a flat, nested or renamed `use` or a parameter typed `crate::beta::Config` (#146). A type named through a `use` or written as a path is now qualified to its FQN at parse time and references the type of that module, not its homonym nor the `impl` block sharing its FQN. A name reaching its type through a re-export falls back to the name lookup.
- **Fixed(rust)**: Renaming `[package].name` in `Cargo.toml` left every entity of the crate on its old FQNs after an incremental run (#147). Each Rust file records the crate it was indexed under, and is re-indexed when that crate's name changes, its manifest is deleted, or a manifest declaring a name is added nearer to it (a nested crate taking files over). A version or dependency bump re-indexes `Cargo.toml` alone.
- **Fixed(watch)**: `--watch` ignored a save of `application.yml` alone when configuration files are not indexed, so the HTTP calls were not relinked until the next plain run (#148). A save of an `application*` / `bootstrap*` file the HTTP links are computed from now starts a run, which relinks them as #141's unchanged run does.
- **Fixed(javascript)**: A call through a renamed import (`import { helper as h } from "./a.js"`, `const { helper: hh } = require("./a")`) got no `CALLS` edge, or one to an `h` the module also declares (#149). The import scope now keeps the name a renaming import reads, and the call binds to what the module declares under it, never to the caller's own `helper`.
- **Fixed(rust)**: A call through a crate or module path (`coreb::util::helper()`) was resolved by its bare name and dropped when another crate declared the same `util::helper` (#150). The parser keeps the module path, anchored at the crate when it names one of the caller's (`crate::`, `self::`, `super::`, a module the file declares or a `use` brings in), inside macro bodies too, and the call binds to the function of that FQN. Otherwise (a re-export, a crate outside the index) the name lookup runs, narrowed to the crate the path starts with.
- **Chore(ci)**: Dependabot version updates: weekly grouped Cargo and GitHub Actions updates, monthly Docker, never a major version; the tree-sitter grammars' minor versions, the embedding stack (`fastembed`, `ort`, `tokenizers`), `neo4rs` and the toolchain pins are bumped by hand. CodeQL code scanning of the Rust sources and the workflows, the test fixtures left out (`.github/workflows/codeql.yml`).
- **Test**: The config tests that parse a CLI hold the environment guard, so they no longer race those setting `KNOT_*` variables (#144). `tests/mcp_server_discover.rs` runs `knot-mcp --dry-run` over stdio with agy's sequence (`server/discover`, `initialize`, `notifications/initialized`, `tools/list`). `run_index_lifecycle_e2e.sh` Test 24 (rayon threads 0 and above the maximum, then 1), `run_rust_e2e.sh` Tests 51–53 (homonym types, path calls in a workspace, a renamed crate, a version bump and a nested manifest), `run_javascript_e2e.sh` Test 8 (ES and CommonJS renamed imports beside homonyms) and `run_http_clients_e2e.sh` Test 404 (`--watch` and `application.yml`). Each fails without its fix.
- **Upgrade**: The edges of #146, #149 and #150 appear on a `--clean` run, or on the next run that re-parses the referencing file. A Rust file indexed by an earlier version records its crate the next time it is parsed: until then, or a `--clean`, a crate rename is not followed for it. A library caller building `ImportScope` field by field gets a new field (`imported_names`).

---

## v1.27.0

- **Fixed(indexer)**: `--batch-size 4611686018427387904` panicked creating the pipeline's channels (`batch_size * 4` wrapped to 0), and `--ingest-concurrency 2305843009213693952` panicked creating its semaphore, both after an incremental run had deleted the modified files' entities (#139). Both options, as flags or `KNOT_` variables, now also have a maximum: what a tokio channel of four batches holds (576460752303423487) and what a tokio semaphore grants (2305843009213693951). A value above it is rejected at startup naming the option (`must be at most N`), and so is a `Config` a library caller builds. A batch also stops reserving room for its full size before it fills.
- **Fixed(javascript)**: A bare call to an imported function (`import { helper } from "./a.js"`) bound to a same-named function of an unrelated file, even one that does not export it, and left the imported function without callers (#140). Each module binding now keeps the module it is imported from. A call to a name imported from a relative module binds to the function that module declares, ES module or CommonJS `require`, with or without an extension, a TypeScript source imported as `.js` included. When the module declares none, it binds to one in the directory of the same name, which a barrel (`./lib` → `lib/index.js`) may re-export. A name imported from a package or a path alias still binds by name.
- **Fixed(http)**: A run with no indexed file changed did not recompute `HTTP_CALLS`, so editing only a server's `application.yml` (its context path, its application name) left its client calls linked by the old configuration (#141). That run now relinks the calls when the repository's service names or context paths differ from those recorded on its `:Repository` node. With the same facts it leaves the links alone, so an unchanged run stays cheap.
- **Fixed(html)**: `<script src>` and `<link rel="stylesheet" href>` never produced their `IMPORTS_SCRIPT` / `IMPORTS_STYLESHEET` edges: the raw path was looked up as an FQN (#142). The path is now taken from the page's directory, and a root-relative one (`/js/app.js`) from that directory and each one above it up to the repository root. The import links to the first entity of that file, its `<module>` entity when it has one, and URLs link nothing. A page records the files it imports, so it is re-indexed when one of them changes or is added.
- **Test**: `run_index_lifecycle_e2e.sh` Test 24 (2^61 and 2^62 as flags and variables), `run_javascript_e2e.sh` Test 7 (ESM with and without extension, CommonJS and a barrel beside same-named functions, through incremental runs and an import switched to another module), `run_http_clients_e2e.sh` Test 403 (an unchanged run after a context path is added then removed, and one with no edit), and `run_web_e2e.sh` Test 8d (relative and root-relative imports, a script added later, an edit above the first function, a deleted stylesheet). Each fails without its fix.
- **Upgrade**: The import edges of #142 and the call edges of #140 appear on a `--clean` run, or on the next run that re-parses the page or the calling file. A library caller building `EntityMappings`, `ResolutionContext` or `ImportScope` field by field gets new fields (`file_representatives`, `module_sources`).

---

## v1.26.0

- **Fixed(index)**: Entity UUIDs were derived from `{repo_name}:{file_path}:{fqn}:{start_line}`, and repository names and file paths may contain `:`: repository `a` with file `x:f.c` and repository `a:x` with file `f.c` gave their entities the same UUIDs and Qdrant point ids, so indexing one took over the other's entities and its `--clean` deleted them (#133). When the name or the path holds a `:`, the parts are now length-prefixed and hashed under a namespace of their own (`models::EntityIdentity`). Every other entity keeps the UUID it always had.
- **Fixed(indexer)**: `--ingest-concurrency 0` (or `KNOT_INGEST_CONCURRENCY=0`) waited forever for an ingestion permit, and `--batch-size 0` (or `KNOT_BATCH_SIZE=0`) panicked creating the pipeline's channels, both after an incremental run had deleted the modified files' entities (#134). Both values are now rejected at startup with a message naming the option (`must be at least 1`). A library caller building its own `Config` gets the same refusal before the run deletes anything.
- **Fixed(deps)**: An incremental run re-parsing only a nested module's `pom.xml` made that module the repository's identity, so the consumers of the root artifact lost their `DEPENDS_ON` edge (#135). The run now ranks the manifests it re-parsed together with the `ProjectIdentity` entities the graph holds for the others, and picks what a full run picks.
- **Fixed(deps)**: A run with no file changed returned before cross-repository linking, so re-indexing either side did not recreate a missing `DEPENDS_ON` edge, despite the "The graph is stale: re-index either side" hint (#136). That run now links the dependencies both ways from the identity and declarations stored in the graph.
- **Fixed(index)**: The same early return skipped the embedding-model marker, so an index written before markers existed was not self-healed by an unchanged run (#137). That run now records the marker when the repository has none. A marker naming another model is left as it is, since the run embedded nothing.
- **Fixed(java)**: A call on a `new` expression (`new Outer.Zeta().ping()`) had no receiver, so it bound to nothing when another package declared a homonym `Outer.Zeta` (#138, knot-server#55). It is now typed by the type it creates, like `var z = new Outer.Zeta(); z.ping()`. A type written with its package (`new qa.alpha.Outer.Zeta()`) still leaves the call untyped.
- **Test**: `run_index_lifecycle_e2e.sh` Tests 23–25 (repository `X` with file `y:a.c` and repository `X:y`, through a `--clean`; zero batch size and concurrency as flags and environment variables; the marker of a legacy index and of another model after an unchanged run), `run_cross_repo_dep_e2e.sh` Test 7j (an unchanged re-index of the consumer, then of the library, recreates the edge) and Test 14 (a module `pom.xml` edited alone), and `run_java_e2e.sh` Test 80 (`new Outer.Zeta().execute()`). Each fails without its fix.
- **Upgrade**: Existing UUIDs do not change, except for entities of a repository whose name holds a `:` or of a file whose path does: they move to the new UUIDs as their files are re-indexed. If two repositories already took over each other's entities (#133), run `--clean` on both. An identity replaced by #135 is restored by the next run of the repository, even with no file changed. The `CALLS` edges #138 missed appear on a `--clean` run, or on the next run that re-parses the calling file.

---

## v1.25.1

- **Fixed(cli)**: `knot files` / `list_files` with an absolute glob under the current directory (`$PWD/src/*.py`) matched no file unless `KNOT_REPO_PATH` was set, and `knot explore` missed the absolute path of a file deleted since it was indexed (#128). A path that does not exist on disk is now canonicalized up to its longest existing ancestor, the rest kept as written, and resolved against `KNOT_REPO_PATH` or the current directory like an existing path, through a symlinked directory too.
- **Fixed(mcp)**: The `initialize` response advertised `websiteUrl` `https://github.com/anomalyco/knot`; it is now the package repository, `https://github.com/raultov/knot` (#129).
- **Fixed(mcp)**: `max_results`, `max_targets` and `max_depth` given as an integral float (`1000.0`) or an integer beyond `i64` were taken for absent: the default applied, with no notice (#130). They are now read as integers (`mcp_tools::integer_arg` / `count_arg`) and clamped with the usual notice. A value that is not an integer (`2.5`, `"5"`) still takes the default.
- **Fixed(mcp)**: `search_hybrid_context`, `find_callers`, `explore_file`, `list_files` and `list_endpoints` declared `repo_name` as a string only, so a client validating arguments against the schema rejected the array form the server accepts (#131). `KnotMcpHandler::tools()` now declares it as a name, an array of names or null (`anyOf`), the length bounds applying to every name, and the descriptions mention the array form. knot-server serves the same list.
- **Fixed(resolve)**: A call through a dotted receiver (`models.Outer.Mid.Leaf(3)`) resolved its type by the receiver's last segment alone, `Mid`, and could bind to a homonym nested in another class (`Other.Mid.Leaf.__init__`) (#132). The receiver's suffixes of two segments or more are tried first, longest first (`Outer.Mid`).
- **Test**: `run_index_lifecycle_e2e.sh` Test 10 (absolute globs from the real and the symlinked directory, a deleted file), `run_repo_scope_e2e.sh` Group H (the `repo_name` forms in `tools/list`, `websiteUrl`, `max_results` `1000.0` and `18446744073709551615`, `max_targets` `500.0`, `max_depth` `1000.0`) and `run_python_e2e.sh` Test 36 (full and incremental). Each fails against 1.25.0.
- **Upgrade**: A relative path that does not exist on disk now resolves against the current directory like an existing one: from a subdirectory of `KNOT_REPO_PATH`, it is taken relative to that subdirectory. Wrong `CALLS` edges of the #132 case are corrected by a `--clean` run, or on the next run that re-parses the calling file.

---

## v1.25.0

- **Fixed(graph)**: A full run of a repository (`--clean`, or no state on disk) no longer deletes the edges other repositories hold into it (#125). The run deletes every entity of the repository and the consumers are not re-indexed, so a consumer's `CALLS` into a library vanished until the consumer itself ran with `--clean`. They are now captured before the wipe (`IncomingEdgeExt::incoming_edges_from_other_repositories`) and re-pointed after ingestion as on an incremental run: same FQN, kind and signature, following a class moved to another file. An edge into an entity the repository no longer declares is dropped.
- **Fixed(java)**: A receiver typed by a member type written through its outer type (`private Outer.Zeta zeta;`, `var z = new Outer.Zeta();`) binds within the `Outer` the caller imports, never a same-named `Outer.Zeta` of another package (#126). The parser keeps the outer types of a declared receiver type (`Outer.Zeta`, `java.util.Map.Entry` → `Map.Entry`; the package is still dropped), and the resolver pins `Outer` through the caller's imports and package, then the member type under it (`pinned_member_type`). A method the pinned `Outer.Zeta` does not declare binds to nothing; a member of an external outer type is external. `extends Outer.Zeta` gets its `EXTENDS` edge to the imported `qa.zed.Outer.Zeta` (1.24.2 left it out).
- **Fixed(resolve)**: A Python class call is redirected to the `__init__` found from the class's FQN, not its simple name, so `Outer.Worker(1)` calls `Outer.Worker.__init__`, never the `__init__` of a `Worker` nested in another class (#127). The same holds from another module and after an incremental run.
- **Test**: `run_cross_repo_dep_e2e.sh` Test 13 (a consumer's `CALLS` kept through `--clean` and a full index of the library, re-pointed after a move, dropped for a removed method), `run_java_e2e.sh` Test 80 (field, `var`, a method only the other package declares and `extends Outer.Zeta`; full and incremental) and `run_python_e2e.sh` Test 35 (from the declaring module and another one; full and incremental). Each fails against 1.24.2.
- **Upgrade**: Edges already lost by an earlier `--clean` run of a library come back with a `--clean` run of each consumer. Wrong `CALLS` edges of the #126 and #127 cases are corrected by a `--clean` run, or on the next incremental run of the calling file.

---

## v1.24.2

- **Feat(pipeline)**: Each stage has its own percentage, from 0 to 100% (#124). `IndexingProgress` gains `stage_percent` (files parsed while `Parsing`, entities written while `Ingesting`, relationships created while `ResolvingReferences`), `relationships_created` and `total_relationships`; `percent_complete` keeps its bands and never decreases. `IndexingProgress` and `IndexingStage` implement `Default`.
- **Fixed(pipeline)**: A batch's entities are counted once Qdrant and Neo4j hold them, not when the ingester receives the batch, so `1573/1573` is logged after the last write. The stage turns `Ingesting` as soon as every file is parsed, and the parse task no longer sets it after parsing, where it could overwrite `ResolvingReferences`.
- **Feat(db)**: Relationships are counted before the first is written and created in chunks of 5,000 per `UNWIND` (`RELATIONSHIP_CHUNK_SIZE`), types in label order; `UpsertExt::upsert_relationships_with_progress` reports each chunk, and `resolve_and_save_relationships_with_progress` feeds the tracker. `upsert_relationships` and `resolve_and_save_relationships` keep their signatures.
- **Changed(log)**: `[Progress]` lines put the stage and its percentage first, with a text bar (`[Progress] [my-repo] entities █████████░ 97.6% — 1536/1573 (batch #24)`), and are logged under the tracing target `knot::pipeline::progress` (`PROGRESS_TARGET`). A line marks the end of parsing, one follows each batch written and each relationship chunk, and a `complete` line closes the run with every counter. `Ingesting batch of N entities…`, `Upserted N vectors into Qdrant`, `Upserted N entity nodes into Neo4j`, `Batch ingestion complete`, `Embedding N entities…` and `Embedding complete — N vectors produced` move to DEBUG (`RUST_LOG=info,knot=debug` brings them back).
- **Test**: `run_index_lifecycle_e2e.sh` Test 22 checks the parsing, entities, relationships and complete lines (each percentage against its counts, one entities line per batch, the relationship total against the graph's edges), the per-batch lines absent at INFO and back at DEBUG, and every write logged before the line counting the last entity; it fails against 1.24.1. The Rust and C# suites check the new line format.
- **Upgrade**: Anything parsing the text of `[Progress]` lines must follow the new format, and the `90.0% — … resolving references...` line is now `relationships … 0.0% — resolving references…`. knot-server tests building `IndexingProgress` with a struct literal need the new fields or `..Default::default()`.

---

## v1.24.1

- **Fixed(parser)**: A member of a nested class is enclosed by the innermost class, and its FQN carries every class around it, in Java, Kotlin and Python (#115). `execute` in `Outer.Worker` was `qa.Outer.execute`, enclosed by `Outer`, so its `super.run()` and `this.m()` walked `Outer`'s hierarchy; it is now `qa.Outer.Worker.execute`, enclosed by `Worker`, calling `WorkerBase.run`, and `Worker` `CONTAINS` it. A nested Python class is qualified the same way (`Outer.Worker`, was `Worker`). Groovy keeps its own scopes and C# its ancestor walk.
- **Test**: `run_java_e2e.sh` Test 79, `run_kotlin_e2e.sh` Test 37 and `run_python_e2e.sh` Test 34 check FQNs, enclosing classes, `CALLS` and `CONTAINS` on a full index and after re-indexing the nested classes' file alone; each fails against 1.24.0 and passes now, as does the reproduction script of the issue. `tests/lib/scratch_repo.sh` gains `scratch_edges`.
- **Upgrade**: Members of nested classes change FQN (`Outer.method` → `Outer.Inner.method`): re-index Java, Kotlin and Python repositories with `--clean`, and query those members by their new name.

---

## v1.24.0

- **Fixed(callers)**: An inherited call binds to the base class of the caller's own package or namespace, never to a same-named base class of another package or language (#118). Java and Groovy members now root the hierarchy walk at their own type's FQN (read from the member's FQN), the walk follows the types the `EXTENDS` edges resolve to instead of the parent's bare name, and a simple type name resolves in the scopes enclosing the referencing entity first (`qa.two.Page extends Base` → `qa.two.Base`). This also gives Groovy and C# the `EXTENDS` edges they lost when two packages declared the same base class name.
- **Fixed(k8s)**: After an incremental run, a workload's `REFERENCES` edge points to the ConfigMap or Secret of its own repository, not to a `--dependencies` repository's resource with the same namespace, kind and name (#119). A local entity now wins its FQN over a dependency's whatever order the graph returns them; this applies to every FQN-based binding, not only K8s.
- **Fixed(indexer)**: `--clean` on a repository with no supported file left deletes its entities from Neo4j and Qdrant (#117); the run stopped at "No supported source files found." before its wipe. Without `--clean` and without a state file, such a run still changes nothing.
- **Fixed(cli)**: `knot-indexer` stops with `Error: Repository path '…' does not exist` (or `is not a directory`) and exit code 1 for a wrong `--repo-path`, instead of indexing nothing and reporting success (#121). `knot` and `knot-mcp` report configuration and startup errors as `Error: …` with exit code 1 instead of panicking with exit code 101 (#120).
- **Fixed(docs)**: The agent skills name the `KNOT_*` environment variables and their real defaults (`KNOT_QDRANT_URL` `http://localhost:6334`, `KNOT_QDRANT_COLLECTION` `knot_entities`) instead of `QDRANT_URL`/`NEO4J_*` with Qdrant's REST port (#116). The README's final `[Progress]` example is the `100.0% … indexing complete` line; the `resolving references` line prints at 90% (#122).
- **Fixed(docs)**: `.knot-agent-skills.tar.gz` and the payloads of `.knot-agent-skills.sh` are regenerated from `docs/agent-skills/` and now carry all eight guides, `files.md` and `endpoints.md` included (#123). `scripts/build-agent-skills.sh` builds both; its `--check` mode runs in `make check` and in CI and fails when a bundle differs from the directory.
- **Test**: `run_java_e2e.sh` Test 78 (Java, Kotlin and Groovy) and a new scratch case in `run_csharp_e2e.sh` (#118), `run_k8s_helm_e2e.sh` Test 13 (#119), and `run_index_lifecycle_e2e.sh` Tests 19–21 (#117, #121, #120); each fails against 1.23.0 and passes now, as does the reproduction script of each issue.
- **Upgrade**: Re-index Java and Groovy repositories (`--clean`) to rebind inherited calls; an incremental run fixes only the files it re-parses.

---

## v1.23.0

- **Fixed(security)**: A Helm `Chart.yaml` that is gitignored, reached through a symlink or located above the repository root no longer names a chart in the index (#108). The chart of a values file or template was found by walking up the filesystem with plain reads; it is now the nearest `Chart.yaml` discovery lists, looked for up to the repository root only, and a values file with none is indexed as plain configuration. The values and templates record the `Chart.yaml` candidates as dependencies, so they follow its edits.
- **Fixed(indexer)**: A source file nested thousands of levels deep (an expression in 8,000 parentheses, as generated code holds) no longer aborts the whole run with a stack overflow (#109). A syntax tree deeper than 3,000 levels is refused before the recursive passes run: the file is skipped with a warning and the rest of the repository is indexed. Parse threads get a 32 MiB stack.
- **Fixed(csharp)**: A bare call to an inherited method (`Title()`) binds through the enclosing type's base classes, as `this.Title()` does, instead of staying unbound or binding to a same-named method of an unrelated class (#101); the same holds for Java, Kotlin and Groovy. `this.field.M()` resolves through the field's declared type like `field.M()` (#102). `base.M()` and `this.M()` in a nested type walk that type's own hierarchy, not the outer type's (#104).
- **Fixed(python)**: `Leaf()` and `super().__init__()` reach the nearest inherited `__init__` however many levels up (#106), and a `ClassName()` call keeps its `__init__` redirect when only the calling file is re-indexed (#103).
- **Fixed(rust)**: An impl block in another module than its type gets the type's FQN also when the type comes through a glob import (`use super::*; impl Model`) or is written as a path (`impl super::Model`), so `self.m()` no longer binds to a same-named type elsewhere (#107).
- **Fixed(cpp)**: Function-like macros (`#define SQUARE(x)`) and functions returning a pointer to a pointer (`char **split_words()`) are indexed (#110). A function's FQN comes from the namespaces and classes around it and the scope its own name is written with, never from a qualified name in its return type or body (`std::string Gauge::label()` was `std::label`), and definitions qualified by several scopes (`int eng::Pump::stop()`) are indexed (#111). A call from another file to an overloaded method binds to the overload of its arity (#112): the overloads of one method, or a header declaration and its definition, count as one declaration.
- **Fixed(k8s)**: Each document of a multi-document (`---`) manifest is a resource entity at its own lines, instead of the whole file being indexed as plain YAML (#113). Cross-resource references now resolve: a workload `REFERENCES` the ConfigMaps and Secrets its volumes mount, and an Ingress its backend Services.
- **Fixed(incremental)**: A route whose constant resolved nowhere picks it up once a file of its package declares it in any directory (Kotlin top-level `const val`, Java constants class) (#105). A Varnish built-in sub keeps a single aggregator when one of its files is edited or its owner deleted: the files defining built-in subs are re-indexed together (#114). The local entities of unchanged files are read from the graph with their file, FQN and signature, so calls into them resolve as on a `--clean` run.
- **Test**: New cases in `run_csharp_e2e.sh` (#101, #102, #104), `run_python_e2e.sh` (#106), `run_rust_e2e.sh` (#107), `run_cpp_e2e.sh` (#109–#112), `run_k8s_helm_e2e.sh` (#108, #113) and `run_incremental_e2e.sh` (#103, #105, #112, #114); each fails against 1.22.0 and passes now, as does the reproduction script of each issue. `tests/lib/scratch_repo.sh` indexes small trees written by the test itself.
- **Upgrade**: Re-index with `--clean` to get the corrected Rust and C++ FQNs, the K8s resources of multi-document manifests and the new dependencies of files already indexed. Library consumers: `EntityMappings` gains the `local_entities` field (`StoredEntity`); build it with `..Default::default()`.

---

## v1.22.0

- **Fixed(security)**: A `Directory.Packages.props` reached through a symlink, or gitignored, no longer supplies the package versions of a `.csproj` (#94). The Central Package Management lookup accepted the nearest props file `Path::is_file()` found, following symlinks and ignoring the ignore rules; it now accepts only a file discovery lists, an unlisted one counting as absent (the lookup goes on up the tree, or the version stays `unknown`).
- **Fixed(csharp)**: A `.csproj` follows its `Directory.Packages.props` on incremental runs (#98). Editing only the props file left the project's versions stale until `--clean`; each project now records the props paths its lookup looked at as dependencies (`file_dependencies`), so an edit, addition or deletion of any of them re-indexes it.
- **Fixed(csharp)**: The parsed props files are cached per parse run, no longer per process (#99): `--watch` runs, and library consumers indexing in-process, kept the versions read first until restarted.
- **Fixed(rust)**: Crate discovery lists the repository once per run instead of walking it once per Rust file (#95): with 200 Rust files and 3,000 unrelated directories, directory reads drop from 1.2 million to 18,000. It now takes the `Cargo.toml` files discovery lists, so a gitignored manifest no longer names a crate.
- **Fixed(callers)**: An incremental run gives the edges a `--clean` run gives for member accesses and JavaScript bare calls into unchanged files (#96): `app.use(this.handler)` to an inherited method stays a `CALLS` edge instead of becoming `REFERENCES`, and a bare call to an imported name never binds to a constant. Every entity read from the graph now keeps its kind (`EntityMappings::target_kinds`).
- **Fixed(build)**: `cargo check --no-default-features` compiles (#97). `fastembed`, `ort` and `tokenizers` are regular dependencies, since `knot` and `knot-mcp` embed queries too, and the `indexer` feature gates only the `knot-indexer` binary. CI and `make check` now build without default features.
- **Test**: `run_index_lifecycle_e2e.sh` Tests 16–18 (#94; #95, which counts `getdents64` calls with `strace`, now installed in the CI E2E job; #99) and `run_incremental_e2e.sh` Tests 16–18 (#96, #98); each fails against 1.21.0 and passes now, as does the reproduction script of each issue.
- **Upgrade**: A Rust file under a gitignored `Cargo.toml` takes the FQNs of its enclosing listed crate once re-indexed (`--clean`). Library consumers: `default-features = false` now builds (without the `knot-indexer` binary), and `EntityMappings::target_kinds` holds the kind of every entity read.

---

## v1.21.0

- **Fixed(security)**: Nothing from a gitignored file (#85) or read through a symlink (#86) reaches the index any more. The lookup of route constants declared in other files read the JVM layout path (`<source root>/<package>/ApiPaths.java`) and listed Kotlin package directories straight from disk, so a gitignored or symlinked constants file, or a symlinked package directory, put its values into endpoint names, FQNs, docstrings and embedded text although `knot files` did not list it. The lookup now reads only the files of the batch and those file discovery lists (`http_endpoints/repo_files.rs`); such a route keeps its `<expression>` placeholder. The application configuration read for HTTP client linking had the same gap (a gitignored `application-local.yml` supplied base URL hosts) and is now listed through discovery too.
- **Fixed(rust)**: A Rust repository with two directory symlinks pointing back at an ancestor no longer stalls the indexer (#87). The `Cargo.toml` walk of crate discovery followed directory symlinks with no visited set and branched at every level; it now skips symlinks, as file discovery does.
- **Fixed(web)**: A JavaScript file re-indexed alone keeps its `REFERENCES_DOM` and `USES_CSS_CLASS` edges to the HTML ids and CSS classes of unchanged files (#88). The resolver only knew the kinds of types read from the graph, and the kind-exact web resolution dropped every other candidate; HTML ids and CSS classes now keep their kind (`EntityMappings::target_kinds`).
- **Fixed(callers)**: `this.m()` bound to a method of a grandparent class survives an incremental run that re-indexes only the subclass (#89). The hierarchy walk knew only the batch's `extends` clauses and stopped at the unchanged parent, leaving the call to a homonym or to nobody; the graph's `EXTENDS` edges now seed the resolver's `extends_map`, the batch's replacing those of the types it re-parsed.
- **Fixed(endpoints)**: A route constant declared in a file whose directory does not follow its package (`src/main/kotlin/Routes.kt` in `package com.qa.flat`, a common Kotlin layout) resolves on incremental runs as on `--clean` ones (#90). When the layout path misses, the lookup now searches the files outside the batch declaring the owner's package (read from their first lines, those naming the type or constant only); the file found is a dependency of the controller, so the route follows its edits.
- **Fixed(rust)**: `self.m()` in an impl block written in a child module (`use super::Model; impl Model { … }` in `src/model/ops.rs`) binds to the imported type's method, not to a same-named type's method elsewhere in the crate (#91). The impl's methods were qualified by the impl file's module (`splitimpl::model::ops::Model::run`); a self type a `use` of the module imports from the crate now gives them the type's FQN (`splitimpl::model::Model::run`) and `enclosing_class_fqn`.
- **Fixed(indexer)**: An embedding model returning a vector count other than the entity count is an error in release builds too (#93); a `debug_assert_eq!` and a `zip` used to drop the entities without a vector from both stores while the index state recorded their files as indexed.
- **Chore(deps)**: `Cargo.lock` moves 17 packages with published advisories to their fixed, semver-compatible versions (#92): `openssl` 0.10.80, `rustls` 0.23.46, `rustls-webpki` 0.103.17, `webpki-roots`/`webpki-root-certs` 1.0.10, `quinn-proto` 0.11.19 (with `rand` 0.10), `quinn-udp` 0.5.16, `h2` 0.4.16, `cookie` 0.18.3, `url` 2.5.9, `serde_json` 1.0.157, `tokio` 1.51.6, `rand` 0.8.6 and 0.9.3, `rustix` 1.1.6, `anyhow` 1.0.103, `crossbeam-epoch` 0.9.20. `fastembed` 7.8.1 validates the row count of every embedding batch (#93). `walkdir` is no longer a direct dependency.
- **Test**: `run_incremental_e2e.sh` Tests 13–15 (#88, #89, #90), `run_index_lifecycle_e2e.sh` Tests 13–15 (#85, #86, #87) and `run_rust_e2e.sh` Tests 44–45 (#91, fixture `testing_files/rust/split_impl/`); each fails against 1.20.1 and passes now, as does the reproduction script of each issue.
- **Upgrade**: Re-index Rust repositories with `--clean` (or re-index the affected files) for the new FQNs of methods in impl blocks of child modules (#91); until then those methods keep their old FQNs. Library consumers: `EntityMappings::type_kinds` is renamed `target_kinds` and `EntityMappings` gains `extends_map`.

---

## v1.20.1

- **Fixed(endpoints)**: A Java endpoint path built from a constant brought in by `import static`, single (`import static com.x.ApiPaths.BASE`) or on demand (`import static com.x.ApiPaths.*`), resolves (#80). It stayed `<BASE>`. Static imports are kept apart from type imports (`ImportScope::static_imports`, `static_wildcards`), so call resolution is unchanged, and the constants file is a dependency of the controller, so its route follows an edit of that file (#74).
- **Fixed(endpoints)**: A Kotlin route whose top-level `const val` resolved nowhere picks it up once a file added to the package declares it, on an incremental run or under `--watch` (#81). It kept `<NAME>` until the controller changed or `--clean` ran. A package directory listed without finding the constant is now recorded as a dependency (`<dir>/*.kt`), so a `.kt` file added to it re-indexes the controller.
- **Fixed(indexer)**: A file that stays unreadable no longer makes every incremental run do a full run's work (#82). The state remembers the files the parser could not read (`unreadable_files`); such a file counts as unchanged, with a warning, until it can be read, so a run with nothing else to index reports "No files changed" again.
- **Fixed(test)**: The E2E Qdrant container turns healthy: its healthcheck ran `wget`, which the image does not ship, and now probes the port with bash's `/dev/tcp`, as `docker-compose.yml` does (#83).
- **Chore(deps)**: No yanked crate is left in `Cargo.lock` (#84): `der` 0.8.3 and `pin-project-lite` 0.2.19, and `fastembed` is built without `image-models`, whose AVIF encoder pulled `core2` (every version yanked); knot embeds text only, and 56 crates leave the build. The unused `colored` is removed, and `tree-sitter-groovy` is a dev-dependency (only the `groovy.scm` tests use it), so builds no longer warn about unused dependencies.
- **Test**: `run_java_e2e.sh` Test 77 (#80), `run_incremental_e2e.sh` Tests 11–12 (#80, #81) and the extended `run_index_lifecycle_e2e.sh` Test 11 (#82); each fails against 1.20.0 and passes now, as does the reproduction script of each issue.
- **Upgrade**: No re-index needed. A Kotlin controller indexed by 1.20.0 records the directories it listed after its next re-index (or a `--clean` run). Library consumers: `ImportScope` gains `static_imports` and `static_wildcards`, and `IndexState` gains `unreadable_files`; struct literals need the new fields or `..Default::default()`.

---

## v1.20.0

- **Fixed(indexer)**: A supported file the indexer cannot read (permissions) no longer makes every incremental run exit 1 with "Failed to read file for hashing" before indexing anything (#73). It is classified as changed, and the parser skips it with a warning, as a `--clean` run does: the other changes are indexed, its entities are removed, and it is indexed again once readable. The parser used to skip unreadable files silently; it now logs a warning naming the file.
- **Fixed(endpoints)**: An endpoint path built from a constant of another file follows an incremental edit of that file alone (#74). The state file now records, for each file whose endpoint paths use constants of other files, every file they were looked up in (`file_dependencies`), and an unchanged file is re-indexed when one of them is modified, added or deleted.
- **Fixed(jvm)**: Java records are indexed as classes, with their `implements` clause, so `IMPLEMENTS` and `OVERRIDES` edges link them and `explore`/`search`/`callers` list them (#75). Only their methods were indexed.
- **Fixed(indexer)**: Moving a file to another directory keeps the edges from unchanged callers (#76). A move is a deletion plus an addition, and edges into deleted files were dropped; they are now captured too and re-pointed at the entity with the same FQN, kind and signature in a file the run indexed. This covers files whose FQNs do not depend on their path (C, a Kotlin file moved within its package).
- **Fixed(watch)**: `--watch` indexes a file saved during its initial run (#77). The watcher started only once the initial run had ended, so such a change stayed unindexed until another one; it now starts before.
- **Fixed(jvm)**: A Java method overriding a Kotlin interface method links when their parameter types are the same JVM type spelled differently (#78): `Int`/`int`/`Integer`, `IntArray`/`int[]`, `Array<String>`/`String[]`, `MutableList`/`List`, `Any`/`Object`. Only a Kotlin signature compared with a Java or Groovy one is read this way; within one language, types still compare as written (Java's `m(long)` does not override `m(Long)`).
- **Fixed(endpoints)**: A Kotlin endpoint path resolves a top-level `const val` declared in another file: of the controller's package, imported (alias included), imported from an object, or imported on demand (#79). It stayed `<NAME>`.
- **Test**: `run_index_lifecycle_e2e.sh` Tests 11–12 (#73, #77), `run_incremental_e2e.sh` Tests 8–10 (#74, #76, #74 with #79), `run_java_e2e.sh` Tests 74–76 (#75) and `run_kotlin_e2e.sh` Tests 33–36 (#79, #78); each fails against 1.19.0 and passes now (Test 36 is a control), as does the reproduction script of each issue.
- **Known**: follow-ups found while fixing these are filed as #80 (Java `import static` route constants), #81 (a Kotlin top-level constant declared in a file added later), #82 (a file that stays unreadable re-runs the pipeline on every run), #83 (the E2E Qdrant healthcheck) and #84 (yanked crates and unused dependencies).
- **Upgrade**: No re-index needed. The constants files of #74 are recorded when a file is parsed, so an endpoint file indexed by an earlier version follows them after its next re-index (or a `--clean` run). Library consumers: `ParseCallbacks` gains `on_file_dependencies`, `IndexState` gains `file_dependencies` (struct literals need the field or `..Default::default()`), `IndexState::update_files` and `ParsedFiles` take the dependencies, `IncomingEdgeExt::restore_incoming_edges` takes the files the run re-indexed, and `watch::RepoWatcher` starts a watcher before a run (`setup_watch_mode` is unchanged).

---

## v1.19.0

- **Fixed(security)**: `explore_file` / `knot explore` bind the path of their "did you mean" lookup as a Cypher parameter (#71). The path was written into a string literal of the query, so a filename with an apostrophe (`it's_util.py`) got no candidates, and a crafted path could rewrite the query: one `explore` call deleted every entity of every repository. The MCP tool takes that path from the model, so indexed content could trigger it. Every version since v1.5.1 is affected; upgrading is recommended.
- **Fixed(indexer)**: The index state records the hash of each file as the parser read it, instead of reading every parsed file again once the run ends (#66). A file deleted during a run (a checkout, an editor's temporary file) made the run exit 1 at "Updating index state" after everything was ingested; it is now removed by the next run. A file edited during a run recorded its new hash over its old entities, so its edit was never indexed; the next run now re-indexes it.
- **Fixed(callers)**: Re-indexing a C# class alone keeps its `EXTENDS`, `IMPLEMENTS` and `OVERRIDES` edges to unchanged base classes and interfaces (#67). Type references resolved by name only kept candidates of a known type kind, and only the batch's kinds were known, so a supertype outside the batch was dropped; Java and Kotlin escaped through their import resolution. Type-like entities read from the graph now carry their kind (`EntityMappings::type_kinds`), which also lets such references resolve to dependency repositories.
- **Fixed(repos)**: `knot deps` / `list_repo_dependencies` follow the build manifests (#68). A dependency removed from a manifest kept its `DEPENDS_ON` edge, even after `--clean`; the next run of the consumer now deletes the edges its declarations no longer resolve to.
- **Fixed(watch)**: `--watch` follows directories moved out of the repository, deleted, renamed or moved in (#69). It only reacted to paths of supported files, and a directory move reports the directory alone. File reads and directory listings no longer trigger runs: every run raised them for the files it hashes, so after one edit the watcher re-ran a no-op run about twice a second until stopped (19 runs in 10 s on a small repository). A change saved during a run is handled after it instead of being discarded. Watch mode uses `notify` directly; `notify-debouncer-mini` leaves the dependencies.
- **Fixed(indexer)**: An unreadable `.knot/index_state.json` (truncated, corrupt) no longer stops every run with "Failed to deserialize index state JSON" (#70): the run logs a warning naming the file and indexes every file. The state is written to a temporary file renamed over the old one, so an interrupted save leaves the previous state.
- **Fixed(explore)**: An absolute path under a `KNOT_REPO_PATH` that is a symlink resolves to its repo-relative form for `explore_file`, `knot explore` and `knot files --path` (#71). From an ancestor directory, it resolved against the current directory and matched nothing.
- **Fixed(mcp)**: `list_repo_dependencies` floors a negative `max_depth` to 1, with a notice, as its schema says (#72); it fell back to the default depth of 3.
- **Test**: `run_index_lifecycle_e2e.sh` Tests 7–10 (#66, #70, #69, #71), `run_incremental_e2e.sh` Test 7 (#67) and `run_cross_repo_dep_e2e.sh` Tests 11–12 (#68, #72); every test fails against 1.18.0 and passes now, as does the reproduction script of each issue. All 24 suites pass, and knot-server builds against this version.
- **Upgrade**: No re-index needed. Library consumers: `ParseCallbacks` gains the `on_file_read` field, `EntityMappings` the `type_kinds` field, `IndexState::update_files` takes the hashes read by the parser (and `update_index_state` a `ParsedFiles`), and `GraphDb::find_files_by_suffix` takes the path instead of a query fragment (`ends_with_suffix_query` is removed); struct literals of the first two need the new field or `..Default::default()`.

---

## v1.18.0

- **Fixed(security)**: Discovery no longer follows symlinks (#58). A file symlink inside the repository pointing outside it was read and indexed, so its code reached Neo4j, Qdrant and `search`/`explore`. Only regular files are indexed now; symlinks to files inside the repository are skipped too, as duplicates, and symlinked directories were already not traversed.
- **Fixed(indexer)**: A run that wipes the repository from the databases (`--clean`, or a full index) deletes `.knot/index_state.json` first (#59). A `--clean` run failing after its wipe (an embedder that cannot start, a database error) left the old state on disk and the `:Repository` node in the graph, so every later incremental run reported "No files changed" over an empty index; the next run now indexes every file.
- **Fixed(indexer)**: `.knot/` directories are never indexed (#60). With `--include-config-files`, knot indexed its own `index_state.json` (and could index the JSON files of its model cache) and re-indexed it on every run, so an unchanged repository never reported "No files changed".
- **Fixed(callers)**: Re-indexing a Java/Kotlin/Groovy/C# class alone keeps its `OVERRIDES` edges to the unchanged supertypes it extends or implements (#61). The overrides pass only saw the files of the run, so after an incremental run the edited class lost its *Overrides* group, and its methods their *Overridden by* and *Dispatched calls* groups, until the next `--clean`. The pass now reads the supertypes outside the batch, their ancestors and their same-named methods from the graph (`src/db/graph/supertypes.rs`), within the repository. A method newly added to a supertype re-indexed alone still gains no edge from its unchanged subtypes until they are re-indexed.
- **Fixed(indexer)**: Deleting the last supported file of a repository removes its entities (#62). The run stopped at "No supported source files found." before classifying the tracked files as deleted. The classification line is also logged once per run, with the right unchanged count: it was logged twice, and the second time underflowed (`18446744073709551615 unchanged`) when files were deleted.
- **Fixed(explore)**: `knot files --path` / `list_files` globs match in O(pattern × path) whatever the number of `**` (#63); the backtracking matcher took minutes from about ten `**` against a deep path.
- **Fixed(indexer)**: The state file records the repository name (#64). A directory indexed under two `--repo-name` values shares one state file, so one name's run made the other's next run classify an edited file as unchanged. A run under another name than the one recorded now indexes every file; a state file written by an earlier version carries no name and is trusted.
- **Changed(embed)**: fastembed 6.0.3 → 7.8.0, `ort` 2.0.0-rc.13 → rc.15 (#65), with the pure-Rust `fancy-regex` tokenizer backend instead of the Oniguruma C library (`onig`/`onig_sys` leave the dependency tree). Among the 7.x fixes: `embed` pools each batch before running the next (peak memory bounded by the batch size), and a missing ONNX Runtime under `ort-load-dynamic` returns an error instead of panicking. fastembed 7 stopped matching the lower- and mixed-case forms of BGE's special tokens (`[sep]`, `x[mask]`); knot registers them again (`EmbedModelChoice::legacy_normalized_special_tokens`), so token IDs stay those of 6.0.3. Parity gate on 617 texts (600 real `embed_text` values, 17 synthetic ASCII/Unicode/special-token cases), both models: identical token IDs, minimum cosine 1.00000000, largest component difference 3.6e-7 (ONNX Runtime 1.28 → 1.31 float noise), identical top-10 retrieval for 600 queries; `fancy-regex` and Oniguruma give the same results (`docs/measurements/fastembed7_parity.md`).
- **Fixed(build)**: macOS builds link Clang's runtime (`libclang_rt.osx.a`, new `build.rs`): ONNX Runtime 1.31's prebuilt CoreML code calls `__isPlatformVersionAtLeast`, which std defines but LTO builds drop, so the Apple Silicon release binaries failed to link.
- **Changed(build)**: With `ort-load-dynamic`, the minimum ONNX Runtime rises from 1.27 to 1.31 (the `api-31` level of `ort` rc.15). The README installs Microsoft's official build from its NuGet package, since the GitHub release URL it gave no longer resolves; the error shown for a missing library points there too.
- **Fixed(test)**: The ignored `bge_query_and_passage_vectors_differ_by_prefix` test selected `BGESmallENV15`, which knot rejects; it runs `BGEBaseENV15` (768 dimensions) and passes.
- **Test**: New `tests/run_index_lifecycle_e2e.sh` (#58, #59, #60, #62, #63, #64) and `run_incremental_e2e.sh` Test 6 (#61); every test fails against 1.17.0 and passes now, as does the reproduction script of each issue. All 24 suites pass. The `ort-load-dynamic` build runs inference with ONNX Runtime 1.31.0 for both models, and knot-server builds against this version.
- **Upgrade**: No re-index needed. `ort-load-dynamic` users need ONNX Runtime 1.31 or newer. Library consumers: `IndexState` gains the public `repo_name` field and `EmbedModelChoice` the public `legacy_normalized_special_tokens` field, so struct literals of either type no longer compile (`IndexState::default()` and `EmbedModelChoice::from_str` are unaffected).

---

## v1.17.0

- **Changed(indexer)**: An incremental run no longer trusts a `.knot/index_state.json` that outlived the databases (#57). When the state file tracks files of a repository and Neo4j has no `:Repository` node for it (databases emptied or replaced, or the repository deleted from them), the run logs a warning and indexes every file, instead of classifying them all as unchanged and indexing nothing. Every completed run upserts that node before it saves the state, so a consistent index is never re-indexed. The check costs one Cypher query per non-`--clean` run, watch-mode runs included.
- **Fixed(e2e)**: Every suite honours `KNOT_SKIP_BUILD=1` (#55). 18 of the 23 suites called `cargo build` and `cargo run` regardless, so the CI *E2E Integration Tests* job rebuilt knot (about 9.5 of its 28 minutes) and tested binaries other than the ones *Build Release Binaries* produced; binaries built with `--features ort-load-dynamic` were replaced by default ones. The suites now source `tests/lib/knot_bins.sh`, which builds the three binaries unless `KNOT_SKIP_BUILD=1` (or `KNOT_BIN_DIR` points at other binaries) and exports `KNOT_INDEXER_BIN`, `KNOT_CLI_BIN` and `KNOT_MCP_BIN`. The orchestrator builds once and the suites never call `cargo`.
- **Changed(e2e)**: Graph assertions query Neo4j over its HTTP API with `curl` and `jq` (`tests/lib/neo4j_query.sh`) instead of `docker exec … cypher-shell` or a host `cypher-shell` (#56), in 10 suites and `tests/lib/assert_neo4j_relationships.sh`. A rejected query prints the query and Neo4j's error; failing assertions print their query. Relationship checks return `type(r)`, since HTTP returns a relationship as its property map.
- **Added(e2e)**: `KNOT_E2E_EXTERNAL_DB=1 ./tests/run_all_e2e_fast.sh` runs against databases that are already up on the e2e ports (#57): no Docker command, ports probed with bash's `/dev/tcp` plus a Cypher `RETURN 1`, databases left running. Each suite that indexes a fixed fixture directory deletes its `.knot/index_state.json` first, so it passes again after the databases are emptied. The README documents addresses, credentials and variables.
- **Added(ci)**: `tests/lint_e2e_scripts.sh` (`make e2e-lint`, part of `make check` and of the CI `test-unit` job) fails when a script does not parse, a suite calls `cargo`, or a script uses `docker exec`.
- **Test**: New `run_incremental_e2e.sh` Test 5 wipes the repository from Neo4j and Qdrant and re-indexes without `--clean`; it failed before the indexer change. Unit tests cover dropping and keeping the state. Verified: all 23 suites pass with Docker-managed databases, and with `KNOT_E2E_EXTERNAL_DB=1 KNOT_SKIP_BUILD=1` against empty databases with neither `docker`, `nc`, `cypher-shell` nor `cargo` on `PATH` (no `Compiling` line); suites run alone pass twice in a row with the databases emptied in between.
- **Upgrade**: No re-index needed.

---

## v1.16.2

- **Changed(build)**: The project builds with Rust 1.100.0. The Docker build stage moves from `rust:1.99-slim-trixie` to `rust:1.100-slim-trixie`, and a new `rust-toolchain.toml` pins `channel = "1.100.0"` with the `rustfmt` and `clippy` components. Cargo resolves that file before the rustup default, so a local build, the workflows and the release pipeline all compile with the same compiler instead of following whatever stable the machine carries.
- **Changed(ci)**: Every GitHub workflow installs Rust 1.100.0 explicitly (`dtolnay/rust-toolchain@1.100.0`) instead of the moving `stable` ref. The `build-local-artifacts` job of the release workflow now pins the toolchain before `dist build`, so the binaries published in a GitHub Release are compiled with 1.100.0 rather than the stable the runner happened to ship. The pin is a hand-written addition, kept out of `dist init`'s reach by the existing `allow-dirty = ["ci"]` in `dist-workspace.toml`.
- **Test**: Nothing else changed. The full gate is green on 1.100.0 without touching a single source file: `cargo fmt -- --check`, `cargo clippy --all-targets --all-features -- -D warnings`, 1 824 unit tests, the duplication gate (0.9% exact, 1.6% near) and all 23 E2E suites.
- **Upgrade**: No re-index needed. `Cargo.lock` only records the new package version.

---

## v1.16.1

- **Fixed(mcp)**: `explore_file` no longer returns a partial `structuredContent` (knot-server#12). It held only `markup_count` and `markup_references` (plus `ambiguous_path_candidates` when present), while the outline was only in the text. MCP clients that read `structuredContent` when it is present lost the whole file outline. The tool now returns text only, like the other six tools; the text already carries the markup summary and the ambiguous path candidates.
- **Changed(mcp)**: The `serverInfo` description and the `explore_file`, `find_callers` and `search_hybrid_context` descriptions list every indexed language family instead of only Java/TypeScript (or Java, Kotlin, C# and TypeScript).
- **Upgrade**: No re-index needed.

---

## v1.16.0

- **Added(build)**: `ort-load-dynamic` cargo feature (#54). The default build links the prebuilt static ONNX Runtime that `ort` downloads, which needs glibc 2.38+ / libstdc++ 13+ to link and a CPU with AVX to run (`Illegal instruction` otherwise). With `--features ort-load-dynamic`, nothing is downloaded or linked, and the binaries load Microsoft's official shared library at run time from `ORT_DYLIB_PATH`. It must be ONNX Runtime 1.27 or newer; 1.28.0 is the version `ort` targets. The binaries built this way need glibc 2.34 and no libstdc++. Library consumers (knot-lite, knot-server) forward it with `ort-load-dynamic = ["knot/ort-load-dynamic"]`. The default build is unchanged.
- **Added(embed)**: With that feature, `Embedder::init` loads ONNX Runtime before any model download. A missing or too old library becomes an error naming `ORT_DYLIB_PATH` and the minimum version, instead of a panic in the first embedding call. `pipeline::embed::runtime::ensure_loaded()` is public so consumers can check earlier, and it is a no-op in the default build. The first outcome is cached for the process, because `ort` 2.0.0-rc.13 cannot safely retry a failed load.
- **Changed(build)**: `make build` / `make install` and the CI binaries for E2E build with default features instead of `--all-features`, which would now turn on `ort-load-dynamic` and require the shared library at run time. Clippy and unit tests keep `--all-features`.
- **Test**: Unit tests (feature `ort-load-dynamic`, so they run under `--all-features`) cover the library path resolution, the error message, the cached failure, and `Embedder` init failing before any download.
- **Upgrade**: No re-index needed. Default builds are unchanged.

---

## v1.15.1

- **Fixed(indexer)**: Incremental runs no longer leave stale duplicates of the entities of modified files (#53). The previous entities of a modified file were never deleted: the deletion compared the discovered paths (under the repository root) with the repo-relative `file_path` stored since v1.5.1, so nothing matched. Entities whose UUID did not change were overwritten, but every entity that moved to another line or was removed from the file survived next to its new copy, with its edges, in Neo4j and Qdrant. `find_callers` then resolved several targets and listed each caller twice, and `explore_file` and search showed members that no longer exist. Measured on a live knot-server index of 15 repositories, by comparing duplicates before and after one `--clean` re-index: about 6 100 stale entities in 10 of them (2 584 in browser-control-mcp, 2 212 in knot, 569 in knot-server).
- **Fixed(indexer)**: Edges from unchanged files into a modified file survive its re-indexing. Since its entities are now deleted and re-created, the edges from files that are not re-parsed (and from other repositories) are captured before the deletion and re-pointed at the re-indexed entity with the same file, FQN, kind and signature, the nearest by line when several match. Edges into entities that no longer exist are dropped.
- **Test**: New suite `run_incremental_e2e.sh` (fixture `testing_files/incremental/`): a repository is indexed, then changed and re-indexed incrementally. A method moved down, a method removed and a file deleted must leave one copy of each entity in explore, callers (CLI and MCP) and search. The edge from an unchanged caller must follow the moved method, and the edge into the removed one must disappear. Unit tests cover the repo-relative deletion keys and the edge restoration grouping and query.
- **Upgrade**: Run `knot-indexer --clean` once on repositories indexed incrementally since v1.5.1 to drop the duplicates already stored. Later incremental runs keep the index clean.

---

## v1.15.0

- **Changed(callers)**: Compact `find_callers` answers (#52). The Markdown answer of the MCP tool and of `knot callers --output markdown` keeps every count but lists only what an agent needs. References made from test code (test files, Rust `#[cfg(test)]`) are counted and not listed: each group ends with `+N in tests`, and the `Found` line states how many there are. A single-repository answer names its repository once, on the `Found` line, as `(repo: name)`, while a multi-repository answer still labels every row. Rows are one line each, with the signature on that line when it is not empty, and a file's `<module>` row (its import) is folded into the file's other rows. Row shape is unchanged (`- **\`name\`** (kind) at \`path:line\``) and so is the JSON output, which lists every row.
- **Added(callers)**: `include_tests` parameter on `find_callers` (CLI `--include-tests`) lists the references made from test code.
- **Fixed(search)**: Reference rows now carry `is_test_context`, so the search summaries of #50 count Rust `#[cfg(test)]` callers as test code. The reference queries did not return the flag before, so those callers were reported as production callers. JSON rows gain the `is_test_context` field.
- **Docs**: Token-efficiency benchmark re-run on today's snapshots (spring-ai `b6b5767`, puppeteer `08e7b1a`, knot `421b515`): **87.4% fewer tokens (≈7.9×)** across the nine tasks, against 76.1% with v1.14.1 and 73.5% with v1.12.4 on the same snapshots. The `callers` rows went from 29 772 to 4 372 tokens. Listing test references too brings the total to 80.4%. The raw measurements now record the knot version and the snapshot commits.
- **Test**: Java E2E tests 70–73 (fixture `testing_files/java/compact_callers/`) cover production rows listed and test rows counted, `include_tests` through MCP and the CLI, the single repository label, one line per row and folded import rows. TypeScript E2E tests 2–8 pass `include_tests`, because their fixture `test_typescript.ts` is test code by name. Unit tests cover the compact formatter.
- **Upgrade**: No re-index needed. Consumers that parse the Markdown answer must expect test references as a `+N in tests` line and the repository label on the `Found` line for single-repository answers.

---

## v1.14.1

- **Fixed(http)**: HTTP client links are relinked in one serialized transaction (#46). Every indexer run replaced all `HTTP_CALLS` edges in two separate statements after reading its inputs outside any transaction, so two runs finishing together (knot-server cluster nodes sharing Neo4j) could leave the edges missing for a moment, or keep a set computed from a stale snapshot until the next run. The relink pass (repository facts, inputs, delete, create) now runs in one transaction that first locks the singleton `:HttpCallsLock` node, unique by a new constraint created at startup. A concurrent pass waits until it commits, so the last pass sees every committed repository and readers never see the edges half replaced. A failed pass is rolled back and retried up to three times.
- **Added(graph)**: The subgraph query accepts `HTTP_CALLS`, so knot-server's graph API can draw client call → endpoint edges.
- **Test**: The HTTP client E2E suite re-indexes its three repositories concurrently with `--clean`, twice, and checks that the links converge. Unit test for the subgraph relationship allow-list.
- **Upgrade**: No re-index needed.

---

## v1.14.0

- **Added(java, kotlin)**: HTTP client calls are linked to the endpoints they hit (#46). Every routed method of a declarative client — OpenFeign (`@FeignClient`), MicroProfile REST Client (`@RegisterRestClient`), Spring HTTP interface (`@GetExchange`/`@HttpExchange`) — and every imperative call — `RestTemplate` (`getForObject`, `postForEntity`, `exchange(url, HttpMethod.X, …)`, …), `WebClient` / `RestClient` (`.get().uri(…)`, `.method(HttpMethod.X).uri(…)`, `uriBuilder` lambdas) — becomes an `http_client_call` entity named `<METHOD> <path>` with the client's base URL path applied. After every indexer run, `HTTP_CALLS` edges (`heuristic: true`) are recomputed across every indexed repository, so the links do not depend on indexing order and need no build dependency between client and server. A call links to the endpoint matching it best: same verb (or `ANY`), same segments with `{variable}` wildcards and at least one literal segment, the server's context path optional, the most literal endpoint winning (`/items/{id}` over `/items/export`); when the Feign service name or URL host matches a server's `spring.application.name` / `quarkus.application.name`, only that server's endpoints are candidates; a tie links nothing.
- **Added(config)**: Base URLs and server facts are read from the repository's `application*` / `bootstrap*` `.yml|.yaml|.properties` and `microprofile-config.properties` (test sources excluded), even without `--include-config-files`: Feign `url` / `spring.cloud.openfeign.client.config.<name>.url`, `quarkus.rest-client.<key>.url`, `<key>/mp-rest/url`, `${prop:default}` placeholders, `@Value("${…}")` fields and constructor parameters, and the server context path (`server.servlet.context-path`, `spring.mvc.servlet.path`, `quarkus.http.root-path`, `@ApplicationPath`, …). Imperative URLs are evaluated from literals, concatenation, Kotlin templates, constants, `URI.create`, `String.format` and `UriComponentsBuilder`; an unknown leading part stands for scheme and host, an unknown later part for a `{variable}` segment, and a relative URL takes the base of the file's single `baseUrl(…)` / `rootUri(…)` builder call. Imperative calls in test code are skipped.
- **Added(callers)**: `find_callers` on a handler or endpoint lists the client calls under **HTTP callers (heuristic: client call → endpoint)**; `explore_file` groups a client's calls under **HTTP Client Calls**; search results count them (`HTTP callers N`).
- **Added(callers)**: One overload is addressable by its parameter list (#37). `com.x.Foo.bar(int, int)` resolves `com.x.Foo.bar` with the usual tiers, then keeps the overloads whose declared parameter types match — simple type names, generic arguments compared only when written, arrays and varargs as `[]` or `...`, `name: Type` for Kotlin/TypeScript. When none matches, the answer lists the declared overloads; the bare FQN labels each overload by its parameter list (`### Target: com.x.Foo.bar(int, int)`). Query-side only: existing indexes work without a re-index.
- **Fixed(resolve)**: Calls on receivers of unknown type no longer bind to an unrelated repository method that merely shares the callee's name (#42). In Java and Kotlin, the "declared once" fallback now requires the target's type to be visible from the caller's file (its package, an import, or a type nested in an imported one), and a Java `var x = new Foo()` local is typed `Foo`. Measured on spring-ai: 93 false `CALLS` edges removed (Reactor `ctx.put`, Elasticsearch and SDK builders), 363 correct edges added, 8 correct edges lost (`var` receivers typed by a method's return value).
- **Test**: New suite `run_http_clients_e2e.sh` (fixtures `testing_files/http_clients/`: a client repository indexed before two servers) covering every client type, configuration placeholders, context paths, ambiguous and more specific endpoints, test-code exclusion and stability after a re-index. Java E2E tests 63–66 and TypeScript E2E tests 31–32 cover overload addressing; Java E2E tests 67–69 (fixture `testing_files/java/untyped_receivers/`) cover untyped receivers. Unit tests cover the configuration loader, client extraction, imperative call detection and URL evaluation, the matcher, overload parameter matching and JVM visibility. The imperative extraction was checked on spring-ai: 35 calls found, all genuine HTTP calls.
- **Upgrade**: Re-index Java and Kotlin repositories with `knot-indexer --clean` to build the HTTP client calls and drop the false `CALLS` edges of untyped receivers. A change to a client's configuration alone is applied on the next `--clean` run; server facts are refreshed on every run.

---

## v1.13.0

- **Added(search)**: Compact search answers for LLM agents (#50). Each relationship summary is a single line whose samples are relative to the result's file — `name (same file)` in that file, the file name only elsewhere (the full path is one `find_callers` away) — and that ends with `… +N more` when the samples are partial. Callers and usages in test code (`is_test_path` or `#[cfg(test)]`) stay in the counts, which still match `find_callers`, but are reported as `N in tests` and listed only with the new `include_tests` parameter (CLI `--include-tests`). `Calls:` is one line capped at 8 items; signatures print on one line and empty ones (`()`) are omitted; documentation keeps its first paragraph without `@param`/`@return` tags; a result declared in a file already shown refers to the earlier result instead of repeating the path. JSON output gains `*_test_count` / `*_test_samples`, and `*_samples` now holds production rows only.
- **Added(search)**: `detail` parameter on `search_hybrid_context` (CLI `--detail`): `full` (default) or `brief`, one line per result — `name (kind) — file:line — called by N, calls M`. An unknown value is rejected.
- **Changed(explore)**: `explore_file` puts the compact signature on the entity line, cuts documentation previews at the first sentence (read across line breaks, at most 200 characters), and groups Imports / Referenced Types by declaring file, names only. Measured on 8 searches and 3 files over 4 repositories: search `full` answers are 28% shorter, `brief` answers 82% shorter, `explore_file` answers 24% shorter.
- **Fixed(typescript, javascript)**: `this.x` reads and writes are no longer stored as `CALLS` edges (#49). A `this.<member>` that is not the callee of a call becomes a member access: it produces a `REFERENCES` edge to a field or constant and a `CALLS` edge only to a method or getter (`this.total`, `app.use(this.handler)`). `find_callers` on a field lists its readers and writers as references, and search `Calls:` lists no longer fill up with fields. An arrow-function class field passed as `app.use(this.handler)` now produces `REFERENCES` instead of `CALLS`.
- **Fixed(resolve)**: Calls to imported functions declared in unchanged files are kept on incremental runs. The #48 callable-kind filter treated the unknown kind of an entity outside the batch as non-callable, so v1.12.3 and v1.12.4 dropped these `CALLS` edges on every incremental re-index; only a target known to be a field or constant is now rejected.
- **Test**: TypeScript E2E tests 23–27 (fixture `testing_files/typescript/this_access/`) cover field reads/writes as references, `this.m()` and getter reads as calls; test 20 no longer expects a field read as a call. Tests 28–29 cover same-file samples, one-line summaries, `detail: "brief"` through CLI and MCP and the rejection of an unknown `detail`. Unit tests cover member-access classification, the edge type per target kind, imported targets outside the batch, test-caller sampling, sample compaction, list caps, compact signatures, documentation summaries and grouped imports.
- **Upgrade**: Re-index TypeScript and JavaScript repositories with `knot-indexer --clean` to replace the field-access `CALLS` edges and restore calls lost by incremental runs of v1.12.3/v1.12.4. Consumers that parse the markdown output must adapt: the `Sample callers:` blocks and the `showing X of Y (truncated)` notice are gone.

---

## v1.12.4

- **Fixed(typescript)**: Class members no longer take the decorators of an earlier member (#47). tree-sitter-typescript emits member decorators as siblings in `class_body`, and the fallback scanned the class body forwards from its first child, so every member after the first decorated one reported that member's decorators (`plain`, `reset` and `update` all showed `@computed` in a MobX store). The scan now walks backwards from the member, collecting only the contiguous decorators written directly before it, skipping comments and anonymous tokens (so `@Component(...) export class X` keeps its decorators) and stopping at any other node. `explore_file`, search and the stored `decorators` field are corrected for decorator-heavy classes (MobX stores, Angular components, NestJS controllers).
- **Test**: TypeScript E2E test 22 (fixture `testing_files/typescript/decorators/cart.store.ts`) checks per-member decorators through CLI and MCP. Unit tests cover per-member decorators on the TypeScript and TSX grammars (including a comment between decorators) and decorators before `export class`.
- **Chore(ci)**: Build the `aarch64-apple-darwin` release artifact on `macos-15`. dist 0.31 defaults to `macos-14`, whose runner image GitHub retires on 2026-11-02; its brownout failed the v1.12.3 release, so v1.12.3 has no GitHub Release binaries (it is on crates.io).
- **Upgrade**: Re-index TypeScript repositories with `knot-indexer --clean` to correct the stored decorators.

---

## v1.12.3

- **Fixed(typescript, javascript)**: Function locals and parameters passed as arguments no longer produce cross-module calls to unrelated fields (#48). In `extract_callback_arguments`, identifiers declared in an enclosing function scope (parameters, `const`/`let`/`var`, destructuring patterns, `for`/`for..of`/`for..in` loops, and `catch` clauses) are treated as values rather than callback references; module-level declarations and imports (`app.use(authHandler)`) continue to be recorded as callbacks.
- **Fixed(resolve)**: Receiverless JavaScript and TypeScript calls are restricted to module scope and callable entity kinds (#48). Source files track their imported bindings (`import` and `require`, including destructuring) in `ImportScope::module_bindings`. A receiverless call now only binds to declarations in the same file or imported bindings, and only targets callable entities (`Function`, `Method`, `Class` or same-file import aliases) — never class fields or constants of unrelated modules.
- **Test**: TypeScript E2E tests 20–21 (fixture `testing_files/typescript/callback_arguments/`): verifying a local argument and a parameter passed to a function call do not create `CALLS` edges to cross-module fields. Unit tests cover function-scope binding exclusion, module-scope import tracking, and callable-only bare call resolution.
- **Upgrade**: Re-index TypeScript and JavaScript repositories with `knot-indexer --clean` to remove false `CALLS` edges across modules.

---

## v1.12.2

- **Fixed(groovy)**: Calls whose only argument is a trailing closure are detected (#44). Both receiver calls (`parts.each { ... }`) and bare DSL-style calls (`withLock { ... }`) now produce a `CALLS` intent with arity one, so repository methods invoked only through this syntax no longer look unused to `find_callers`. Calls with parentheses followed by a closure keep their existing arity calculation, and assignments, control flow, type declarations, paren-less anonymous class bodies (`new Handler { ... }`) and closure-valued properties do not become calls.
- **Test**: Groovy E2E Group L (tests L1–L2) resolves receiver and bare repository methods called only with a trailing closure through both CLI and MCP, including a parenthesized call inside the closure body. Parser unit tests cover receiver and bare closure-only calls, their arity, one-line methods, call attribution and false-positive guards.
- **Upgrade**: Re-index Groovy repositories with `knot-indexer --clean` to add the missing `CALLS` edges.

---

## v1.12.1

- **Fixed(groovy)**: A receiver call `a.b(..)` is no longer also reported as a bare call `b(..)` (#43). The lexical call scanner matched `a.b(` as a receiver call, then read `b` again as the next word and reported it a second time without a receiver. That copy went through the bare-name fallback, which binds a callee name declared exactly once in the repository whatever the receiver's type, so `Canvas.render('x', 80)` on an unindexed type became a caller of the repository's only `Template.render` — the external-type guard from #32 applies only to calls that carry their receiver. The scanner now skips the receiver path and the method name after a receiver call, and the receiver keeps its whole dotted path (`StringUtils.INSTANCE.countWords(..)` → receiver `StringUtils.INSTANCE`, so a Kotlin `object` called from Groovy still resolves); chained calls (`a.b().c()`) and calls nested in the arguments are still reported.
- **Test**: Groovy E2E Group K (test K1): a call on an unindexed type, on its own line and in a one-line method, is not a caller of the repository's unique same-named method, while a call through a receiver of the declaring type is. Parser unit test for plain, chained, nested, `this.` and dotted-path (`StringUtils.INSTANCE.`) receiver calls.
- **Upgrade**: Re-index Groovy repositories with `knot-indexer --clean` to drop the false `CALLS` edges.

---

## v1.12.0

- **Added(java, kotlin)**: HTTP endpoint catalogue (#33, phase 1). JAX-RS (class/method `@Path` + `@GET`/`@POST`/`@PUT`/`@DELETE`/`@PATCH`/`@HEAD`/`@OPTIONS`) and Spring MVC (class `@RequestMapping` + `@GetMapping`/`@PostMapping`/`@PutMapping`/`@DeleteMapping`/`@PatchMapping` or `@RequestMapping(method = …)`) handlers produce one `http_endpoint` entity per `<METHOD> <path>`, linked to the handler by a new `ROUTES_TO` edge. Class and method paths are joined and normalized, path arrays expand, path-variable patterns are dropped (`{id: [0-9]+}` → `{id}`), and a `@RequestMapping` without `method` is `ANY`. Paths built from string constants resolve: literals, `+` concatenation, Kotlin `const val` templates, constants of the same file (Java `static final` fields and interface constants, Kotlin top-level/object/companion `const val`) and constants declared in another file of the repository, located through the endpoint file's imports and package, then among the parsed files or by the `<package>/<Type>.java|.kt` layout (so an incremental run that re-parses only the controller still resolves them). Declarative clients (`@FeignClient`, `@RegisterRestClient` interfaces) are not endpoints. Paths are relative to the application: the context path is not applied.
- **Added**: `list_endpoints` MCP tool and `knot endpoints` CLI command (`--method`, `--path`, `--repo`, table/markdown/JSON). The path filter is a segment-wise prefix in which an endpoint's `{variable}` segment matches any value, so a concrete URL (`/api/owners/42`) finds its endpoint. `find_callers` gains an **HTTP routes** bucket (`routes_to`), so a handler reached only over HTTP is never reported as unused; `explore_file` groups endpoints under **HTTP Endpoints**; the subgraph query (used by knot-server's graph API) accepts `ROUTES_TO`. knot-server's `/mcp` endpoint serves the new tool through the shared tool list.
- **Fixed(kotlin)**: Class annotations are recorded when tree-sitter-kotlin-ng parses them as an expression before the declaration (`@RestController\n@RequestMapping("/api")\nclass …` with a body); previously the class had no decorators.
- **Test**: Java E2E tests 56–62 (fixture `testing_files/java/http_endpoints/`: JAX-RS resource with an interface constant from another file, Spring controller, Feign client) and Kotlin E2E tests 31–32 (fixture `testing_files/kotlin/http_endpoints/`). Unit tests for the annotation reader, constant evaluation, path normalization, each framework, client exclusion, cross-file constants (same batch and disk-only), the `ROUTES_TO` resolution, the endpoint filters and the Kotlin class annotations. Measured on spring-petclinic (17/17 endpoints), jhipster-sample-app (48/48), tut-spring-boot-kotlin (6/6) and quarkus-super-heroes (3/3; its REST clients excluded, its OpenAPI-generated interfaces are not in the source tree).
- **Upgrade**: Re-index Java and Kotlin repositories with `knot-indexer --clean` to build the endpoints.

---

## v1.11.16

- **Fixed(resolve)**: Same-named Java/Kotlin types in different packages resolve through the caller's imports and package (#45). A call on a receiver typed `Config` bound to whichever `Config` had the lexicographically smallest FQN, and a type reference or `extends` to an ambiguous name produced no edge at all. Java and Kotlin entities now carry their file's package and imports (`ImportScope`: single-type imports keyed by simple name or Kotlin `as` alias, and on-demand imports; static imports are left out). An unqualified, capitalized type name is pinned, in Java/Kotlin precedence order, to a single-type import, then a type of the caller's own package, then an on-demand import. A pinned type binds calls only within itself and its own supertypes (the extends map is now also keyed by FQN, so a pinned type never borrows the parents of a homonym), applies to receivers named after their type (Kotlin `config.load()` → `Config`), and resolves `extends` / type references to that exact FQN. A single-type import of a type no indexed repository declares leaves the call or reference unresolved instead of binding to a repository homonym. Files without imports (other languages) are unaffected.
- **Test**: Java E2E tests 51–55 (fixture `testing_files/java/import_homonyms/`): explicit, same-package and on-demand imports pick `b.Config`, an inherited method comes from the imported type's own supertype, an external import binds nothing, and `extends` follows the import. Kotlin E2E tests 27–28 now include a consumer in a third package that imports each `Config`, one through an `as` alias. Parser unit test for Java/Kotlin import scopes; resolver unit tests for each precedence rule, inherited methods, external imports and type references.
- **Upgrade**: Re-index Java and Kotlin repositories with `knot-indexer --clean`.

---

## v1.11.15

- **Fixed(groovy)**: Calls inside one-line methods are attached to them (#40). Lexical call references carry a line but no column, and a call was assigned to a method only when its line came strictly after the declaration line, so `String wide(Formatter f) { f.format('x', 80) }` had no outgoing `CALLS` edge and its callees looked unused. Turning the comparison inclusive would have reported the declaration as calls too: the method's own name and typed parameters such as `Formatter f`, which read like a command call. Declaration lines are now skipped and only the method body that opens on them (between its `{` and the matching `}`) is rescanned, so one-line methods, calls inside a one-line closure and calls after the `{` of a multi-line method's first line all reach their method. A call on the declaration line of a method nested in another one no longer falls back to the outer method either. Synthesized property accessors, which start on the property line, never take a closure-valued property's calls.
- **Test**: Groovy E2E Group J (tests J1–J4): one-line methods with receiver, bare and closure calls list their callers, and a declaration is never a call to the method itself. Parser unit tests for one-line methods, the first line of a multi-line method and closure-valued properties.
- **Upgrade**: Re-index Groovy repositories with `knot-indexer --clean` to add the missing edges.

---

## v1.11.14

- **Fixed(typescript, javascript)**: Variables local to a function no longer become class members (#41). The `lexical_declaration` query matched declarations at any depth, so `const url = new URL(pageURL)` inside `CdpPage.deleteCookie` was indexed as the constant `CdpPage.url`. It captured `this.url()` calls meant for the inherited `Page.url()`, shared the FQN `Page.url` with the real method, appeared as a member in `explore_file` and search, and duplicated its initializer's `CALLS` edges. A JS/TS `const` / `let` / `var` declared inside a function, method or arrow body is no longer indexed; its initializer's calls stay on the enclosing entity. Module-level constants, class fields and local function definitions are unchanged.
- **Fixed(resolve)**: An explicit `this.m()` / `self.m()` walks the enclosing type's supertypes breadth-first, nearest first, as static receivers already did. Previously only Python's `self` looked at direct parents, so in TypeScript, Java or Kotlin `this.url()` on an inherited method stayed unresolved, or fell back to a same-named method elsewhere, whenever several classes declared `url`.
- **Test**: TypeScript E2E tests 17–19 (fixture `testing_files/typescript/this_inherited/`): `this.url()` in `CdpPage extends Page` binds to `Page.url` despite a local `const url` and an unrelated `Frame.url`, and `explore_file` lists no local constant. Extractor unit tests for TS and JS locals (methods, functions, arrows, callbacks); resolver unit test for `this` calls through two supertype levels.
- **Upgrade**: Re-index TypeScript/JavaScript repositories with `knot-indexer --clean` to drop the local-variable entities and their edges.

---

## v1.11.13

- **Fixed(kotlin)**: Kotlin FQNs carry the package (#39). Entities were indexed as `Config` / `Config.load` whatever their `package`, so same-named classes in different packages shared FQNs: `fqn_to_uuid` and the `OVERRIDES` type index kept only one of them, calls and override edges could bind to the wrong class, and `find_callers` could not address either one by package. Every Kotlin entity now gets the `package_header` prefix, as Java already did (`com.example.app.Config.load`, top-level `com.example.app.bootstrap`). Members also record their package-qualified enclosing type (`enclosing_class_fqn`), so implicit-`this` calls keep resolving exactly and the `CONTAINS` auto-link matches the type by FQN.
- **Test**: Kotlin E2E tests 27–30 (fixture `testing_files/kotlin/package_collision/`: `Source` and `Config : Source` in two packages): each package-qualified `Config.load` lists only its own caller and overrides only its own `Source.load`. Tests 20–26 now query package-qualified FQNs. Extractor unit tests for package-qualified FQNs and `enclosing_class_fqn`.
- **Upgrade**: All Kotlin FQNs (and so their entity UUIDs) change. Re-index Kotlin repositories with `knot-indexer --clean`; an incremental run would mix old and new FQNs. Queries by `Class.method` keep working through the FQN-suffix tier of `find_callers`.

---

## v1.11.12

- **Fixed(resolve)**: Calls on types outside the indexed repositories no longer bind to unrelated same-named repository methods (#32). When no type-based lookup matched, the homonym fallback bound a call to any method whose name was declared exactly once, so `String.valueOf(id)` and `modelMapper.map(..)` (a field typed `org.modelmapper.ModelMapper`) became `CALLS` edges to an unrelated `SomeFilter.valueOf` / `SomeEventMapper.map`, showing up in `explore_file`, `find_callers` and the search caller summary. A receiver whose last segment is a capitalized identifier, and no segment of whose path names an indexed entity (`String`, `ModelMapper`, `java.util.Objects`, `std::string::String`), now skips the receiver-chain and declared-once steps. A same-file homonym still wins (`Self::build()`), and an indexed segment keeps the receiver in the repository (`StringUtils.INSTANCE`, a Kotlin `object` called from Java). Lowercase receivers with no known type keep the previous behaviour, tracked in #42.
- **Test**: Java E2E tests 47–50 (fixture `testing_files/java/external_calls/`): no caller on the repository homonyms of a third-party and a JDK call, a call on a repository type still resolves, and `explore_file` lists no homonym under Imports / Referenced Types. Resolver unit tests for external receivers (static, declared-type, qualified, Rust path) and for receivers that keep the fallback (an indexed C# property, `Self`, `StringUtils.INSTANCE`).
- **Upgrade**: Existing indexes keep the wrong edges until the repositories are re-indexed with `--clean`.

---

## v1.11.11

- **Fixed(resolve)**: Cross-repo calls no longer bind to a dependency's homonym type when the receiver type is local (#34). Resolution loads the local repository and its `DEPENDS_ON` repositories into one flat context, so `SearchHybridContextTool::handle(..)` in knot-lite (whose `handle` is generated by a macro and not indexed) bound to knot's `SearchHybridContextTool::handle`. The loader now records which entities belong to dependency repositories and which type names the local repository declares (`EntityMappings`). Whenever a lookup goes through a receiver type that a local type declares (static receivers, declared-type and capitalized receivers, `this`/`self`, supertypes, inherited overloads), dependency members are discarded and a missing local member stays unresolved. In the homonym fallback a discarded candidate also stops the name from counting as declared once. A receiver type only the dependency declares keeps resolving across repositories.
- **Fixed(cross-repo)**: The primary project identity is picked deterministically. With several manifests at the same depth (`App.csproj`, `Cargo.toml`, `pom.xml`, … at the root), the first identity the parallel parser emitted won, so the repository's `build_system` and artifact identity flipped between indexing runs and build_systems E2E Test 19 failed intermittently in CI. Candidates are now ranked by the NuGet `PackageId` marker, then depth, then relative manifest path, then FQN.
- **Test**: Cross-repo E2E tests 4a (Java: local `AuditLog` shadows the library's) and 7h–7i (Rust: a local `Tool` with a macro-generated `handle` shadows the dependency's; a dependency-only type still resolves). Resolver unit tests for local types from the batch and from the graph, untyped receivers and the homonym fallback; permutation unit tests for the identity pick.
- **Upgrade**: Existing indexes keep the wrong cross-repo edges until the consumer repositories are re-indexed with `--clean`.

---

## v1.11.10

- **Fixed(kotlin, typescript, groovy)**: Calls carry their argument count (#38), so the overload disambiguation from #35 now applies to these languages. A call binds to the receiver's overload with the matching arity instead of whichever overload the FQN map held. Kotlin counts a trailing lambda as one argument; TypeScript binds to the matching overload signature; Groovy counts parenthesized calls, including a trailing closure. The count is left unknown, never guessed, for spreads (`*xs`, `...xs`), Groovy named arguments and argument lists that continue on the next line.
- **Fixed(resolve)**: Arity never constrains JavaScript (`.js`, `.mjs`, `.cjs`, `.jsx`), where callers may pass fewer or more arguments than declared: neither a JavaScript caller's argument count nor a JavaScript target's parameters rule a candidate out. A trailing Groovy array parameter (`String[] parts`) accepts varargs. A leading `this` parameter is not a call-site argument: TypeScript `this: Window` is not counted, and a C# extension method accepts both `x.M(a)` and `Ext.M(x, a)`.
- **Fixed(cpp)**: Comments inside an argument list are no longer counted as arguments.
- **Fixed(resolve)**: An inherited overload with the call's arity is only preferred over the receiver's own same-named method in Java, Kotlin, Groovy and C#, where overloads span the class hierarchy. In TypeScript a subclass method replaces the inherited one whatever its arity, so the receiver's own method is kept.
- **Measured** (`master` vs fix, same source): puppeteer (TypeScript, 19.6k entities) drops 164 false edges, such as `array.pop()` → `ScriptInjector.pop(statement)` ×13, `map.set(k, v)` → `set(emitter)` ×56 and assert `ok(x)` → `HTTPResponse.ok()` ×19. Another 14 calls move to the matching overload signature or the right class (`this.#cache.readMetadata(browser)` → `Cache.readMetadata` instead of a self-call). job-watch-ui (TSX) drops 27 false edges, such as testing-library `render(<App />)` → `ErrorBoundary.render()`.
- **Test**: Kotlin E2E tests 20–26 (`tests/testing_files/kotlin/overload_calls/`), TypeScript E2E tests 14–16 (`overload_calls.ts`, `legacy_arity.js`) and Groovy E2E group I; parser unit tests for each language's count; resolver unit tests for the JavaScript, Groovy and `this` rules.
- **Upgrade**: Existing indexes keep the old edges until re-indexed with `--clean`.

---

## v1.11.9

- **Fixed(resolve)**: Overload disambiguation never crosses classes (#35). Overloads share one FQN, so FQN lookups returned an arbitrary overload, and `disambiguate_overload` then compared the simple receiver name (`Foo.bar`) with full FQNs (`com.x.Foo.bar`). That comparison never matched, so it fell back to "any method with this name and arity" anywhere in the index. With `bar(int)` declared after `bar(int, int)`, a call `foo.bar(1, 2)` bound to `com.other.Other.bar` about half the time, depending on UUID order. The resolver now keeps every overload per FQN (`fqn_overloads`). Among them it picks the exact-arity overload, then a variable-arity one (varargs, default parameters), then the nearest supertype overload with the call's arity. If none fits, it keeps the receiver's own method. Untyped receivers matched by FQN segment go through the same step.
- **Fixed(resolve)**: Arity filters the name-only homonym fallback but no longer resolves a call by itself. "The only `isNotNull` with one parameter in the repository" used to become the target of every `x.isNotNull(y)` call, from any class.
- **Fixed(java)**: Method invocations carry their argument count (`arg_count`), so overload disambiguation and the arity filter now apply to Java. The declared arity is read with the #30 parameter parser: commas inside generics and annotations are not counted, and varargs/defaults count as variable arity.
- **Measured** on spring-ai (27.7k entities, `master` vs fix, same source): 1,006 calls move to the correct overload of the same class, 6 move to an inherited overload, and about 4,200 name-only false edges disappear (for example, AssertJ `isNotNull()` bound to `FilterExpressionBuilder.isNotNull(String)` ×1,431).
- **Test**: Java E2E tests 42–46 (`tests/testing_files/java/overload_calls/`) and C# E2E D27d–g (`Overloads/Calls.cs`, `OtherCalls.cs`). Resolver unit tests cover both declaration orders (repeated so UUID order cannot hide the bug), supertypes, varargs, untyped receivers and arity as a filter. Parser/params unit tests cover `arg_count` and `declared_arity`.
- **Upgrade**: Existing indexes keep the wrong edges until re-indexed with `--clean`.

---

## v1.11.8

- **Fixed(rust)**: `self.method()` calls produce `CALLS` edges (#36). The Rust parser only accepted a plain identifier as a method-call receiver, so every call through `self`, a field path (`self.repo.save()`) or a call chain (`a.b().c()`, `x.iter().map(..).sum()`, `self.fetch().await?.decode()`) was dropped, and methods reached only that way were reported by `find_callers` as unused. Receivers are now rendered as a compact path (`self`, `self.repo`, `a.b()`) with arguments, `.await`, `?`, parentheses and borrows stripped. Turbofish method calls (`x.collect::<Vec<_>>()`) are captured too. On this repository, `rust_method` entities with no caller drop from 137 to 44.
- **Fixed(resolve)**: Calls on Rust compound receivers resolve from evidence only. `self.m()` binds to the enclosing type through its crate-anchored `enclosing_class_fqn` (the short-name probe never matched `<crate>::<module>::<Type>::<method>`), then its parents, and is terminal: a derived `self.clone()` never binds to an unrelated `clone`. Other compound receivers bind to `<Type>::<method>`, where `Type` is the last path segment in CamelCase (`self.repo` → `Repo`, `self.price_rules()` → `PriceRules`). They never use the name-only homonym fallback, which would bind std calls such as `.iter().collect()` or `.as_str()` to the only user method sharing the name. Plain identifier receivers keep the previous ladder. In every language, an explicit `self.m()` / `this.m()` that misses the exact FQN probe now looks the method up on the enclosing type (class/member index) before any homonym fallback.
- **Test**: Rust E2E tests 36–43 (`tests/testing_files/rust/self_calls/`): `self`, `self.field` and call-chain receivers, same-file and cross-module homonym helpers, and std `collect` / `as_str` traps; parser unit tests for every receiver shape; resolver unit tests with crate-anchored FQNs.
- **Upgrade**: Existing indexes keep the missing edges until Rust files are re-indexed (`knot-indexer --clean`).

---

## v1.11.7

- **Fixed(db)**: `qdrant-client` no longer prints to stdout. It `println!`ed a warning when the server minor version is more than one ahead (Qdrant 1.20 against client 1.17) or when the server was unreachable, corrupting `knot -o json` output and the `knot-mcp` stdio JSON-RPC stream. Every client is now built by a shared builder that skips the compatibility check.
- **Fixed(search)**: The `search_hybrid_context` relationship summary agrees with `find_callers` (#31). Results were enriched by looking up their bare `name`, so every same-named entity in scope contributed: a private `computeValue` in two classes showed the callers of both, and an interface method with no direct caller showed the callers of every homonym `save`/`persist`. Each result is now enriched from the edges of its own UUID (`QueryExt::find_references_for_targets`, split out of `find_references`), so the counts match `find_callers` on that entity's FQN. Callers reached only through dynamic dispatch get their own line, **Called via dispatch: N** (`dispatched_caller_count` / `dispatched_caller_samples` in JSON), instead of being dropped. The **Calls** list names each callee with its owning type or module (`StandardAdjuster.computeValue`, `GraphDb::connect`) and is deduplicated. No re-index needed.
- **Test**: Java E2E tests 38–41 (`tests/testing_files/java/caller_summary/`) and Rust E2E tests 34–35 (`tests/testing_files/rust/caller_summary/`) compare the search summary with `find_callers` over homonym private helpers and an interface method reached only through dispatch; unit tests for the per-UUID enrichment, the dispatched summary and the qualified callee labels.

## v1.11.6

- **Fixed(resolve)**: `OVERRIDES` edges respect overloads (#30). The override linker matched supertype methods by name only, so `DefaultSettingsService.update(List, boolean)` was reported as overriding both `SettingsService.update(List, boolean)` and the `default update(List)` overload, and the wrong edge leaked into **Overridden by** and **Dispatched calls**. Same-named declarations are now filtered by arity and parameter types parsed from the signature (`overrides/params.rs`, Java/Kotlin/Groovy/C#): annotations, modifiers, generics, function types and default values are understood, type variables match concrete types, and among several compatible overloads the most specific one wins. A supertype that only declares other arities is walked past. Groovy default parameters answer for every arity they generate. Methods without a readable signature keep the name-only fallback. Existing indexes keep the stale edges until re-indexed with `--clean`.
- **Test**: Unit tests in `overrides.rs` (scenarios H2–H7, including the real Java parser) and `overrides/params.rs`; Java E2E tests 32–37 with the `tests/testing_files/java/overload_overrides/` fixture; Kotlin E2E tests 18–19 (`overloads.kt`); C# E2E tests D27b–c (`Overloads/Notifiers.cs`); Groovy E2E group H.

---

## v1.11.5

- **Fixed(parser)**: Annotated Java/Kotlin types no longer get a doubled FQN (#29). `@Service public class DefaultLookupService` was indexed as `…DefaultLookupService.DefaultLookupService` because the class context opened at the annotation line; contexts now open at the line of the declared name. This also restores the `OVERRIDES` edges of every annotated type (`@Service`, `@Repository`, `@RestController`, …), which the override linker silently dropped.
- **Fixed(resolve)**: Untyped receivers no longer bind an interface call to an implementation whose name contains the interface name (#29). The receiver substring match in `resolve_receiver_call` now requires whole FQN segments (`contains_on_segment_boundary`), so `lookupService.listOptions()` never matches `DefaultLookupService.listOptions`, and `listOptions` never matches `listOptionsAsync`.
- **Feature(query)**: `find_callers` returns a new **Dispatched calls** bucket (`dispatched_calls`): callers whose `CALLS` edge is bound to an override of the target or to a supertype method it overrides. Each row names the method it is statically bound to; sibling implementations are excluded.
- **Test**: Unit tests in `context.rs`/`extractor/tests.rs` (annotated types), `calls.rs` (segment-boundary matching), `query.rs` and the formatters (dispatched calls); Java E2E tests 19–31 with the `tests/testing_files/java/interface_dispatch/` fixture; Kotlin E2E test 17.

---

## v1.11.4

- **Fixed(java)**: Call resolution for interface-typed fields (#28). Calls on a field whose declared type is an interface (such as Spring constructor-injected services) now resolve to the interface method even when the field name differs from the type (e.g. `private final CatalogProvider source; source.fetchItems()`).
- **Feature(java)**: Declared-type receiver resolution in `java/scope.rs`. Walks enclosing scopes innermost-first to map receivers to their declared types: local variables, `for` and enhanced-for variables, method/lambda/catch parameters, `try`-with-resources, `instanceof` and `switch` pattern variables, record components, and fields (including `this.field` restricted to the innermost class). Shadowing is respected: declarations with unusable types (`var`, untyped lambda parameters, multi-catch, varargs, arrays) shadow outer fields without lending their type.
- **Feature(java)**: Method reference support (`expr::method`, `Type::method`, `this::method`). Emits a `Call` intent with declared-type receiver resolution; constructor references (`Type::new`) are ignored.
- **Perf(resolve)**: O(1) class/member index for receiver call resolution. Replaced multi-pass scans over every FQN with a `"Class.member"` index in `ResolutionContext`. Extends ancestors are traversed breadth-first for inherited interface/class methods.
- **Build**: Bumped Rust builder image to `1.99-slim-trixie` in `Dockerfile`.
- **Test**: Added unit tests in `java/mod.rs` (shadowing, record components, lambdas, method references) and `calls.rs` (exact class suffix preference over homonyms, extends hierarchy); added E2E tests 12–18 in `tests/run_java_e2e.sh` with dedicated multi-file fixture in `tests/testing_files/java/interface_fields/`.

---

## v1.11.3

- **Fixed(resolve)**: Reference resolution determinism across `HashMap` iteration orders. Replaced "first match wins" scans with deterministic candidate ranking (`pick_deterministic_candidate`) ordering candidates by same-file locality, lexicographical FQN, and UUID tie-breaking for:
  - FQN substring matching in receiver calls (`resolve_receiver_call`)
  - Class name suffix matching in class hierarchies (`lookup_method_in_class_hierarchy` & `lookup_init_in_class_hierarchy`)
  - Basename matching in VCL include references (`resolve_vcl_include`)
- **Fixed(resolve)**: Order-independent alias cycle collapsing in `collapse_alias_cycles`. Path-compresses the entire walk (including tails leading into cycles) in `chain_terminal` to ensure canonical representative mapping regardless of key iteration order.
- **Docs**: Documented reference resolution determinism contract in `README.md`.
- **Test(unit)**: Added 5 regression tests in `src/pipeline/ingest/resolve/mod.rs` and `aliases.rs` covering FQN substring collisions, same-file preference, class suffix collisions, VCL basename collisions, and alias tail-into-cycle independence.

---

## v1.11.2

- **Fixed**: Deterministic UUID v5 generation for HTML/JSX markup entities (`HtmlId`, `HtmlClass`, `HtmlElement`).
  Previously created with random `Uuid::new_v4()`, markup entities now derive stable v5 UUIDs from entity parameters, eliminating Qdrant and Neo4j churn on incremental re-indexing.
- **Fixed**: UUID v5 collision disambiguation pass (`disambiguate_entity_uuids`) for distinct entities sharing identical identity keys (`{repo_name}:{file_path}:{fqn}:{start_line}`).
  Entities colliding on base identity (such as TypeScript arrow-function constants exported as both a `constant` and `function`, same-line re-exports, or duplicate HTML classes) are deterministically ordered and assigned disambiguated v5 UUIDs (`{base identity}:{kind label}:{name}#{n}`).
- **Compatibility & Self-Healing**: Non-colliding entities retain their existing UUIDs bit-for-bit, preserving index state version compatibility without forcing a full re-index (`--clean` remains optional; existing indexes self-heal file by file upon re-indexing).

---

## v1.11.1

- **Fixed**: `list_files` no longer fabricates a total in its truncation notice.
  The reply carries `total_matches` — exact when the scan consumed every
  candidate, flagged by `total_is_lower_bound` when it stopped at the cap — and
  the notice renders `Showing first 2000 of 3471 files` or
  `Showing first 2000 of more than 2000 files` instead of the invented `N + 1`.
- **Fixed**: plain-prefix `list_files` queries no longer drop valid files. The
  graph's `STARTS WITH` is a superset of the path-boundary rule (`src/api` also
  returns `src/api-notes.md`), and the single unfiltered read let more than 2000
  non-matching siblings consume the whole window. Prefix queries now page the
  graph and apply the boundary filter per page, and truncation is decided on the
  filtered count only.
- **Hardened**: the `list_files` pager has an absolute `MAX_SCAN_PAGES` iteration
  cap, so a backend that ignores `SKIP` terminates with a truncated result
  instead of looping forever.
- **Fixed**: `explore_file` now segregates attribute-usage markup tokens (`html_class`, `html_id`)
  into a compact summary section by default, preventing Tailwind classes and ID tokens from inflating
  code lists. Genuine module-level declarations (`constant`), CSS declarations (`css_class`, `css_id`),
  custom HTML elements (`html_element`), and all 110 wire entity kinds now map to dedicated buckets
  instead of falling into `Other Entities`. Added `--include-markup` (CLI) and `include_markup` (MCP)
  to expand the full markup reference list on demand.
- **Fixed**: `find_callers` target resolution now resolves short queries (< 4 characters)
  via an anchored `NamePrefix` tier (`toLower(target.name) STARTS WITH $name_lower`)
  instead of returning 0 targets when no exact match exists. Long queries (≥ 4 characters)
  remain unchanged and fall back to `Fuzzy` substring matching.

---

## v1.11.0
- **No Re-index Required (State Compatibility Window)**: upgrading from a
  published `v1.10.0` index needs **no re-index and no configuration change**
  on the default path. `IndexState` no longer encodes model identity: the
  load gate becomes a compatibility window (`state.version < 6` rejected,
  `> 7` rejected as a downgrade), so a v6 index loads as-is. v7 adds only
  the absent-tolerant `is_test_context` vector-payload field and an
  optional `embed_model` marker to the state file. (The previously
  "published" v6→v7-bumpy default-model flip was planned here instead — no
  released knot ever shipped `BGEBaseENV15` as the default.)
- **Two-Model Embedding Selection**: `KNOT_EMBED_MODEL` accepts exactly two
  models now — **`AllMiniLML6V2` (384-dim, the default, kept)** and the
  opt-in **`BGEBaseENV15`** (768-dim). The other four (`BGESmallENV15`,
  `MultilingualE5Small`, `JinaEmbeddingsV2BaseCode`, `NomicEmbedTextV15`)
  are **removed** — selecting one aborts startup listing the two accepted
  names. The model table (`src/pipeline/embed/model.rs`) is the single
  source of truth: name, fastembed variant, dimension, asymmetric prefixes
  and the default-collection suffix. The dimension is now **derived** from
  the model — `KNOT_EMBED_DIM` / `--embed-dim` are hidden and deprecated
  (an agreeing value warns; a contradicting one is a hard error).
- **Derived default collection**: the default model keeps the historical
  `knot_entities` collection; the opt-in model derives
  `knot_entities_bge768` so the two live indexes can coexist without a
  collection-dimension collision. An explicitly set
  `KNOT_QDRANT_COLLECTION` (CLI/env/`.env`) always wins.
- **Embedding-model markers + startup guards**: every index run persists
  the producing model on the repository's `:Repository` node. `knot` and
  `knot-mcp` run a startup guard: dimension mismatch with the collection →
  abort; every marked repository on another model → abort; some on another
  model → warning naming the invisible repositories; legacy index without
  markers → infer the model from the collection dimension
  (`384 ⇒ AllMiniLML6V2`, `768 ⇒ BGEBaseENV15`) and proceed (never
  fail-closed), self-healing the marker on the next index run. The indexer
  additionally refuses an incremental run mixing models into one
  repository unless `--clean` is given, and `search_hybrid_context`
  returns an explicit note instead of a silent empty result when a scoped
  repository was indexed with another model.
- **`is_test_context` closes the BGE ranking residual (§F6)**: the parsed
  `#[cfg(test)]` context is now carried in the Qdrant payload and the
  ranker routes every test decision (path penalty, neutral-kind gate,
  root-coverage provenance, seed selection, supersession) through
  `is_test_entity(path OR flag)` — so a `#[cfg(test)]` helper living in
  `src/` can no longer claim production provenance. Absent payload field ⇒
  `false` ⇒ today's behaviour (byte-identical scores for a v6 index).
  Progressive; no forced re-index.
- **Scale-invariant re-ranking (`search_hybrid_context`)**: raw cosine is now min–max normalized **within the candidate pool** before any boost is added (`rank::normalize_pool_cosines`), and every kind/lexical/coverage constant is applied in that normalized `[0, 1]` unit (`SEMANTIC_WEIGHT = 0.40`, the measured mean MiniLM pool span the constants were calibrated against). This removes the old dependency on one model's cosine band — the blocker that previously made a model swap regress the baselines. Degenerate pools (single candidate, zero variance, missing cosine) fall back deterministically with no NaN.
- **Root-coverage provenance re-graded**: a nested step whose pool caller covers a strictly better root set is now credited at transitive grade rather than receiving a flat ×0.5 of the full entry-point boost. The old halving was calibrated to raw cosine and no longer sufficed once the semantic term was normalized. Model-agnostic, no per-model constant.
- **Rank trace exposes `cosine_norm`**: `RUST_LOG=search_hybrid_context::rank=debug` now logs both the raw `cosine` (the harnesses read it) and the normalized `cosine_norm` the score is built from, so a lost row can be attributed to semantic recall or to scoring.
- **Per-model harness support**: `knot embed-model` prints the active model
  (`name dim default_collection`) as resolved from `KNOT_EMBED_MODEL`;
  `tests/run_rank_recall_live.sh` and `tests/measure_entrypoint_cosine.sh`
  print it in their header and the former now accepts `--out FILE`.
- **Adoption trade-off (measured, documented)**: the full BGE-base live run is recorded in `docs/measurements/entrypoint_cosine_v1_11_bgebase.md`. Every residual target row improved its cosine rank (7→5, 8→1, 250→66, 14→4) and 3 of the 4 `must` baselines rank #1. One baseline remains a **ranking** residual — `authenticate user with email and password` (job-watch) finishes at #6 because BGE-base promotes inline `#[cfg(test)]` helpers in `src/` (closed by the `is_test_context` change above).

---

## v1.10.0

- **Mandatory Re-index (State v6)**: `IndexState` bumped from v5 to **v6**. Embed text schema now leads with a natural-language role sentence (`<identifier_phrase>: <first_sentence(docstring)>` or `<identifier_phrase> — calls <top_callee_names>`). Older indexes are incompatible and force `knot-indexer --clean`.
- **Embedding Model Selection (`KNOT_EMBED_MODEL`)**: Configurable embedding model support via `KNOT_EMBED_MODEL` (supports `AllMiniLML6V2` [default], `BGESmallENV15`, `BGEBaseENV15`, `MultilingualE5Small`, `JinaEmbeddingsV2BaseCode`, `NomicEmbedTextV15`).
- **Asymmetric Prefix Management**: Automatic query/passage instruction prefixing for asymmetric models (e.g. `BGE`, `E5`, `Nomic`). Fixed `embed_query` in fastembed 6 to correctly prepend model query prefixes.
- **Model Dimension Guard**: `validate_embed_pair` ensures `KNOT_EMBED_DIM` matches the selected model's native dimension at startup, preventing mid-query Qdrant dimension mismatches.
- **Consumer Library Warning**: Consumers built against previous versions of `knot` produce old-model query vectors against v6 passages. Dimensions match, so there is **no error — only silent recall loss**. Re-index and rebuild together.
- **Entry-Point Cosine Harness**: Added `tests/measure_entrypoint_cosine.sh` for exact measurement of raw cosine similarity vs. window cutoff across benchmark queries. Detailed evaluation docs committed in `docs/measurements/` and TDD plan in `docs/specs/entrypoint_recall_tdd_plan.md`.

---

## v1.9.8

- **Fixed**: residual entry-point recall failures after the v1.9.7 fix — the
  cases where the ranker was promised the right inputs but the search
  **pipeline** did not produce them. The v1.9.7 unit regressions fed the
  ranker corrected annotations by construction; five of the seven reported
  rows were therefore still failing live (measured with
  `RUST_LOG=search_hybrid_context::rank=debug` before the fix: knot
  `run_search_hybrid_context` and C# `GetCallersAsync` absent from the
  whole pool, TS `screenshot` swept out by neutral-kind helpers, Java
  `getConnection` at pool #9 behind config accessors, JS `login` halved by
  its own UI wrapper). Query-time only; no re-indexing.
- **Definition channel**: the cosine window is not proportional to its
  candidate *mix*. On documentation-heavy repositories (indexing-prose
  repos ran as high as 85% Markdown rows) the scanned window filled with
  Markdown before a single definition entered, leaving the root-set seed
  (`TOP_ROOTS = 8`) nothing but two trivial roots and the entry-point
  signal dead — the v1.9.7 fix silently weakened exactly where it was
  needed. `CandidatePool::collect` now runs a second bounded Qdrant pass
  excluding all non-code kinds (`PROSE` + `CONFIG_BUILD` + `K8S_HELM`
  deny-list, exported as `kinds::non_code_kinds()`); skipped when the
  caller's `kinds` filter is already code-only (identical query) or
  docs-only (a documentation-scoped search must never be shadowed by a
  code channel).
- **Root seed = union of channels**: the bridge seed was the raw cosine
  order, so config accessors and prose outranked the behavioral helpers a
  paraphrase actually names. Seeds are now selected by cosine order from
  the *merged* pool (cosine ∪ definition channels) with a probe back-fill
  capped at [`PROBE_ROOTS_MAX = 3`], so a lexically plausible but
  unverified near-lock helper cannot crowd out the verified roots.
- **Caller bridge, depth 2**: a new bounded Cypher
  (`caller_links_depth2_query`) recalls callers-of-callers
  (`(caller)-[:CALLS]->(helper)-[:CALLS]->(root)`) when the direct
  round left pool capacity unused — entry points reaching a top root
  through exactly one helper now surface at all. The Cypher stays anchored
  on the seed UUID set at both ends (no fan-out-driven expansion) and the
  Neo4j row budget is `TOP_ROOTS * 16`.
- **Neutral-kind behavioral boost**: a definition the taxonomy scores
  neutral (`constant`, …) whose graph node orchestrates ≥ 2 outgoing CALLS
  edges earns +0.10 — language-agnostic (kind neutrality + call degree;
  nothing per-language or per-kind). Reason it must exist (measured,
  chrome-devtools-mcp): a TypeScript MCP tool is
  `export const screenshot = defineTool({...})` — neutral kind, zero
  boost — yet it held the *highest code cosine* of its window and was
  swept below a method helper purely on the callables' kind advantage.
  Prose/config/test kinds and sub-degree nodes never take the boost.
- **Provenance strictly better, not equal-or-bigger**: the coverage boost
  can only be attenuated by a production caller that covers *strictly
  more* roots AND carries the entry-point signature itself (≥ 2 distinct
  roots). Previously an equal-coverage caller halved the boost (job-watch-ui:
  the `LoginPage` view displacing the `login` function it calls), and any
  single-rung caller claimed provenance.
- **Name-prefix contract scoped to definitions**: prose, config/build and
  k8s/helm *prefix hits* no longer take leading slots the ranker never
  gave them (measured: a Markdown section titled exactly `take screenshot`
  ranked #1 before the re-rank ran). They enter the candidate pool with
  their true cosine and compete under the standard kind-aware re-rank;
  documentation-only topics (no competing definition) still surface their
  best section — provenance changed, not reachability (new Markdown E2E
  case). Test-path prefix hits keep their slot: the demotion is a
  metadata decision, and re-applying the test-path penalty there would
  punish legitimate fixtures living under `tests/…`-named trees (the web
  E2E fixture `test_angular.html` is the measured case); the structural
  test-path gates inside the re-rank are unchanged.
- **Name/token probe widened to 48 results**: at 24 the probe's lexical
  set truncated before deep-cosine interface *implementations*
  (csharp-code-map `GetCallersAsync` in `QueryEngine`), so only the
  interface declaration (zero CALLS edges) ever entered the pool.
- **Coverage rows now carry `out_degree`** (a third quantity in the same
  bounded round trip): the total outgoing CALLS degree of the entity, the
  input of the neutral-kind boost.
- **Diagnostic provenance**: every pool row is tagged with its recall
  channel (`cosine`/`definition`/`probe`/`bridge`) and the rank trace
  exposes `channel` + `out_degree`; the internal marker is stripped before
  results leave the search.
- **`tests/run_rank_recall_live.sh`** (opt-in, NOT part of
  `run_all_e2e_fast.sh`): measures the reported rows' positions against a
  *live* indexed knot instance (skipped cleanly when credentials/repositories
  are absent). This is the harness that exposed that the previous E2E
 /unit fixtures could pass while the live index failed: unit regressions
  validate the ranker given correct inputs; the live harness validates the
  pipeline produces them.
- **Documented limits measured, not fixed**: two reported rows remain
  unreached and are recorded here with their numeric evidence — Rust knot
  `run_search_hybrid_context` and C# `QueryEngine.GetCallersAsync` under
  `find who invokes…` are both outside the cosine window and have no
  call-path to the seeded roots; the entities' indexed docstrings are
  decorative (`─── Name ───`) or absent. Closing them requires an
  *indexing-time* change (inheriting a container/module docstring when the
  entity's own is empty or decorative), deliberately out of scope for a
  query-time fix.

## v1.9.7

- **Fixed**: entry-point recall for loose paraphrases in `search_hybrid_context`.
  For a natural-language query that shares no tokens with a definition's
  name, the definition previously ranked 3rd–4th — or dropped out of the
  top-6 entirely — behind its own helpers, constants, long docstrings or
  prose; an entity merely *named* after a generic verb in the query
  (`ToolRegistry.Find` for "find who invokes…", `SuspendResumeLock.acquire`
  for "acquire a client…", `ConcurrentBag.borrow` for "borrow a
  connection…") could take #1. Query-time only; no re-indexing.
- **Root cause 1 (silent coverage void)**: `CandidatePool::collect` hashed
  every cosine hit into `seen_uuids` *before* the caller-recall bridge ran,
  and `CallerBridge::run` skipped any caller already in that set — so
  `caller_roots` was only ever annotated on entities the vector search had
  NOT returned. The shared entry point of the top-ranked helpers (which the
  cosine pool does return) received exactly `0.0` root evidence. The bridge
  is now pure recall, and a new bounded Neo4j query
  (`QueryExt::fetch_root_coverage`, depth fixed at 2 hops, both patterns
  anchored on UUID sets) annotates the whole pool: FQN (absent from the
  Qdrant payload and needed by the generic-verb guard), direct root
  coverage and helper-hop coverage.
- **Root cause 2**: seed too narrow for the wide ladder. `TOP_ROOTS` was 3;
  the entry point's strongest helpers often ranked 4th–8th in pure cosine
  — widening to 8 (capped by the pool window) gives the coverage signal its
  full root set, with the caller-link Cypher budget scaled accordingly.
  Scoring rewards root-set *coverage* over raw counts: weights per root
  (saturating at 3), an entry-point signature bonus at ≥ 2 distinct roots,
  a transitive term for orchestration-through-one-helper, and a
  covered-fraction tie-break ("2 of 3 beats 1 of 5"), halved when a pool
  caller covers a superset of the same root set (internal steps of an outer
  orchestrator must not ride the signature).
- **Root cause 3**: `EXACT_NAME_BOOST` (0.30) paid the full boost to any
  entity whose whole name equals a *generic* query verb/noun. The boost is
  now attenuated (0.08) unless the entity's FQN corroborates a second query
  token — which is exactly why `LookupMaps::build` and
  `ChatClient.create` keep full strength. No re-indexing: the FQN is
  fetched at query time by the same coverage annotation.
- Performance: one search now costs up to 2 extra bounded Neo4j round
  trips; the E2E benchmark medians stay under 200 ms total per search.
- TypeScript E2E fixture expectations updated to the corrected contract
  (`submitChangePassword` — the orchestrator calling the three top-ranked
  helpers — ranks #1; the doc-less hook `useChangePassword` stays within
  position 2). Historically the hook ranked #1 only while the caller-root
  bridge silently skipped every entity the cosine pool already returned.

## v1.9.6

- **Fixed**: `find_callers` fuzzy target resolution no longer surfaces
  documentation/config/build/infra metadata as resolved targets. Target
  resolution is code-only by default (`markdown_section`, `config_property`,
  `build_dependency`, `cargo_package`, `cargo_feature`, `project_identity`,
  `k8s_*`, `helm_*` … can never be presented as "Resolved to N targets").
  `knot callers cargo` no longer fills the list with Cargo.toml metadata.
  Every non-code match is *disclosed* (`Non-code matches hidden — N entities …`)
  instead of silently dropped; `kinds=all` restores the unfiltered view and an
  explicit allow-list scopes it. New optional `kinds` parameter on both the
  CLI (`knot callers … --kinds`) and the MCP tool.
- **Fixed**: fuzzy matching is case-insensitive — `find_callers hikari` now
  matches `Hikari`-named artifacts (exact tiers stay exact).
- **Fixed**: 11 relationship types the pipeline produces were never queried by
  `find_references` and thus never shown by `find_callers`: `MACRO_CALLS`,
  `REFERENCES_DOM`, `USES_CSS_CLASS`, `IMPORTS_SCRIPT`, `IMPORTS_STYLESHEET`,
  `USES_BACKEND`, `USES_PROBE`, `USES_ACL`, `INCLUDES`, `IMPORTS_VMOD`,
  `DECLARED_UNUSED` — a macro crate reporting "This entity may be unused"
  while its call sites existed. Buckets are now filled from a single
  multi-labelled query (also fewer Neo4j round-trips); the outgoing-reference
  query of `explore_file` gained the same edge types. `CONTAINS` (containment)
  and `DEPENDS_ON` (repository-level, served by `knot deps`) stay excluded,
  and `GENERIC_BOUND` was never built by the pipeline — noted as dead enum
  variant.
- **Fixed (JS parser)**: the `dom.element_id` / `css.class_name` captures of
  `javascript.scm` fire on the string argument alone, so the per-match
  mechanism could never attach them to an entity and the graph received zero
  `REFERENCES_DOM` / `USES_CSS_CLASS` edges (#web). A new JavaScript post
  pass (`collect_dom_css_references`) detects `getElementById` /
  `querySelector*` / `classList.*` / `className =` call sites from the AST
  and attaches the intents to the enclosing entity (or the synthetic
  `<module>` for top-level statements).
- **Fixed**: `explore_file` no longer returns "No entities found in this file"
  for a path that is not in the index. Two honest outcomes: no indexed file
  matched (with suffix-fallback candidates listed as "Did you mean" when
  available), or explicitly "file indexed, zero entities". The JSON payload
  carries `file_matched: bool` for programmatic consumers.
- Shared entity-kind taxonomy module (`cli_tools::kinds`) shared by
  `search_hybrid_context` ranking and the `find_callers` kind scope.

---

## v1.9.5

- Search `max_results` (1–100) and Deps `max_depth` (1–10) bound enforcement across CLI & MCP.
- `list_files` read-only file enumeration MCP tool & `knot files` CLI subcommand.
- `path` filter support on `search_hybrid_context` and CLI `knot search`.
- `search_hybrid_context` recall improvements: embed text carries FQN, identifier tokens, and call names; token-level lexical probe & caller-recall bridge.
- Search ranking improvements: definition entities outrank prose, tests, and config; optional `kinds` filter added.
- `knot deps` empty-result diagnostics enhanced and reverse lookups made transitive while honoring `--depth`.
- `find_callers` target attribution bug fix for callerless homonyms; npm cross-repo linking made bidirectional with persistent repository identity.
- Truncation explicit & quantified notices in `find_callers` and `search_hybrid_context`.
- Fixed Qdrant delete filter substring bug preventing sibling repository deletion.
- Fixed deterministic target ordering in `find_callers` Markdown output.

---

## v1.9.4 — Deterministic `find_callers` Target Grouping

Fix release: ensures `find_callers` Markdown output rendered by the CLI and MCP tools is fully deterministic across process runs and cluster nodes.

- **Fixed**: `find_callers` Markdown output is now deterministic. The
  `### Target:` sections inside each relationship bucket were grouped in a
  `HashMap` and rendered in process-random order (SipHash keys are seeded per
  process), so the same query against the same graph could render targets in
  a different order across runs and across nodes. The grouping now uses a
  `BTreeMap` keyed by `target_file_path:start_line`, pinning a stable sorted
  order. Pinned by `test_format_references_result_target_order_is_deterministic`.

---

## v1.9.3 — Runtime-free MCP Tool Surface for Embedders

Additive release: the MCP tool table and tool dispatch become public,
runtime-free API on `KnotMcpHandler`, so embedders (knot-server's HTTP
`/mcp` endpoint) can serve the exact same tool surface as `knot-mcp`
over stdio without duplicating it. No behavioural change for MCP clients;
existing indexes remain valid.

- **Added**: `KnotMcpHandler::tools()` and `KnotMcpHandler::dispatch()`:
  runtime-free access to the MCP tool surface for library embedders.
  `tools()` is a free function of no state (usable before any database
  connection exists); `dispatch()` behaves identically to
  `handle_call_tool_request`, whose `Arc<dyn McpServer>` runtime argument
  was never read by any tool.
- **Added**: `DRY_RUN_MESSAGE` public constant — the error text returned by
  `dispatch` when the handler was built with `new_dry_run()`.
- **Changed**: the `ServerHandler` methods now delegate to the new API
  (`handle_list_tools_request` → `Self::tools()`,
  `handle_call_tool_request` → `self.dispatch()`); no behavioural change
  for MCP clients. Adding a tool to knot now makes it visible on every
  surface at once, by construction rather than by convention.
- **Tests**: new unit tests pin the tool surface, the delegation invariants
  (source-level drift guards), dry-run refusal for every tool, unknown-tool
  error mapping, and guard ordering (dry-run checked before the offline
  database guard).

---

## v1.9.2 — Dependency Upgrades + MCP SDK 1.1 LTS Migration

Maintenance release: bring the dependency tree onto current upstream
crates and migrate `knot-mcp` to `rust-mcp-sdk` 1.1 (LTS, MCP protocol
2025-11-25). No public-API or behaviour change; existing indexes remain
valid.

- **Chore(deps)**: bumped transitive dependencies to current versions:
  - `tree-sitter` 0.26 → 0.27, `tree-sitter-css` 0.23 → 0.25,
    `tree-sitter-python` 0.23 → 0.25, `tree-sitter-c` 0.23 → 0.24,
    `sha2` 0.10 → 0.11, `fastembed` 5 → 6, `toml` 0.8 → 1.1,
    `criterion` 0.4 → 0.8.
  - `notify-debouncer-mini` 0.4.1 → 0.7.0. Removed the pinned
    `notify = "6.1.1"` direct dep and rely on the SDK re-export
    `notify_debouncer_mini::notify` to avoid two concurrent copies of
    `notify` (v6 + v8) in the dependency graph.
- **Fix(parser)**: tree-sitter 0.27 turned `QueryMatch::captures` from a
  public field into an accessor method (`QueryMatch::captures()`).
  Updated both call sites in `src/pipeline/parser/extractor/mod.rs`
  and `src/pipeline/parser/languages/cpp.rs` (test helper). Removed
  unnecessary `i as u32` casts at the parser sites now that the
  indexing into `Node::child(...)` accepts `usize` directly; clippy
  flagged these as `unnecessary_cast`.
- **Fix(hash)**: `sha2` 0.11 / `digest` 0.11 swapped `generic-array`
  for `hybrid-array`, whose `Output` no longer implements
  `std::fmt::LowerHex`. Replaced `format!("{:x}", hash)` with an
  explicit `std::fmt::Write` loop in `src/pipeline/state.rs` so the
  persisted hash format (64-char lowercase hex) is byte-for-byte
  unchanged — existing `.knot/index_state.json` files remain valid.
- **Refactor(mcp)**: migrated `knot-mcp` to `rust-mcp-sdk = "1.1"`.
  Replaced the hand-rolled `HashMap` + `serde_json::json!` JSON schemas
  for the five tools (`search_hybrid_context`, `find_callers`,
  `explore_file`, `list_repositories`, `list_repo_dependencies`) with
  the SDK's `#[mcp_tool]` procedural macro and `derive(JsonSchema)`.
  The macro generates `Tool::tool()` and the schema from the struct's
  field-level `#[json_schema(...)]` attributes, keeping the advertised
  schema and the documented behaviour in lockstep. Added MCP tool
  annotations: `read_only_hint = true`, `idempotent_hint = true`,
  `destructive_hint = false`, `open_world_hint = false` for all five
  tools. The schema crate upgrade (0.13 → 1.0) also moved
  `ToolInputSchema::properties` from `HashMap` to `BTreeMap` for
  deterministic JSON output; the macro generates the right map type
  directly, so no manual conversion is required.
- **Refactor(benches)**: `criterion` 0.8 deprecated
  `criterion::black_box` in favour of `std::hint::black_box`. Updated
  the four benchmarks to use the stdlib re-export.
- **Chore(lint)**: retired 8 `#[expect(clippy::cognitive_complexity)]`
  attributes whose functions had already been simplified below the
  cognitive-complexity threshold (20) by previous refactors. The two
  remaining `#[expect(clippy::too_many_arguments)]` markers
  (`update_index_state`, `clean_stale_data`) are preserved — extraction
  is on the Phase-3 backlog.

---

## v1.9.1 — Refactor: Duplicate-Code Backlog & `cargo-dupes` Quality Gate

Internal code-health release: cleared 8 of the 16 genuine-duplication
items from the §11 backlog of `docs/specs/duplication_quality_gate.md`,
and shipped a fifth quality gate (`cargo-dupes` 0.2.1) that blocks new
duplicate code at PR time. No public-API or behaviour change; existing
indexes remain valid.

- **Refactor(parser)**: Extracted shared helpers that collapse 8 pairs of
  near-identical functions into single implementations. `parser/utils.rs`
  gained `convert_call_intents_to_reference_intents`,
  `collect_recursive_call_intents`, `find_node_value_recursive`;
  `extractor/captures.rs` gained `promote_captured_entity`; `gradle.rs`
  gained `extract_gradle_property(key)`; `utils/mod.rs` gained
  `setup_logging_subscriber` and `format_output_with_handlers`;
  `calls.rs` `lookup_fqn_by_fqn` now delegates to `lookup_fqn`. Affected
  call-sites: Java, Kotlin, C++, TypeScript, JavaScript, Gradle,
  CSS/SCSS/HTML captures, ingest FQN lookup, CLI output formatting.
- **Feat(quality)**: Added `cargo-dupes` duplication quality gate.
  `dupes.toml` defines a ratcheted baseline (`max_exact_duplicates = 8`,
  `max_near_duplicates = 9`, `min_lines = 10`, `exclude = tests/ +
  benches/ + tests.rs`) so the gate is green on the current tree and may
  only ever be lowered. `.dupes-ignore.toml` documents 5 known false
  positives (3 Cypher query builders in `db/graph/query.rs`, 2
  `rust-mcp-sdk` `Tool::tool` schema declarations). `Makefile` adds
  `make check` (fmt + clippy + test + dupes) and `make dupes-cleanup`
  targets. `.github/workflows/ci.yml` and `.github/workflows/release.yml`
  cache, install, run `cargo dupes check`, and surface stale ignores via
  `cargo dupes cleanup --dry-run` inside the existing `test-unit` job.
- **Docs**: Added `docs/specs/duplication_quality_gate.md` (full design
  spec, measured curves, Phase 2 backlog); `AGENTS.md` documents the gate
  and the duplicate-suppression policy next to the `#[expect(..., reason)]`
  rule; `CONTRIBUTING.md` adds the gate to the contributor checklist and
  the install one-liner to prerequisites; `README.md` documents the gate
  in the development section.

---

## v1.9.0 — Refactor: Cognitive Complexity Reduction & Threshold Tradeoff

Internal code-health release: refactored 11 high cognitive complexity functions into modular helpers, fixed a Groovy non-ASCII byte boundary panic, raised `cognitive-complexity-threshold` from 15 to 20, retired 20 obsolete `#[expect(clippy::cognitive_complexity)]` attributes, and documented an auditable expectation policy rule (`score - 7 * tracing_macros <= 20`).

- **Refactor(complexity)**: Refactored 11 complex parser and ingest functions into clean, focused helpers: `collect_declarations` (16→5), `parse_acl` (27→3), `k8s_spec_summary` & `extract_k8s_references` (16/16→4/3), `extract_single_call_intent_javascript` (17→5), `extract_method_calls` (18→3), `strip_comments_line` (17→8), `extract_decorators` (29→2), `link_method_overrides` (20→6), `extract_brace_block` (20→6), `parse_if_statement` (25→3).
- **Fix(groovy)**: Corrected character boundary indexing in `read_word` (`groovy/refs.rs`) for words ending in non-ASCII characters (e.g. `// está`), resolving a panic during Groovy source scanning.
- **Test**: Added unit test coverage for Java, TypeScript, C# decorators, VTC embedded brace blocks, `.bind(this)` & `this.prop` JavaScript call intents, Groovy non-ASCII comment handling, and unnamed Kubernetes ports. Fixed three JavaScript call intent unit tests that were silently passing.
- **Chore(config)**: Raised `cognitive-complexity-threshold` from 15 to 20 in `clippy.toml`. Documented the exact `+7` score inflation per `tracing` macro call and established the auditable policy rule. Cleaned up 20 obsolete `#[expect]` attributes and updated reasons for the remaining 8 macro-dominated functions.

---

## v1.8.3 — Refactor: Split Oversized Functions into Helpers

Internal code-health release: every function exceeding 100 lines was
split into helpers (no public-API or behaviour change), the
`too_many_lines` clippy threshold was raised to the upstream default
of 100, and all 41 `#[expect(clippy::too_many_lines, …)]` opt-outs were
retired. Reasoning is in `clippy.toml` (measured curves under the
thresholds). No schema changes, no re-index required for already
indexed repositories.

- **Refactor(extractor)**: `process_capture` (421 lines) — the central
  tree-sitter capture dispatcher — split into one private handler per
  capture-name family (`handle_class_captures`, `handle_method_captures`,
  `handle_kotlin_decl_captures`, `handle_kotlin_function_capture`,
  `handle_function_captures`, `handle_css_scss_capture`,
  `handle_html_capture`, `handle_rust_capture`, `handle_python_capture`,
  `handle_markdown_capture`, `handle_dom_css_ref_capture`,
  `handle_groovy_capture`, `handle_csharp_capture`,
  `handle_cpp_captures`). Dispatcher drops to a flat match; each
  handler holds ≤5 params and ≤100 lines. `tracing/log`-induced
  lifetime noise resolved with named lifetimes on the shared capture
  context.
- **Refactor(parser)**: `parse_single_file` (298 lines) — the per-file
  format dispatcher — split into `FileCtx` state + per-grammar
  dispatchers (`dispatch_query_lang`, `dispatch_html_lang`,
  `dispatch_config_lang`, `dispatch_lexical_lang`). Dispatch is now
  data-driven via the shared context; early returns for filename-based
  detection (`Jenkinsfile`, `Directory.Packages.props`) preserved.
- **Refactor(ingest)**: `resolve_reference_intents_with_context` and its
  per-intent resolution moved into phase helpers:
  `LookupMaps::build` / `context()` for the 7 lookup tables;
  `resolve_intent` (the central dispatch), `resolve_plain`,
  `resolve_typed` (the dot-`::`-path-qualified family), plus the
  container-related helpers and the `push_relationship` filter for
  nested-decl self-references + dedup. The alias-redirection step was
  pulled into the caller so `resolve_intent` stays pure. `aliases.rs`'s
  `build_alias_map` split into `index_file_entities`,
  `build_file_defaults`, `resolve_entity_aliases`, and the cycle
  collapser `collapse_alias_cycles` (its terminal calculation lifted to
  `chain_terminal`). `calls.rs`'s `resolve_single_call_intent` split
  into a dispatcher that chains `resolve_super_call`,
  `resolve_implicit_this_call`, `resolve_static_receiver_call`,
  `resolve_receiver_call`, `resolve_bare_call` — with the `super`
  branch kept terminal so unresolved `super()` never falls through to
  the bare-name fallback (regression test
  `test_python_super_init_no_parent_returns_no_edge`).
- **Refactor(pipeline)**: `run_pipeline_inner` (264 lines) — the indexing
  pipeline orchestrator — split into `classify_pipeline_inputs` (file
  discovery + classification), `run_streaming_ingest` (the parse →
  embed → ingest stages), `spawn_parse_stage`,
  `spawn_embed_task` + `embed_and_forward` + `maybe_reset_session`,
  `spawn_ingest_task`, plus two log-only helpers
  (`log_nothing_to_index`, `log_file_classification`,
  `log_parse_and_ingest_complete`) extracted to keep the
  `tracing/log` macro cost out of the control-flow score. `PipelineInputs`
  carries the per-file pack.
- **Refactor(db)**: `get_entity_subgraph` (268 lines) split into
  `is_query_unsupported_check`, `resolve_subgraph_root_node`,
  `find_root_by_uuid`, `collect_related_nodes`, `finalize_nodes`,
  `collect_subgraph_edges`, `build_edge_query`,
  `plain_edge_query`. `upsert_entities` split into
  `build_entity_params` and `auto_link_contains` (placed at module
  scope so they aren't picked up as trait methods). `kind_to_label`
  simplified to `format!("{kind:?}")` — every variant's Neo4j label
  equals its own name, so the 110-arm match collapses to a `Debug`-derived
  string.
- **Refactor(models)**: `Display for EntityKind` (110 arms) — replaced
  with a module-level `KIND_LABELS: &[(EntityKind, &str)]` table plus a
  6-line `fmt` that looks up the table and falls back to `Debug` for any
  future variant. The unknown-arm fallback also guarantees a future
  variant can never render empty.
- **Refactor(parser): per-language extractors split into helpers.**
  `toml.rs`: `extract_cargo_package` / `extract_cargo_features` /
  `extract_workspace_members`. `groovy/mod.rs`: `GroovyScan` with
  `try_type_declaration` / `try_methods` / `try_property` / `push_property`
  and a top-level `collect_instance_names` helper. `groovy/properties.rs`:
  `try_extract_property` split into `strip_leading_annotations`,
  `try_extract_initialized_property`, `try_extract_bare_property`,
  `find_bare_property_type`. `varnish/vcl.rs`: `parse_sub_body` +
  `parse_call_statement` + `parse_dotted_path_statement` +
  `parse_ident_statement` + `record_method_call`. `varnish/vcc.rs`:
  `VccState` + `handle_module` / `handle_function` / `handle_object` /
  `handle_method` / `handle_other` + `take_prose` + `process_line`.
  `varnish/vtc.rs`: `VtcContext` + `handle_test_case` / `handle_server`
  / `handle_client` / `handle_varnish` / `handle_logexpect` /
  `handle_barrier` + `dispatch` + `collect_instance_names`.
  `rust/types.rs`: `collect_type_nodes` split into `capture_type_*` /
  `handle_*` / `walk_ancestors_until` / `recurse_children` /
  `handle_token_tree` (with the O(N) skip-check preserved).
  `typescript.rs`: `process_export_clause_specifiers` +
  `extract_export_statement_intents`. `cpp.rs`: `extract_call_expr_intent`
  + `extract_type_identifier_intent` + dispatch. `helm.rs`:
  `values_ref_parts` + `scoped_var_ref_parts`. `html.rs`:
  `extract_script_imports` + `extract_link_stylesheet_imports` +
  `find_tag_name` + `collect_link_attributes` (which removed the inner
  `excessive_nesting` expects). `parser/context.rs`:
  `compute_fqn_and_context` split into `dot_qualified`,
  `path_qualified`, plus an `FqnShape` enum classifier (`DotQualified` /
  `PathQualified` / `Prefixed(&'static str)` / `MacroInvoke` / `BareName`)
  that keeps the match exhaustive over `EntityKind`. `enrich.rs`: the
  docstring/decorators/class-inheritance/CssPath/CSharp FQN/type-references
  blocks split into focused helpers around a `FqnEnrichment` struct
  (`apply_java_package` / `apply_cpp_namespace` / `apply_csharp_scope`)
  + `set_markdown_embed_text` + `apply_js_require_alias` +
  `record_covered_range` + `extract_entity_decorators` +
  `retain_non_self_references`. `mcp_tools/.../format.rs`:
  `format_entity` split into `format_string_list` (shared by
  `subclasses` / `implementers` / `dependencies`) and `append_samples`
  (used by both the type-usage and the callers summary).
- **Test(parser)**: Three oversized tests split. `groovy/tests.rs`
  `test_groovy_parse_sample_full_file` (124 lines) split into
  `test_groovy_parse_sample_full_file_types`,
  `test_groovy_parse_sample_full_file_methods_and_properties`,
  `test_groovy_parse_sample_full_file_docstrings`.
  `extractor/tests.rs` `test_extract_entities_markdown_section_body_in_embed_text`
  (119 lines) split into `test_extract_entities_markdown_section_fqn_chain`
  plus the slimmed body test. `models/entity.rs` gains a `test_display_labels`
  test (20 spot-checks across language families — the new `KIND_LABELS`
  table had no test coverage).
- **Chore(ingest)**: Plain-expect-removal touches — `bin/knot.rs`
  `main()`, `pipeline/watch.rs` `setup_watch_mode_with_progress` — plus
  the paired-attribution files in the language extractors
  (`groovy/{accessors,methods}.rs`, `parser/javascript/jsx.rs`,
  `parser/json_config.rs`, `parser/rust/tests.rs`,
  `extractor/post_passes.rs`). All unfulfilled at the new 100-line
  threshold; now unenforced.
- **Clippy config**: `clippy.toml` raised `too-many-lines-threshold`
  from 80 → 100 (upstream default) and documented the measured curves
  under both `too_many_lines` and `cognitive_complexity`. The
  `cognitive_complexity` annotation now records the measured
  `tracing/log` macro inflation observed across `axum → tower/log →
  tracing/log`.

- **cargo fmt** clean | **cargo clippy --all-targets --all-features -D warnings** clean
- ✅ Unit tests passing (1250 lib + 3 + 4 binary tests) | **E2E suites** status:
  21/21 (typescript, java, javascript, web, kotlin, rust, rust_reference_resolution,
  python, rust_test_module, build_systems, config, k8s_helm, groovy,
  cross_repo_dep, repo_scope, cross_lang_ref, cpp, markdown,
  contains_autolink_index, varnish, csharp) — see CI

---

## v1.8.2 — Refactor: Code Deduplication and Typo Cleanup

Internal code-health release: deduplication, modularization of the
groovy and javascript parsers, type consolidations in the db/models
layer, and a stack of typo / UK→US spelling fixes. A new
disambiguation fallback ladder lands in the ingest reference resolver.
No schema changes, no re-index required for already-indexed
repositories.

- **Refactor(parser)**: Modularize the groovy parser into a `groovy/`
  directory module (submodules: `mod`, `capture`, `inheritance`,
  `methods`, `properties`, `accessors`, `refs`, `utils`, `tests`).
  Mirrors the csharp / rust / varnish directory-module style. Pure
  file move; no behaviour change.
- **Refactor(parser)**: Modularize the javascript parser into a
  `javascript/` directory module (submodules: `mod`, `refs`, `imports`,
  `jsx`, `inheritance`, `dom_css`, `tests`). `pub(crate)` re-exports
  in `mod.rs` preserve the public API for `captures`, `enrich`,
  `post_passes`, `orphans`, `test_utils` and `typescript`.
- **Refactor(db, models)**: `models::RootCandidateLite` collapses to a
  type alias of `db::graph::RootCandidate` so the wire payload and the
  db projection cannot drift apart. `ResolvedSubgraphRoot` extracted
  from a tuple return. Cypher → cipher rename in the reference-target
  resolution ladder.
- **Refactor(cli)**: `filter_repos_by_name` extracted as a pure helper;
  CLI table formatter, `explore_file`, `find_callers` and
  `search_hybrid_context` cleaned of redundant branches.
- **Refactor(mcp, parser)**: Inline `mcp_tools/search_hybrid_context/enrich.rs`
  into the surrounding `mod.rs`; extract `extract_call_reference_intents`
  in `extractor/captures.rs`.
- **Refactor(parser)**: Tighten varnish (lexer/vcc/vcl/vtc),
  csharp, rust, java, markdown, typescript and msbuild parsers —
  dead-code removal, helper extraction, `#[cfg(test)]` gating on
  test-only re-exports so `cargo clippy` (lib profile) stays
  warning-free.
- **Refactor(docs, utils, bin)**: Normalize British → American English
  across doc-comments (`maximise` → `maximize`, `behaviour` → `behavior`,
  `initialise` → `initialize`, etc.); tighten utility modules and
  CLI entry points.
- **Feat(ingest)**: New `resolve_homonym_fallback` ladder that
  disambiguates homonym callees (same method name, different targets)
  when neither FQN nor receiver matches. 4-step escalation:
  arg-count + same-file, arg-count, same-file, receiver-chain,
  single-unambiguous. The hot FQN / receiver lookups remain unchanged
  and the ladder only kicks in when they fail.
- **Test(parser)**: Add `collect_value_references` helper to
  `test_utils` (matching the existing `collect_extends` /
  `collect_implements` convention); dedup 4 inline filter-map blocks in
  the python ValueReference tests.
- **Chore(docs)**: `AGENTS.md` groovy entry refreshed to reflect the
  new directory layout.
- **cargo fmt** clean | **cargo clippy --all-targets --all-features -D warnings** clean
- ✅ Unit tests passing (lib + binaries) | **E2E suites** status: see CI

---

## v1.8.1 — Reference Repo Attribution (`find_callers` rows carry their repository)

Purely additive projection + rendering change: every row returned by
`find_references` (MCP `find_callers` / CLI `knot callers`) now identifies the
repository it belongs to. No schema, no API signature, no re-index.

- **Feat(query)**: `relationship_query`, `overridden_by_query`, `overrides_query`
  and the reference-target resolution ladder now project `repo_name`
  (referencing entity) and `target_repo_name` (referenced entity);
  `overrides_query` swaps the aliases to match its mirrored projection. The
  deprecated `QueryExt::find_callers` path projects `caller.repo_name` too.
  New pure `reference_target_query` helper extracted from
  `resolve_reference_targets` for testability.
- **Feat(models)**: `TargetRow.repo_name` — `resolution.targets[]` is now
  self-labeling. `parse_reference_row` reads `repo_name` / `target_repo_name`
  (`.ok()` → `null` when the node predates repo attribution), keeping the JSON
  contract additive.
- **Feat(ui)**: caller entries, target group headers, resolution bullets and
  the CLI table render `(repo: <name>)` via the shared `format_file_line`
  helper (no more inline path formatting in `format_reference_entry`); the
  table labels the Target column only for genuine cross-repo references.
  Unlike search in v1.8.0, the annotation is emitted whenever the field is a
  non-empty string — single-repo callers output gains the label too
  (intentional, consistent with search).
- **Test(e2e)**: `run_repo_scope_e2e.sh` Group C extended with 6 attribution
  assertions (MCP Markdown, CLI parity, JSON raw fields, resolution targets,
  single-repo regression guard) — observed red before implementation
  (6 red / 27 green).
- **Docs**: README, `.prompt`, `.knot-agent.md`, callers skill
  (`.knot-agent-skills/callers.md` + `knot-callers/` variant) and the
  `find_callers` MCP tool description.
- **cargo fmt** clean | **cargo clippy --all-targets --all-features -D warnings** clean
- ✅ 1256 unit tests passing | **21/21 E2E suites** passing | repo-scope suite 33/33

---

## v1.8.0 — Repository Scope Selection (`all` / Multi-Repo Filtering)

Closes [#19 — Add new search across all repos option](https://github.com/raultov/knot/issues/19).
`repo_name` (MCP) and `--repo` (CLI) now accept a single repository
(unchanged), a comma-separated union list, or the sentinel `all`
(case-insensitive) / `*` — identical semantics on both surfaces.

- **Feat(models)**: New `RepoScope` enum (`All` / `One` / `Many`) with
  `parse` / `parse_optional` / `from_json` / `filter_names` /
  `is_unfiltered`. Normative rules: trim, split on `,`, drop empty
  tokens, dedupe preserving first-occurrence order; the sentinel wins
  over any other token in the same list; repo names stay case-sensitive;
  unknown names are silent no-rows. MCP additionally accepts a JSON
  string array (`"repo_name": ["a", "b"]`).
- **Feat(db)**: Qdrant multi-value filter — new pure `build_repo_filter`
  helper emits `MatchValue::Keyword` for one repo and
  `MatchValue::Keywords` for N, staying on the existing `repo_name`
  Keyword payload index; an empty scope means no filter.
- **Refactor(db)**: Neo4j predicates unified on `x.repo_name IN
  $repo_names` with `Vec<String>` list parameters; ~10 duplicated
  per-scope query branches in `query.rs` collapsed; `QueryExt` (7
  methods) and `VectorSearchExt::search` now take `repo_names: &[String]`
  (empty = unfiltered). `IN` with one element is plan-equivalent to `=`,
  so single-repo queries do not regress.
- **Feat(mcp)**: New `repo_scope_from_args` helper; `search_hybrid_context`,
  `find_callers`, and `explore_file` accept single / comma-list / `all` /
  `*` / JSON array, and their schema descriptions teach the syntax.
  `list_repo_dependencies`, `list_repositories`, and subgraph traversal
  are unchanged (single-repo contract).
- **Feat(cli)**: `knot search/callers/explore --repo` accepts lists and
  the sentinel via the tested `build_repo_scope` helper; an absent flag
  keeps the auto-detected repo default.
- **Feat(ui)**: Every search row is annotated with `(repo: <name>)` in
  the CLI table and MCP Markdown output, so multi-repo results are
  self-labeling.
- **Fix(explore)**: `explore_file` now surfaces `ambiguous_path_candidates`
  whenever ≥ 2 repositories match the same relative path (not only on an
  empty match), renders them in CLI/Markdown output, and the suffix
  fallback query matches repo-relative paths.
- **Test(e2e)**: New BDD suite `tests/run_repo_scope_e2e.sh` (27
  assertions: sentinel, lists, whitespace/unknown/duplicates,
  find_callers, explore_file ambiguity, JSON array, CLI parity, output
  labeling) registered as the 21st suite; observed red before
  implementation (17 red / 10 regression guards green).
- **Docs**: README, `.prompt`, `.knot-agent.md`, MCP server instructions,
  and the roadmap updated with the scope syntax and the global
  `max_results` caveat for multi-repo scopes.
- **cargo fmt** clean | **cargo clippy --all-targets --all-features -D warnings** clean
- ✅ 1232 unit tests passing | **21/21 E2E suites** passing | repo-scope suite 27/27

---

## v1.7.2 — Deterministic Subgraph Root Resolution & MSBuild/NuGet Build-System Support

Part A: deterministic subgraph root resolution (the `get_entity_subgraph`
root pick is no longer arbitrary on a bare-name query). Part B: MSBuild
(`.csproj` + `Directory.Packages.props`) is now a first-class build system
— C# repos report `build_system: "nuget"` and produce cross-repo
`DEPENDS_ON` edges. Plan:
`docs/specs/subgraph_root_resolution_and_msbuild_support_plan.md`.

### Part A — Subgraph

- **Feat(query)**: New pure `root_kind_rank(kind)` precedence in
  `src/db/graph/query.rs` — types (`csharp_class`, `rust_struct`,
  `python_class`, etc.) outrank callables (the constructor homonym in C#,
  for instance); callables outrank members; namespaces / modules /
  markdown rank below callables; everything else lands at rank 4. None
  → rank 4. Used by `rank_root_candidates` to order candidates within
  a tier by `(rank, file_path, start_line, uuid)` — the trailing tuple
  is a total order because neither `name` nor `fqn` is unique (`<module>`
  entities and partial classes share both).
- **Feat(query)**: New `resolve_subgraph_root(name, repo_name)` method on
  `GraphDb` walks the existing `target_resolution_tiers` ladder
  (`query.rs:46-77`) with early stop, then applies `rank_root_candidates`
  to the winning tier. First non-empty tier wins; result is a
  `(winner, tier, total_candidates)` triple.
- **Feat(query)**: `get_entity_subgraph` now anchors the traversal on the
  resolved UUID, not on the bare name — eliminates the prior
  homonym-union defect (where `?entity=McpServer` returned the union of
  the class and the constructor neighbourhoods under a single
  `root_id`). The `root_match_clause` Cypher splicer has been deleted.
- **Feat(query)**: `get_entity_subgraph` now sorts the collected nodes
  by `uuid` before truncating under `max_nodes`, so the retained subset
  is identical across repeated calls.
- **Feat(models)**: New optional `root_resolution: Option<RootResolution>`
  field on `SubgraphResult` (`src/models/subgraph.rs`). When the
  subgraph was queried by name, it carries `{ query, tier,
  total_candidates, chosen, candidates[≤10] }` so consumers can
  understand how the root was picked. `serde(default)` keeps older
  payloads deserialisable; knot-server is not required to surface it.
- **Behavior Change**: Callers that previously passed a bare name and
  received the union of all homonyms' neighbourhoods now receive the
  chosen root's neighbourhood only — result sets get **smaller**, not
  just differently rooted. Fully-qualified `?entity=<fqn>` queries now
  resolve via the `ExactFqn` tier instead of returning an empty
  subgraph.

### Part B — MSBuild/NuGet

- **Feat(input)**: `csproj` is now in both `CORE_EXTENSIONS` and
  `SUPPORTED_EXTENSIONS` (extension-based discovery, indexed regardless
  of `--include-config-files`); `Directory.Packages.props` is in
  `BUILD_SYSTEM_NAMES` (exact-filename match — the `props` extension is
  in no table, so only the exact name is admitted). No new crates; no
  CURRENT_STATE_VERSION bump.
- **Feat(parser)**: New `src/pipeline/parser/languages/msbuild.rs`
  module. Mirrors the Maven `xml.rs` parser shape (roxmltree, local-name
  helper, BOM-tolerant string source). Emits one `ProjectIdentity` per
  `.csproj` and one `BuildDependency` per `<PackageReference>`.
  Identity fallback chain: `<PackageId>` → `<AssemblyName>` → file
  stem. `<ProjectReference>` is intentionally skipped (see
  `§10.4 / §15` of the plan). UTF-8 BOMs are stripped defensively
  before parsing — pinned by a unit test against the literal BOM bytes
  rather than relying on `roxmltree` tolerance (the spec notes the
  library's BOM behaviour is reported inconsistently across versions).
- **Feat(parser)**: Central Package Management (CPM) resolution.
  Version-less `<PackageReference>` elements look up their version in
  the nearest ancestor `Directory.Packages.props`, walking up from the
  csproj's directory to the repo root. The map is built and cached
  once per props file in a process-local `OnceLock<Mutex<HashMap>>` so
  N csproj projects sharing the same props file produce 1 read. Cache
  lifetime = process (build files do not change mid-run).
- **Feat(ingest)**: `parse_build_system_from_fqn` and
  `parse_artifact_identity` recognise the `nuget:` prefix (NuGet IDs
  are flat, like Cargo). `match_dependency_to_repository` gains a
  NuGet arm **before** the Maven-style branch (the `nuget:` prefix has
  no dot — without the early arm, `parse_maven_style_dep` would
  mis-read `nuget:Acme.Auth.Lib:1.0.0` as group="Acme.Auth.Lib",
  artifact="1.0.0"); the Cargo fallback also gains a
  `crate_name != "nuget"` guard.
- **Feat(ingest)**: `link_cross_repo_dependencies` primary selection
  now prefers NuGet identities carrying the `identity: package_id`
  marker over depth-tied unmarked candidates — partition by marker
  first; fall back to the unmodified shallowest-`min_by_key` when no
  marker is present. The marker is emitted only by the MSBuild parser,
  so Maven / Gradle / Cargo / npm selection is bit-for-bit unchanged
  (pinned by cross-repo e2e Test 8). The known consequence: a repo
  with no `<PackageId>` (e.g. `openlogi-net`) falls through to the
  alphabetically-first depth-2 stem — harmless for cross-repo because
  nothing consumes it as a package; solution-level identity is
  deferred.
- **Docs(mcp)**: `list_repo_dependencies` tool description now lists
  NuGet among the supported build systems and notes the `--clean`
  re-index recommendation for repos previously reported as
  `build_system: "none"`.
- **Test**: 11 new pure unit tests (4 for kind ranking,
  4 for candidate ordering, 3 for disclosure serialisation), 3 new
  discovery sync-guard tests, 18 new MSBuild parser tests (csproj
  core, CPM resolution, BOM handling), 6 new cross_repo wiring tests
  (NuGet parser, marker detection, ordering-hazard regression marker).
- **Docs**: `docs/specs/csharp_support_plan.md` §14.1 is now marked
  superseded by this plan (its "suffix-based discovery" blocker
  premise was wrong — `Path::extension()` yields `"csproj"`, the
  ordinary extension branch suffices).
---

## v1.7.1 — find_callers Target Resolution & Substring Noise Reduction

- **Feat(query)**: Implement a two-stage target resolution ladder for `find_references` / `find_callers`. Matching is precedence-based: exact FQN → FQN suffix (`Type.member`) → exact name → signature prefix (`accept(List`) → fuzzy substring. An exact match now suppresses all fuzzy substring noise. **Behavior Change**: Queries that previously returned fuzzy noise alongside an exact hit now return only the exact hit.
- **Feat(db)**: Add `entity_name_text` and `entity_fqn_text` `TEXT` indexes to Neo4j to speed up `ENDS WITH` and `CONTAINS` queries.
- **Feat(cli)**: Surface resolution metadata (tier matched, fuzzy warning, truncation notice) in both the CLI table formatter and markdown formatter.
---

## v1.7.0 — C# Language Support

Closes [#5 — help wanted: add C# support](https://github.com/raultov/knot/issues/5).
C#/.NET codebases now get the same indexing fidelity as Java and Kotlin: entity
extraction, namespace-qualified FQNs, `CALLS` / `EXTENDS` / `IMPLEMENTS` /
`REFERENCES` / `CONTAINS` / `OVERRIDES` edges, XML doc comments, and attributes.
Plan: `docs/specs/csharp_support_plan.md`.

- **Feat(parser)**: Full C# extraction (`.cs`) via `tree-sitter-c-sharp 0.23`.
  Sixteen new `CSharp*` entity kinds: `CSharpClass`, `CSharpInterface`,
  `CSharpStruct`, `CSharpRecord` (both `record class` and `record struct`),
  `CSharpEnum`, `CSharpMethod`, `CSharpConstructor`, `CSharpProperty`,
  `CSharpField` (with `const` → `CSharpConstant` promotion),
  `CSharpDelegate`, `CSharpEvent`, `CSharpIndexer` (`this[]`),
  `CSharpOperator` (`operator +`), `CSharpNamespace`, and
  `CSharpLocalFunction`. Grammar gaps are handled in Rust: `field_declaration`
  has no `name` field (the declarator identifier is resolved up the tree),
  and indexer/operator declarations get synthesised names.
- **Feat(parser)**: Namespace-qualified FQNs — `<namespace>.<Type>.<member>`
  across both namespace forms. A file-level pre-pass handles file-scoped
  namespaces (C# 10, no `body` in the grammar, so types are siblings and
  unreachable by a parent walk); an ancestor walk collects block-form
  namespaces and containing types. Methods also persist
  `enclosing_class_fqn`, so Neo4j `CONTAINS` auto-linking matches by exact
  FQN (Rust parity).
- **Feat(parser)**: `base_list` disambiguation heuristic — interfaces always
  emit `EXTENDS`, structs (and record-structs) always `IMPLEMENTS`, and
  classes/record-classes emit the first entry as `EXTENDS` unless it matches
  the `^I[A-Z]` interface convention. Generic arguments are stripped
  (`IRepository<User>` → `IRepository`).
- **Feat(parser)**: Reference extraction with two C#-specific refinements:
  field-typed receivers are substituted with the declared field type
  (`_repository.FindByIdAsync()` resolves to the exact implementation
  method rather than staying ambiguous), and `base.Method()` is emitted with
  the resolver's `super` receiver so it walks the extends map. Attributes
  (`[Obsolete]`) are captured as decorators **and** as call intents; `using`
  directives and top-level statements (C# 9) are handled by the orphan pass
  with a `CSharpNamespace` synthetic `<module>` entity.
- **Feat(overrides)**: `OVERRIDES` linking extended beyond the JVM. C# joins
  via the `.cs` extension guard plus the `CSharp*` kind allowlists
  (`CSharpMethod`/`CSharpProperty` method-like; the five C# type kinds
  type-like). The module's `JVM_*` vocabulary was renamed to
  `OVERRIDE_CAPABLE_*` to match its widened scope.
- **Feat(tools)**: `explore_file` gains C# kind buckets (Classes, Interfaces,
  Structs, Records, Enums, Methods, Properties & Fields, Delegates & Events,
  Operators & Indexers, Namespaces); `search_hybrid_context`, `find_callers`,
  and `explore_file` descriptions now list C#.
- **Test**: 42 C# parser unit tests (entity kinds, grammar gaps, FQN shapes
  across namespace forms, inheritance heuristic, receiver substitution,
  OVERRIDES end-to-end through resolution, top-level statement orphaning) and
  a new `tests/run_csharp_e2e.sh` suite (registered as the 20th E2E suite)
  covering entity extraction, FQNs, relationships, OVERRIDES, doc comments,
  attributes, semantic search, and find_callers — validated through both the
  MCP server and the CLI.
- **Docs**: README language list + C# section, AGENTS.md parser table and
  entity kinds, Phase 15 marked complete in `docs/specs/multilanguage_roadmap.md`.
---

## v1.6.2 — Accurate Indexing Progress

Indexing progress now reflects the **whole pipeline**, not just file reading.
The percentage used to jump to 100% within ~6 seconds on a 3,713-file repository
and then freeze for several minutes while embedding and ingestion were still
running. v1.6.2 fixes this with a banded formula and a new entity-total signal
from the parser.

- **Fix(progress)**: The percentage now spans the entire run via weighted bands:
  `0–10%` for parsing (`parsed_files / total_files`), `10–90%` for embedding +
  ingestion (`entities_ingested / total_entities`), `95%` during reference
  resolution (no sub-counters available), and `100%` only on `Completed`.
  The bar is monotonically non-decreasing across a full run, and a `Failed`
  state freezes the bar at the last computed value rather than snapping to 0%
  or 100%.
- **Feat(progress)**: `IndexingProgress` exposes `total_entities: u64` (and the
  equivalent JSON field) so downstream consumers can render the entity-level
  counter alongside the file-level one.
- **Feat(parser)**: New `ParseCallbacks` struct replaces the v1.6.1
  `FileParsedCallback` parameter on `parse_files_stream`. It carries the
  existing per-file hook plus a new `on_entities_extracted` hook that fires
  exactly once, after post-parse aggregation and **before** any entity is
  pushed into the bounded channel. This is the exact handoff point that lets
  the percentage transition from the parse band to the ingest band without
  ever saturating at 100% while the channel is still full. Passing `None` is
  unchanged from previous versions, so every existing `None` call site compiles
  untouched.
- **Test(progress)**: New unit tests cover the banded formula edge cases
  (`zero entities`, over-counting, `ResolvingReferences`, `Failed`),
  the monotonicity property over the full pipeline sequence, and the parser's
  publish-before-blocking invariant (`given_a_saturated_channel_when_parsing_completes_then_total_is_published_before_blocking`).
- **Docs**: Updated the `Indexing Progress` section of `README.md` to describe
  the band table and the new `total_entities` field. The `[Progress]` log
  format now also prints `entities <ingested>/<total>` so the curve is
  informative during the long ingestion phase.

> **Semver caveat (deliberate, not accidental):** v1.6.2 is a patch release
> that contains two technically-breaking changes for downstream crates:
>
> 1. Adding `pub total_entities: u64` to `IndexingProgress` breaks any
>    downstream code that constructs `IndexingProgress` with a struct
>    literal. `knot-server` (the only known consumer) is updated in lockstep
>    to `0.3.2`.
> 2. The 5th parameter of `parse_files_stream` changes type from
>    `Option<FileParsedCallback>` to `Option<ParseCallbacks>`. Callers passing
>    `None` are unaffected; callers passing `Some(cb)` must wrap the callback
>    in `ParseCallbacks { on_file_parsed: Some(cb), on_entities_extracted: None }`.
>
> A strict reading of semver would call for `1.7.0`. We are shipping this as
> `1.6.2` because the only known consumer is updated in lockstep. If a third
> party pins `knot = "1.6"` they will get a compile error on upgrade.

See [`docs/specs/indexing_progress_accuracy_plan.md`](docs/specs/indexing_progress_accuracy_plan.md)
for the full design rationale, including the rejected alternatives.
---

## v1.6.1 — Varnish VCL Include Resolution

- **Fix(varnish)**: Resolved an issue where Varnish `include` directives with absolute paths failed to map to their target files. The parser now preserves raw path strings and the resolver uses a multi-strategy approach (repo-root fallback, relative path fallback, and filename fuzzy match) to reliably build the `INCLUDES` relationship.
- **Test(varnish)**: Expanded Varnish E2E integration tests with fixtures for absolute path resolution (`/etc/varnish/language.vcl`).
- **Docs**: Removed completed items ("Varnish VCL support" and CLI commands) from the README roadmap. Added the `varnish_include_resolution_plan.md` spec.
---

## v1.6.0 — Unsafe Elimination & Code Quality Enforcement

- **Fix(css)**: Replaced three `mem::zeroed::<Node>()` unsafe blocks with real tree-sitter-css parse nodes. The zeroed nodes dereferenced null pointers in `start_position()` — genuine undefined behaviour, not a lint technicality. Tests now additionally assert `start_line`, closing a real coverage gap.
- **Refactor(unsafe)**: Eliminated 17 of 18 `unsafe` blocks across the codebase. Environment mutation in tests (`std::env::set_var`/`remove_var`) replaced with `temp_env::with_var()` (panic-safe), `dotenvy::from_path_iter()` (non-mutating), and dependency injection for `knot_env_path()` (HashMap-driven tests). A single audited exception survives in `src/utils/mod.rs` for `SSL_CERT_FILE` injection behind corporate proxies, annotated with `#[expect(unsafe_code, reason = "...")]`.
- **Refactor(lint)**: Converted all bare `#[allow(...)]` attributes to `#[expect(lint, reason = "...")]` with documented justifications across 55 source files. Added documented expects for `too_many_lines` (threshold 80), `cognitive_complexity` (threshold 15), `too_many_arguments` (threshold 5), `excessive_nesting` (threshold 6), and `type_complexity` (threshold 200).
- **Refactor(cli)**: Extracted `SubgraphQueryParams` and `SearchContext` structs to reduce argument counts below the 5-arg threshold. Rewrote `format_file_entities` with a data-driven `KIND_BUCKETS` table, shrinking from 467 to ~30 lines.
- **Refactor(lexer)**: Removed unused `source` field and `current()` helper from the Varnish lexer, eliminating the `Lexer<'a>` lifetime parameter. Test-only `tokenize_hash_comments` gated behind `#[cfg(test)]`.
- **Chore(config)**: Added `clippy.toml` with readability thresholds measured against current production code. Enabled `too_many_lines`, `cognitive_complexity`, `allow_attributes`, and `allow_attributes_without_reason` as warnings in `[lints.clippy]`.
- **Chore(deps)**: Added `temp-env = "0.3"` as a dev-dependency for panic-safe environment mutation in test helpers.
- **Chore(lints)**: Enforced `unsafe_code = "deny"` at crate level. Any newly introduced `unsafe` block (without a documented `#[expect]`) is a compilation error.
- **Docs**: Removed obsolete implementation specs (`unsafe_removal.md`, `varnish_support.md`) — both are now fully implemented and covered by the codebase and CHANGELOG.
- **cargo fmt** clean | **cargo clippy --all-targets -- -D warnings** clean | **19/19 E2E suites** passing | **1037 unit tests** passing
---

## v1.5.7 — Varnish Cache Language Support

- **Feat(parser)**: Full **Varnish Cache** support via hand-written parsers for `.vcl` (configuration), `.vtc` (test cases), and `.vcc` (VMOD C source). No tree-sitter grammars required — all three formats are decoded by a single hand-rolled lexer that handles VCL's 15 documented gotchas (duration maximal-munch, adjacent string concatenation, ACL mask literals, identifier hyphens, `${...}` macro tokens, version markers, dotted paths, quoted header names, comment forms, etc.).
- **Feat(vcl)**: VCL extraction emits `vcl_version`, `vcl_subroutine` (custom), `vcl_builtin_sub` (with `vcl_*` name + multi-part aggregator), `vcl_backend`, `vcl_probe` (named and inline), `vcl_acl`, `vcl_import` (with `as` alias + `from` path), `vcl_object_instance` (`new x = directors.round_robin()`), plus declarations for `include`, `unused`, VMOD method calls, and `req.backend_hint = X;` assignments (resolved to `USES_BACKEND` edges). Bodies of `if/elseif/else` blocks are scanned recursively so `set req.backend_hint = …` inside conditionals still emits the edge. The Fastly VCL dialect is detected and skipped (returns empty entities, logs `debug`).
- **Feat(vtc)**: VTC extraction emits `vtc_test_case` (from `varnishtest`/`vtest`), `vtc_server`, `vtc_client`, `vtc_varnish_instance`, `vtc_logexpect`, `vtc_barrier`. Embedded VCL inside `varnish vX { … }` blocks is delegated to the VCL parser with line offsets so cross-references resolve. `-errvcl` blocks are skipped. `-vcl+backend` synthesises `vcl_backend` entities per `server` declaration with `is_test_context = true` and `ValueReference` to `vtc:server:<name>`.
- **Feat(vcc)**: VMOD C source extraction emits `vcc_module`, `vcc_function`, `vcc_object`, `vcc_method`, plus `$Event`, `$Restrict`, ENUMs, and default parameters. Methods are bound to their owning object via `enclosing_class`.
- **Feat(relationships)**: 7 new `ReferenceIntent` variants (`VclSubCall`, `VclBackendRef`, `VclProbeRef`, `VclAclRef`, `VclInclude`, `VclVmodImport`, `VclUnusedRef`) and 6 new `RelationshipType` variants with directed `Display` forms (`UsesBackend`, `UsesProbe`, `UsesAcl`, `Includes`, `ImportsVmod`, `DeclaredUnused`). Three-way match enforced across `entity.rs` (Display), `db/graph/utils.rs` (kind_to_label), `pipeline/parser/context.rs` (compute_fqn_and_context).
- **Feat(parser-orchestrator)**: Varnish built-in sub aggregators (`vcl_recv_aggregator`, etc.) are now emitted globally in `parse_files_stream` via a new `aggregate_varnish_builtin_subs` post-parse step in `languages/varnish/mod.rs`, ensuring one aggregator per sub name across the repo (with `file_path` = lex first match per `discover_files` sort order). Wired into `src/pipeline/parser/mod.rs` via a shared `Arc<Mutex<Vec<ParsedEntity>>>` buffer.
- **Feat(cli)**: `explore_file` now displays Varnish entities via a fallback `## Other Entities` bucket so all 18 Varnish kinds remain visible to LLMs (previously fell through `_ => {}` and were silently dropped).
- **Test(unit)**: 68 unit tests in `pipeline::parser::languages::varnish` covering lexer gotchas, dialect guard, VCL sub/backend/probe/acl/import/include/unused/aggregate, VTC server/client/varnish/logexpect/barrier/errvcl/vcl+backend synthesis, VCC module/function/object/method/default params.
- **Test(e2e)**: New `tests/run_varnish_e2e.sh` with **25 assertions** covering entity counts, all 6 relationship types, VCL/VTC/VCC extraction, multi-part sub aggregation, Fastly suppression, unique-token semantic search, and `explore_file` listing. Registered as the 19th suite in `tests/run_all_e2e_fast.sh`.
- **Docs**: New spec `docs/specs/varnish_support.md` (1072 lines covering scope, data model, hard problems, lexing gotchas, phases, gotcha catalog). README updated with Varnish language section + E2E command.
- **cargo fmt** clean | **cargo clippy --all-targets -- -D warnings** clean | **1037 unit tests** passing | **19/19 E2E suites** passing
---

## v1.5.6 — Groovy Property Accessors & Parser Hardening

- **Fix(groovy)**: Javadoc block-comment continuation lines no longer produce phantom method entities or corrupt scope tracking. New `strip_comments_line` helper tracks multi-line `/* */` state across lines, and brace counting operates on the code-bearing remainder only.
- **Feat(groovy)**: Bare property declarations (`Path baseDir`, `boolean cacheable`, `private final Path ROOT`) are now indexed as `GroovyProperty` entities. Previously only initialized properties (`String name = 'test'`) were detected.
- **Feat(groovy)**: Compiler-generated property accessors (`getX`/`setX`/`isX`) are synthesised as first-class `GroovyMethod` entities, enabling `OVERRIDES` linking between Groovy properties and interface getter declarations. Explicit getters/setters suppress synthetic ones, and `final` properties emit getters only.
- **Fix(groovy-scm)**: Fixed `queries/groovy.scm` to compile against tree-sitter-groovy v0.1.2 by replacing `variable_declaration` with `local_variable_declaration`. Added `function_definition` capture patterns for `def`-style methods.
- **Test(unit)**: 30+ new unit tests covering comment stripping, bare property detection, synthetic accessor generation, override linking for property accessors vs interface getters, and the tree-sitter query compilation assertion.
- **Test(e2e)**: Added Group G in `tests/run_groovy_e2e.sh` — validates `find_callers` Overridden-by/Overrides for properties, `explore_file` lists properties, Javadoc phantom regression guard, and Neo4j dedup/no-override invariants.
- **Docs**: Updated README Groovy section with property accessor synthesis details.
- **cargo fmt** clean | **cargo clippy --all-targets -- -D warnings** clean | **969 unit tests** passing
---

## v1.5.5 — JVM Method Override Relationships

- ✅ **Feat(resolve)**: Implemented JVM method-level `OVERRIDES` relationships. The graph now links a method in a subtype directly to the method it overrides/implements in a supertype, enabling reverse-dependency queries to surface implementations and declarations bidirectionally.
- ✅ **Feat(query)**: `find_callers` now returns two new directed buckets for JVM entities: **Overridden by** (implementations/descendants of the queried method) and **Overrides** (declarations/ancestors the queried method overrides).
- ✅ **Refactor(query)**: Extracted duplicate Neo4j row parsing logic in `query.rs` into a shared `parse_reference_row` function.
- ✅ **Test(e2e)**: Added Group F in the Groovy E2E suite to verify method overrides bidirectionally. Added cleanup for autolink test artifacts.
- ✅ **Docs**: Marked the `method_override_relationships.md` spec as implemented and updated the README with the new override discovery use cases.
- ✅ **cargo fmt** clean | **cargo clippy** clean | Unit tests passing
---

## v1.5.4 — Groovy Docstring Extraction

- ✅ **Fix(groovy)**: The Groovy lexical parser now extracts GroovyDoc/comment blocks as entity `docstring` for classes, interfaces, enums, traits, methods (`def`, typed single-line and multi-line signatures) and properties. Previously all 5 `ParsedEntity::new` call sites passed `None`, so semantic search could not match Groovy entities by the concepts described in their GroovyDoc (e.g. nextflow's `PluginExtensionPoint.init` was invisible to a "channel factory initialization" query despite being indexed).
- ✅ **Feat(parser)**: New `extract_preceding_docstring` in `src/pipeline/parser/languages/groovy.rs` walks backwards from each declaration: skips annotations (`@PackageScope`, `@Override`) and tolerates one blank line; captures the adjacent `/** ... */` / `/* ... */` block or a burst of `//` lines; stops at `package`/`import`/code lines so license headers never leak into the first class of a file. Markers are stripped via the shared `strip_comment_markers`.
- ✅ **Test(unit)**: 18 new tests — 11 for the backwards-walk policy (adjacent block, annotations, `//` bursts, blank-line tolerance, license-header guard, empty/malformed comments, file start) and 7 for the wiring into `extract_entities_groovy`, including the literal nextflow `PluginExtensionPoint` fragment; `test_groovy_parse_sample_full_file` now asserts extracted docstrings; `prepare.rs` gains a contract test that the docstring reaches `embed_text`.
- ✅ **Test(e2e)**: `tests/run_groovy_e2e.sh` gains **Suite E — Docstrings**: the synthetic `PluginExtensionPoint.groovy` fixture now carries the verbatim nextflow GroovyDoc and `@PackageScope`, with Cypher assertions on the `init`/`checkInit` docstrings, a non-empty-docstring entity count, and a Qdrant scroll parity check (3 points for the file) via the REST port.
- ✅ **cargo fmt** clean | **cargo clippy --all-targets -- -D warnings** clean | **912 unit tests** passing | `./tests/run_groovy_e2e.sh` green
---

## v1.5.3 — Groovy Inheritance & Perf Optimization

- ✅ **Feat(groovy)**: The Groovy parser now emits `EXTENDS`/`IMPLEMENTS` reference intents from `class`, `interface`, `trait`, and `enum` declarations, enabling accurate Nextflow-style hierarchy traversal via `find_callers`.
- ✅ **Chore(config)**: Increased default batch size for Rayon parallel ingestion from 64 to 128.
- ✅ **Fix(e2e)**: Stabilized Neo4j healthchecks and Cypher `EXPLAIN` plan checks to prevent flapping timeouts in integration tests.
- ✅ **cargo fmt** clean | **cargo clippy** clean | **894 unit tests** passing
---

## v1.5.2 — Composite Index for CONTAINS Auto-Link

### Performance

- **Composite index `(repo_name, fqn)` on `:Entity`** — the CONTAINS
  auto-link query no longer degrades to O(n²) per-row label scans on
  every entity in the repository.  Large repos (~50K entities) no
  longer timeout at the end of indexing.  The index is created with
  `IF NOT EXISTS` so it migrates automatically into existing
  deployments.

### Internal

- Extracted `index_statements()` from `ensure_indexes()` for unit
  testing (same pattern already used by `build_contains_auto_link_cypher()`).
- Added unit tests covering the new composite index, idempotency of
  `IF NOT EXISTS`, and preservation of all existing index statements.
- Added integration test (`#[ignore]`) that verifies the index appears
  in `SHOW INDEXES` and that `EXPLAIN` of the auto-link Cypher succeeds.
- Added e2e regression script (`run_contains_autolink_index_e2e.sh`)
  with a synthetic Java fixture of 5,200 entities, verifying index
  presence, plan index-seek, correct CONTAINS edge counts, and a time
  budget canary against O(n²) regression.
---

## v1.5.1 — Machine-Independent (Repo-Relative) File Paths

- ✅ **Feat(pipeline)**: All persisted `file_path` values are now stored as **repo-relative** paths with POSIX separators (e.g. `src/pipeline/embed.rs`). New `to_repo_relative` choke point in `src/pipeline/files.rs` (with `ParseConfig.repo_root` canonicalized once at pipeline start) enforces the format: relative to repo root, POSIX separators, no leading `./`, no trailing `/`, R5 warn-and-passthrough for the degenerate out-of-root case. I/O continues to use absolute paths — only the persisted string changes.
- ✅ **Feat(pipeline)**: Index state version bumps from 3 → 4. Existing v3 state files are rejected by `IndexState::load`; the existing stale-version mechanism triggers a one-time full re-index on upgrade with no manual steps. `file_hashes` keys are now the canonical relative path.
- ✅ **Feat(pipeline)**: Entity UUIDs (`Uuid::new_v5` over `repo_name:file_path:fqn:start_line`) become **machine-independent**: the same repo indexed on two hosts now produces identical UUIDs. Reinforced by the new `test_uuid_stable_across_machines` unit test in `src/models/entity.rs`.
- ✅ **Feat(cli)**: `explore_file` (shared by CLI and MCP) now accepts repo-relative paths (preferred), absolute paths under `KNOT_REPO_PATH` / CWD (auto-stripped), and falls back to a path-boundary `ENDS WITH` suffix query. Ambiguous matches across multiple repos surface a `ambiguous_path_candidates` list instead of a silent miss.
- ✅ **Feat(cli)**: New shared `format_file_line` renderer annotates every file mention with `(repo: <name>)` when the owning repo is known, used by both the CLI and MCP answers.
- ✅ **Feat(graph)**: New `QueryExt::find_files_by_suffix` powers the disambiguation fallback — a single Cypher query returning distinct `(file_path, repo_name)` pairs bounded by the indexed `repo_name` when provided.
- ✅ **Feat(mcp)**: `explore_file` tool description updated to state the preferred relative-path input, the absolute-path fallback, and the disambiguation contract.
- ✅ **Feat(parser)**: Rust crate discovery (`CrateDiscovery::crate_for_file`, `compute_rust_file_kind`) still keys on the absolute path — the relative entity path is reconstructed against `repo_root` only when the parser is invoked with a relative path. FQNs are unaffected (asserted by `tests/run_rust_reference_resolution_e2e.sh`).
- ✅ **Test(unit)**: 6 new tests on `to_repo_relative` (nested file, root file, trailing-slash root, backslash normalization, out-of-root R5, leading-dot-slash guard); 3 tests on `IndexState` for relative keys + v3 rejection; 2 tests on the parser for relative `file_path`; 5 tests on input normalization and the suffix query; 1 test on `format_file_line`.
- ✅ **Test(e2e)**: `tests/run_rust_reference_resolution_e2e.sh` queries updated to expect repo-relative fixture paths and to strip cypher-shell's plain-format quoting.
- ✅ **Fix(e2e)**: `tests/docker-compose.e2e.yml` and `tests/run_all_e2e_fast.sh` hardened — Qdrant 1.16+ removed `/health` so the compose healthcheck never reports healthy; `wait_for_port` now probes the actual port via `nc -z` for non-Neo4j services. Pre-flight also frees any foreign container holding the e2e high ports (e.g. a sibling knot-server setup that would silently steal our bind).
- ✅ **Chore(docs)**: Removed two obsolete spec files (`docs/specs/indexing_progress_api.md`, `docs/specs/performance_fix_bfcarena_and_contains.md`) — their designs are now covered by the codebase and CHANGELOG.
- ✅ **Docs**: README upgrade note, `.prompt`, and `.knot-agent.md` updated to teach the relative-paths contract to humans and LLMs alike.
- ⚠️ **Breaking change**: Upgrading from v1.5.0 triggers an automatic full re-index on first run. `.knot/index_state.json` carries a version field that the loader rejects when stale, and `knot-indexer` wipes the repo from both databases before rebuilding. No manual steps required.
- ✅ **cargo fmt** clean | **cargo clippy --all-targets -- -D warnings** clean
- ✅ Unit tests passing.
---

## v1.5.0 — File-Based Indexing Progress Tracking

- ✅ **Feat(pipeline)**: New `ProgressTracker` API (`src/pipeline/progress.rs`) — thread-safe, pollable struct exposing `snapshot()` as a `Serialize`able `IndexingProgress` so `knot-server` can implement `GET /repos/{name}/progress` without a mapping layer. Counters use lock-free atomics; stage/error live behind an `RwLock`.
- ✅ **Feat(pipeline)**: Indexer logs a `[Progress] [<repo>] X/Y files (Z%) — batch #N ingested (M entities)` line after every ingested batch, and a final `100.0%` line before reference resolution. Format pinned by `tests/run_rust_e2e.sh` grep assertions.
- ✅ **Feat(pipeline)**: `run_indexing_pipeline_with_progress()` and `setup_watch_mode_with_progress()` keep the legacy signatures, creating an internal throwaway tracker so CLI (`knot-indexer`) gets the log lines for free without opting into the API.
- ✅ **Feat(parser)**: New `FileParsedCallback` parameter on `parse_files_stream` invoked exactly once per file (success or parse error), keeping the parser decoupled from the tracker.
- ✅ **Test(progress)**: 10 unit tests on `ProgressTracker` (lifecycle, percent rules, concurrent atomicity, JSON serialization); 3 unit tests on `parse_files_stream` callback (once-per-file invariant, error-path counting, `None` regression).
- ✅ **Test(e2e)**: `tests/run_rust_e2e.sh` now asserts the `[Progress]` log format and the 100.0% final line.
- ✅ **Docs(readme)**: New "Indexing Progress" subsection with log-format example and library API sample.
- ✅ **Docs(specs)**: New specification `docs/specs/indexing_progress_api.md` covering the design, thread-safety, and knot-server integration sketch.
- ✅ **cargo fmt** clean | **cargo clippy --all-targets -- -D warnings** clean
- ✅ 854 unit tests passing.
---

## v1.4.13 — Python `super()` and Chained Attribute Resolution

- ✅ **Fix(python)**: `super().__init__()` calls inside subclasses now resolve to the parent class's `__init__` instead of being misattributed to the enclosing class's own `__init__` (or dropped when the parent was unindexed). Reported against LlamaFactory `webui/chatter.py::WebChatModel`.
- ✅ **Fix(python)**: Chained calls like `engine.chatter.method(...)` now resolve via a receiver-chain disambiguator that scores each candidate by how many receiver segments appear in its FQN, picking the unique winner and dropping ties (no guessing). Fixes the case where a homonymous module-level function in another file would otherwise swallow the call.
- ✅ **Feat(python)**: Python parser now emits `ValueReference` for chained attribute access used as a value (e.g. `engine.chatter.loaded`, `load_btn.click(engine.chatter.load_model, ...)`). Trailing identifier of every `attribute` node is captured, except when it is the function of a `call` (already a `Call` intent) or the `object` of a wider attribute chain (avoids duplicate intermediate segments).
- ✅ **Test(e2e)**: Added 6 E2E assertions in `tests/run_python_e2e.sh` covering `super().__init__()` parent resolution (CLI + MCP), self-misattribution guard, and the three chained-attribute patterns (chained call, chained property, method-as-value).
- ✅ **cargo fmt** clean | **cargo clippy --all-targets -- -D warnings** clean
- ✅ 827 unit tests passing.
---

## v1.4.12 — Python Constructor Call Resolution & Agent Skills Packaging

- ✅ **Feat(python)**: Automatically redirect class instantiation (`ClassName(...)`) to constructor (`ClassName.__init__`) in reference resolution, allowing `find_callers` to accurately list class instantiation sites as callers of `__init__`.
- ✅ **Chore(scripts)**: Packaged agent skills into `.knot-agent-skills.sh` installer and `.tar.gz` archive, replacing the previous python-based generation script.
- ✅ **Docs(specs)**: Added specification for Python constructor call resolution.
- ✅ **Docs**: Updated `knot repos` agent skill documentation to include the `--filter` substring parameter.
- ✅ **cargo fmt** clean | **cargo clippy --all-targets -- -D warnings** clean
---

## v1.4.11 — list_repositories MCP Tool & CLI Filter

- ✅ **Feat(mcp)**: Added `list_repositories` MCP tool to list all indexed repositories with optional name filtering (TDQS-optimized description with sibling tool alternatives).
- ✅ **Feat(cli)**: Added `--filter` flag to `knot repos` for case-insensitive repository name filtering (substring match).
- ✅ **Test(e2e)**: Added 5 E2E tests for `list_repositories` covering CLI list, CLI filter, CLI no-match, MCP list, and MCP filter.
- ✅ **Docs(readme)**: Documented `--filter` flag and MCP tool in README.
- ✅ **cargo fmt** clean | **cargo clippy --all-targets -- -D warnings** clean
---

## v1.4.10 — Pipeline Trace Repo Identification & Docs Cleanup

- ✅ **Feat(pipeline)**: All major pipeline trace lines (embed, batch ingest, vector upsert, graph upsert, embedder/ingester worker logs) now include the originating `repo_name` as a `[repo]` prefix, so `knot-server` users can attribute each log line to the repository being indexed.
- ✅ **Docs(readme)**: New "Install Agent Skills (For AI Agents)" section with "Let an LLM do it" prompt for one-line installation via Claude Code, OpenCode, Cursor, etc.
- ✅ **Docs(readme)**: Replaced manual `tar -xz` instructions for the agent-skills bundle with `curl | bash scripts/install-agent-skills.sh`.
- ✅ **Docs(roadmap)**: Added Phase 13 (Markdown Documentation Indexing) to `docs/specs/multilanguage_roadmap.md` with implementation files, design notes, and intentional limitations.
- ✅ **Chore(docs)**: Removed three obsolete E2E isolation specs (`e2e_per_language_split.md`, `e2e_per_suite_fixture_architecture.md`, `kotlin_python_e2e_isolation_fix.md`) already covered by current implementations.
- ✅ **Chore(scripts)**: Corrected `scripts/install-agent-skills.sh` repository URL (`user/` → `raultov/`) and dropped legacy `alias knot-docs` snippet.
- ✅ **cargo fmt** clean | **cargo clippy --all-targets -- -D warnings** clean
- ✅ 802 unit tests passing.
---

## v1.4.9 — Markdown Documentation Indexing

- ✅ **Feat(parser)**: Added Markdown support (`.md`) with `MarkdownDocument` and `MarkdownSection` entities. Section bodies — paragraphs, fenced code blocks, lists, and tables — are captured into `embed_text` for full semantic search over documentation content, not just heading titles.
- ✅ **Feat(parser)**: Hierarchical, file-scoped FQNs (e.g. `README.md::Setup > Installation > Linux`) prevent cross-file and within-file heading collisions.
- ✅ **Test(e2e)**: Added `run_markdown_e2e.sh` (body searchability, cross-file disambiguation, deep nesting, special-character headings) and wired it into `run_all_e2e_fast.sh`.
- ✅ **Docs(readme)**: Documented Markdown language support.
- ✅ Credit: @sdi2200246 (PR #17, closes #8).
- ✅ **cargo fmt** clean | **cargo clippy** clean
---

## v1.4.8 — Parser Refactor & Version Bump

 - ✅ **Refactor(parser)**: Extracted `set_module_default_export` helper in `post_passes.rs` to unify JS and TS default export logic.
 - ✅ **Refactor(parser)**: Simplified `Node` imports and type usage in `utils.rs`.
 - ✅ **cargo fmt** clean | **cargo clippy** clean
---

## v1.4.7 — Benchmark Fixes & CI Dependencies

 - ✅ **Fix(benchmark)**: Added `/usr/bin/time` check and fixed local Neo4j password environment variable.
 - ✅ **Chore(ci)**: Install `time` package in GitHub Actions to support performance benchmarks.
---

## v1.4.6 — CI Quality Gate Refinement

 - ✅ **Docs(agents)**: Documented `allow-dirty` mechanism for `release.yml`.
---

## v1.4.5 — Release Workflow Modularization

 - ✅ **Chore(workflows)**: Gated GitHub Release on unit tests.
 - ✅ **Docs**: Documented CI/Release split and `dist-init` maintenance warning.
---

## v1.4.4 — Search Precision & E2E Suites

 - ✅ **Fix(graph)**: Added deterministic tie-breaker to `find_entities_by_name_prefix`.
 - ✅ **Test(e2e)**: Added 4 new per-language suites and ported Kotlin signature tests.
---

## v1.4.3 — E2E Isolation & Cleanup

 - ✅ **Refactor(e2e)**: Adopted per-suite fixture directory architecture for better test isolation.
 - ✅ **Chore**: Ignore knot state files in fixture directories.
---

## v1.4.2 — Lightweight Mode Removal
 - ✅ **Removed Lightweight Mode**: Deprecated and removed the "only-clients" mode and the `only-clients` feature flag. All builds now include semantic search capabilities (ONNX Runtime + fastembed) by default, as modern deployment environments now provide the necessary GLIBC version.
 - ✅ **Simplified `Embedder`**: Eliminated stub implementations in favor of the full embedding pipeline.
 - ✅ **Cleaned Documentation**: Updated README, Dockerfiles, and tool descriptions to reflect that semantic search is now a standard feature.
 - ✅ **cargo fmt** clean | **cargo clippy** clean
---

## v1.4.1 — Repository Management, CLI Modularization & Optimized Indexing
 - ✅ **Repository Management**: Added `knot repos` command to list all indexed repositories with entity/file counts and primary language detection.
 - ✅ **Optimized Initial Indexing**: The pipeline now detects full indexing runs and short-circuits stale data cleanup using a single bulk repository wipe, significantly speeding up first-time indexing on populated databases.
 - ✅ **CLI Modularization**: Refactored argument models and query logic into dedicated submodules for better maintainability.
 - ✅ **Enhanced E2E Infrastructure**: Added support for `KNOT_E2E_EXTERNAL_DB` to allow running test suites against a shared database. Introduced `run_all_e2e_fast.sh` for parallel-safe test execution.
 - ✅ **cargo fmt** clean | **cargo clippy** clean
---

## v1.4.0 — Major Refactor, Cleanup & Specialized Build System Parsers
 - ✅ **Specialized Build System Extraction**: Activated the dedicated Gradle (`.gradle`) and Jenkinsfile parsers. These now extract project identities, dependencies, plugins, and pipeline stages/steps with higher precision than the generic Groovy parser.
 - ✅ **Major Code Deduplication**: Consolidated redundant logic across the parser pipeline.
   - Unified `extract_type_references` across TypeScript, Java, and Kotlin.
   - Extracted shared string and AST utilities into `pipeline::parser::utils`.
   - Centralized repo-path and dependency-list resolution in `Config`.
 - ✅ **Enhanced Test Infrastructure**: Added comprehensive AST node finders and assertions to `test_utils.rs`, significantly reducing boilerplate in parser unit tests.
 - ✅ **Bug Fixes**: Repaired indentation-sensitive Python test fixtures that were failing due to malformed raw strings.
 - ✅ **cargo fmt** clean | **cargo clippy** clean | **760 unit tests** passing
---

## v1.3.13 — Rust Macro Call Resolution & Test Context Tracking
 - ✅ **Fixed AST Blind Spot (Macro Calls)**: The AST extractor now descends into `token_tree` nodes to recover function calls wrapped in macros (e.g., `assert!(...)`, `vec![...]`, `println!(...)`). This rescues thousands of missing references across codebases and drastically improves `find_callers` accuracy for both test suites and production code.
 - ✅ **Test Context Tracking**: Added the `is_test_context` boolean flag to entities. The indexer now tracks `#[cfg(test)]` and `#[cfg_attr(test, ...)]` module boundaries, propagating this flag to Neo4j so MCP clients can visually distinguish test-driven references from production usages.
 - ✅ **Inline Module FQNs**: Entities declared inside inline modules (`mod tests { ... }`) now include the inline path in their FQN (e.g., `crate::module::tests::test_foo`). This stops name collisions between identical test functions defined in different files.
 - ✅ **1 New E2E Test Suite**: `run_rust_test_module_e2e.sh` validates FQN isolation, test flags, and macro-wrapped call resolutions end-to-end.
 - ✅ **cargo fmt** clean | **cargo clippy** clean (repaired 4 warnings) | **717 unit tests** passing
 - ✅ **12/12 E2E test suites pass**
---

## v1.3.12 — Rust Qualified-Call Resolution & Import/Use Relationship Capture
 - ✅ **Rust method FQN is now `Type::method`**: Methods inside `impl Foo { ... }`
   and `impl Bar for Foo { ... }` blocks are indexed with the qualified FQN
   `Foo::method` (e.g., `KnotMcpHandler::new`, `WidgetA::new`,
   `Logger::new`). Two structs sharing a `new` method can now be
   disambiguated; Strategy 2 of the call resolver (uppercase receiver) lands
   the `Calls` edge on the right `Type::method` target.
 - ✅ **Receiver preserved in `Type::method()` calls**: `KnotMcpHandler::new(...)`
   from a top-level function is now reported as a caller of
   `KnotMcpHandler::new`. Multi-segment paths like
   `crate::mcp_handler::KnotMcpHandler::new` correctly use the penultimate
   segment as receiver.
 - ✅ **`Self::method()` translated to enclosing class** and
   **`impl Trait for Type` self-type extraction**: The class context for
   methods uses the self-type (`Foo`), not the trait (`LogSink`). Generics in
   the impl head (`impl<T> Foo<T>`) are dropped, producing `Foo::method`
   regardless of generic parameters. `Self::helper` inside `impl Foo`
   resolves to `Foo::helper` via the local-call strategy.
 - ✅ **`find_references` returns `target_fqn`**: The CLI/MCP now displays
   `WidgetA::new` (or whatever the FQN is) instead of just `new` when there
   are homonymous targets. Improves disambiguation in `find_callers`
   output.
 - ✅ **Cross-language import capture** — every `use`/`import` statement
   produces explicit REFERENCES edges in the graph:
   - **Rust**: `use foo::{Bar, Baz}` (nested braces), `use foo::Bar as Baz`
     (emits `Bar`, not `Baz`), glob imports `use foo::*` (skipped).
   - **TypeScript/JavaScript**: `import { Foo } from './x'`, `import Foo as
     Bar`, destructured `require` (`const { Foo } = require('./m')`).
   - **Java**: `import com.example.Foo` (TypeReference), `import static
     Util.helper` (TypeReference + ValueReference). Wildcard imports skipped.
   - **Kotlin**: `import com.example.Foo` (TypeReference), aliased imports
     (`as Bar`) emit original name. Wildcard imports skipped.
 - ✅ **`knot explore` enhancement**: New "Imports / Referenced Types"
   section shows outgoing cross-file REFERENCES/CALLS/EXTENDS/IMPLEMENTS
   edges for any file.
 - ✅ **3 new E2E tests** in `run_rust_e2e.sh` covering qualified-call
   resolution, homonymous `new` disambiguation, and `impl Trait for Type`
   FQN correctness.
 - ✅ **18 new unit tests** for language import scenarios + **6 new unit
   tests** in `rust.rs` (scoped-call receiver extraction, `Self::method`
   translation, FQN re-computation) + **2 new unit tests** in `context.rs`
   (`impl_item` class context, `impl Trait for Type` self-type) + **2 new
   unit tests** in `resolve.rs` (qualified call homonym disambiguation,
   `Self::method` resolution).
 - ⚠️ **Breaking change**: Run `knot-indexer --clean` once after upgrading.
   Rust method FQNs are now stored as `Type::method` instead of bare
   `method`; existing entries in Neo4j are not auto-migrated.
 - ✅ **cargo fmt** clean | **cargo clippy** clean | **633 unit tests**
   passing | **11/11 E2E test suites pass**
---

## v1.3.11 — Cross-File Alias Resolution & Circular Require Fix
 - ✅ **JS/TS Cross-File Alias Extraction**: New extractor pass resolves `require()` aliases (CommonJS) and `import { X as Y }` aliases (ES Modules) across file boundaries. `module.exports = X` and `export default X` targets are tracked via default export metadata, enabling `find_callers` to trace through aliases to the original definition.
 - ✅ **Circular Require Busy-Loop Fix**: Indexing repositories with circular `require()` chains (e.g., `a.js` requires `b.js` which requires `a.js`) previously caused 100% CPU busy-loops in the reference resolution phase. Now detects cycles deterministically (picking the smallest UUID as canonical representative) and collapses the alias chain to a single hop, eliminating infinite loops.
 - ✅ **E2E Suite Port Contention Fix**: Suite cleanup (`docker compose down -v`) now runs before the failure bail-out path, preventing stale port 17687 from causing cascading failures in downstream test suites. Port pre-flight check in `run_all_e2e.sh` forces teardown of orphaned containers between suites.
 - ✅ **3 new fields** on `ParsedEntity`/`ResolutionEntity`: `alias_module_path`, `original_export_name`, `default_export` — persisted to Neo4j and wired through all db/test/benchmark layers.
 - ✅ **5 new unit tests** for alias cycle detection and resolution correctness + **4 new E2E tests** covering JS alias, TS alias, and circular require scenarios.
 - ✅ **cargo fmt** clean | **cargo clippy** clean | **604+ unit tests passing**
 - ✅ **11/11 E2E test suites pass**
---

## v1.3.10 — Prefix Name Match Boost & TypeScript Value/Emitter
 - ✅ **Fixed Subgraph Disconnection**: Automatically injects `CONTAINS` relationships in traversal paths when kind-filtering is active, ensuring class-to-class paths through methods are discovered.
 - ✅ **Fixed Edge Extraction Bug**: Replaced parameter binding for UUID lists with direct Cypher interpolation to bypass a driver-level serialization bug that caused missing edges (0 edges found).
 - ✅ **Constrained Relationship Output**: Constrains direct edges to the requested types, preventing internal structural edges from leaking into the result.
---

## v1.3.9 — Kotlin Enhancements & Lint
- **Feat(kotlin)**: Enum/interface classification and inheritance extraction (E2E + unit tests).
- **Chore(lint)**: Clippy fixes (`vec![]` over `Vec::new()` + push).
---

## v1.3.8 — Subgraph Connectivity & Edge Extraction Fixes
- **Fix(subgraph)**: `CONTAINS` relationships are injected into traversal paths when kind-filtering is active, keeping class-to-class paths connected.
- **Fix(graph)**: UUID list parameters are interpolated directly into Cypher to bypass a driver-level serialization bug that dropped edges.
---

## v1.3.7 — Kind-Aware Subgraph Traversal
 - ✅ **Kind-Aware Subgraph Traversal**: New `visible_kinds` parameter for `get_entity_subgraph`.
 - ✅ **Synthetic Edge Roll-up**: Automatically connects visible nodes through hidden intermediaries (e.g., methods/functions) when filtering by kind.
 - ✅ **Improved Graph Connectivity**: Prevents disconnected subgraphs when focusing on specific entity kinds.
---

## v1.3.6 — Java Indexing Enhancement
---

## v1.3.5 — E2E Stabilization
- **Test(e2e)**: Stabilized E2E tests (Qdrant eventual-consistency retry pattern).
---

## v1.3.4 — Indexer Ambiguity & E2E Resilience
- **Fix(indexer)**: Fixed indexer ambiguity handling.
- **Test(e2e)**: Improved E2E test resilience.
---

## v1.3.3 — Fix Custom CA Certs behind Proxy
 - ✅ **Fix Custom CA Certs behind Proxy**: Switched `fastembed` feature from `hf-hub` to `hf-hub-native-tls`. This ensures that model downloads respect `SSL_CERT_FILE` and the system's CA trust store by using OpenSSL/native-tls instead of the static Mozilla bundle (webpki-roots) bundled with rustls.
 - ✅ **Fixed `inject_custom_ca_certs`**: Removed incorrect setting of `SSL_CERT_DIR` to a file path, ensuring proper TLS initialization.
 - ✅ **cargo fmt** clean | **cargo clippy** clean | **548 unit tests** passing
 - ✅ **12/12 E2E test suites pass**
---

## v1.3.2 — Entity Subgraph Traversal
 - ✅ **Entity Subgraph Retrieval**: New `get_entity_subgraph` query method that traverses the entity graph starting from a root entity and returns all reachable nodes and edges within a configurable depth (1–5). Supports filtering by relationship type (`CALLS`, `EXTENDS`, `IMPLEMENTS`, etc.) and direction (`Outgoing`, `Incoming`, `Both`). Includes deduplication, truncation at configurable `max_nodes`, and edge extraction between collected nodes. Available via the library API (`QueryExt::get_entity_subgraph`) and `cli_tools::run_get_subgraph` wrapper.
 - ✅ **New Data Models**: `SubgraphNode`, `SubgraphEdge`, `SubgraphResult`, and `SubgraphDirection` enums exported from `knot::models`
 - ✅ **6 new Neo4j integration tests** for the subgraph functionality
 - ✅ **cargo fmt** clean | **cargo clippy** clean | **548 unit tests** passing
 - ✅ **12/12 E2E test suites pass**
---

## v1.3.1 — Housekeeping & Roadmap
- **Chore**: Removed the completed migration spec, updated the roadmap for v1.3.0, and gitignored `plan.md`. (Entity-subgraph feature notes are recorded under v1.3.2.)
---

## v1.3.0 — Consolidated `.knot/` Directory
---

## v1.2.8 — MCP Stdout Log Fix
 - ✅ **Bug Fix: MCP Server Logging to stdout**: Fixed `init_logging()` in `src/utils/mod.rs` — log output was written to stdout (default `tracing_subscriber::fmt` behavior), which corrupted MCP JSON-RPC communication over stdio transport since MCP clients read JSON from stdout. Added `.with_writer(std::io::stderr)` to redirect all tracing output to stderr, matching the existing `init_logging_for_cli()` function that already had this fix.
 - ✅ **cargo fmt** clean | **cargo clippy** clean | **548 unit tests** passing
 - ✅ **12/12 E2E test suites pass**: JS/TS/Java, Kotlin, Rust, Python, Build Systems, Config Files, K8s/Helm, Groovy, Cross-Language Ref, C/C++, Cross-Repo Dependencies
---

## v1.2.7 — Cargo Cross-Repo Dependency Fixes
 - ✅ **Bug Fix: Cargo Cross-Repo DEPENDS_ON Edges**: Fixed `match_dependency_to_repository` in `src/pipeline/ingest/resolve.rs` — the Cargo branch was checking for `"scope: compile"` in `dep_name`, but that text lives in `entity.signature` (not `entity.name`). Cargo dependency names are formatted as `"crate_name:version"` by the parser. The condition silently failed for all Cargo dependencies, preventing `DEPENDS_ON` edges from being created. Now correctly extracts the crate name by splitting on `:` and taking the first part.
 - ✅ **Bug Fix: Test Fixtures Overwriting Repository Identity**: Fixed `link_cross_repo_dependencies` in `src/pipeline/ingest/resolve.rs` — when a repository contains multiple `ProjectIdentity` entities (e.g., `Cargo.toml` at root + `tests/testing_files/sample_build.gradle` as a test fixture), `upsert_repository` was called for ALL of them. Since it uses `MERGE + SET`, the last identity processed would overwrite `build_system`, `group_id`, and `artifact_id` with test-fixture data. Now selects only the `ProjectIdentity` closest to the repository root (minimum directory depth), preventing test fixtures in subdirectories from corrupting the repository identity.
 - ✅ **E2E Test: Multi-ProjectIdentity Scenario**: Added test that creates a Cargo library crate with both `Cargo.toml` at root and a Gradle build file in `tests/fixtures/`, then verifies the `:Repository` node retains `build_system = "cargo"` and `DEPENDS_ON` edges are created correctly.
 - ✅ **E2E Test: Cargo Cross-Repo Dependency Linking**: Validated `DEPENDS_ON` edges are created for Cargo projects — library crate `rust-lib-a` indexed first, binary crate `rust-bin-b` depending on it indexed second, verified via `knot deps`, MCP `list_repo_dependencies`, and Neo4j Cypher queries.
---

## v1.2.6 — Optional Config Indexing & Bug Fixes
 - ✅ **Optional Config Indexing**: Added `--include-config-files` flag (disabled by default) to skip indexing generic configuration files (YAML, JSON, .properties) and Kubernetes/Helm manifests, improving performance and avoiding indexing secrets. Build-system files (`package.json`, `tsconfig.json`, `pom.xml`, `Cargo.toml`) remain always indexed.
 - ✅ **Bug Fixes**: Fixed `.env` loading to only respect knot's own config directory (`~/.config/knot/.env`) and ignore `.env` files in target repositories to prevent configuration hijacking.
---

## v1.2.5 — Cargo.toml, Config Files, Kubernetes + Helm, Cross-Repo Linking
 - ✅ **Phase 12A — Cargo.toml Parser**: Package metadata, dependencies (simple/table/git/path), features, workspace members via `toml = "0.8"`
 - ✅ **Phase 12B — Configuration Files**: YAML (.yml/.yaml), JSON (.json), Java Properties (.properties) with recursive walk, depth limit 10, leaf-key granularity, lock file exclusions, 500KB file size limit. package.json special handling: npm deps as BuildDependency, scripts as ConfigProperty, ProjectIdentity emission
 - ✅ **Phase 12C — Kubernetes + Helm**: 10 new EntityKind variants (K8sDeployment, K8sService, K8sConfigMap, K8sSecret, K8sIngress, K8sNamespace, K8sResource, HelmChart, HelmValue, HelmTemplateVar). K8s manifest parsing with label/annotation/reference extraction, Helm Chart.yaml/values.yaml/templates support with {{ .Values.X }} variable tracking
 - ✅ **Phase 12D — Cross-Repo Dependency Linking**: Automatic inter-repository call resolution via `:Repository` graph model with `DEPENDS_ON` edges. `ProjectIdentity` marker entity from build files (Maven GAV, Cargo package, npm name). `knot deps` CLI subcommand + `list_repo_dependencies` MCP tool for dependency graph visualization. Retroactive linking for out-of-order indexing
 - ✅ **74+ new unit tests** across 6 parser modules + cross-repo integration tests
 - ✅ **11/11 E2E test suites pass**: JS/TS/Java, Kotlin, Rust, Python, Build Systems (extended), Config Files, K8s/Helm, Groovy, Cross-Language Ref, C/C++, Cross-Repo Dependencies
 - ✅ **cargo fmt** clean | **cargo clippy** clean | **520+ unit tests** passing
---

## v1.2.0 — Config/K8s E2E & Phase 12 Prep
- **Test(e2e)**: Config Files and K8s/Helm E2E suites with fixtures, added to CI; Kotlin companion-object tests moved to `explore_file`.
- **Docs**: Added the unified Phase 12 plan document.
---

## v1.1.0 — Performance Optimization
 - ✅ **Neo4j UNWIND Batching** (Phase 1-2): Replaced N individual `MERGE` queries with single `UNWIND $entities` batch queries — 10-50x speedup on entity/relationship writes
 - ✅ **Bounded Channels** (Phase 3): Parse/embed/res channels bounded with backpressure — peak memory <400MB (was 500MB unbounded)
 - ✅ **Concurrent Ingestion** (Phase 4): JoinSet + Semaphore for parallel Neo4j/Qdrant writes — 2-3x ingestion throughput
 - ✅ **Rayon Thread Pool Config** (Phase 5): Configurable `KNOT_RAYON_THREADS` env var (default N-1 cores)
 - ✅ **Parallel Relationship Resolution** (Phase 6): `par_iter_mut()` for O(N/num_cpus) resolution
 - ✅ **Three-Level Benchmarking Framework** (Section 9):
   - Criterion unit benchmarks: `pipeline_bench`, `graph_upsert_bench`, `channel_backpressure_bench`
   - E2E benchmark script: `tests/benchmark_e2e.sh` with metrics capture
   - CI regression tracking: `scripts/compare_perf_metrics.sh` + `test-performance` job
 - ✅ **Memory targets**: ~300-400MB peak (well below 2GB nice-to-have, far from 5GB hard limit)
 - ✅ **Criterion benchmarks** at `benches/` | **Baseline metrics** at `.perf_metrics/baseline.json`
 - ✅ **cargo fmt** clean | **cargo clippy** clean | **521 unit tests** passing
---

## v1.0.0 — C/C++ Support
 - ✅ Support `.c`, `.cpp`, `.cc`, `.cxx`, `.h`, `.hpp`, `.hh`, `.hxx` files via tree-sitter-c and tree-sitter-cpp
 - ✅ Intelligent auto-detection of `.h` files to parse them as C++ if they contain classes, namespaces, or templates
 - ✅ Namespace-aware FQN resolution (`Engine::MyClass::start`)
 - ✅ Class, struct, function, and method extraction with full signatures
 - ✅ Macro definition and usage tracking (uppercase identifier heuristic)
 - ✅ Type reference tracking (declarations, `new` expressions, qualified types)
 - ✅ Call graph analysis including method calls, field access (`obj->method()`), and scope resolution (`std::vector::size()`)
 - ✅ 3 unit tests for C++ entity and reference extraction
 - ✅ 4 end-to-end integration tests covering FQN, call graphs, macro usage, and type references
---

## v0.11.0 — C/C++ Language Support (Phase 11)
 - ✅ C/C++ indexing via tree-sitter-c and tree-sitter-cpp (`.c`, `.h`, `.cpp`, `.hpp`, `.cc`, `.cxx`, `.hh`, `.hxx`)
 - ✅ New entity kinds: `CppClass`, `CStruct`, `CppMethod`, `CFunction`, `CppNamespace`, `MacroDefinition`
 - ✅ Namespace-aware FQNs (`Engine::MyClass::start`)
 - ✅ Reference tracking: direct calls, `obj.bar()` / `ptr->baz()`, scope resolution (`std::vector::size()`), type references and macro usage (uppercase heuristic)
 - ✅ 3 unit tests and 4 E2E tests (`tests/run_cpp_e2e.sh`); `run_all_e2e.sh` master script; CI runs the C/C++ and cross-language suites
 - ✅ **Fix(clippy)**: collapse `collapsible_match` in `find_method_body_end`
---

## v0.10.3 — Groovy Private Methods, Nested Closures & UUID Collision Fix
 - ✅ **UUID Collision Fix**: `ParsedEntity` identity now includes `start_line`
 - ✅ **Multi-line Method Extraction**: `try_extract_typed_method_multiline` handles closure default params
 - ✅ **Innermost Assignment**: method calls in nested closures go to the innermost method
 - ✅ **10 E2E test cases**: typed/`def`/no-paren callers, multi-line closures, innermost assignment
 - ✅ **441 unit tests | clippy clean | fmt applied**
---

## v0.10.2 — Groovy Parsing Fixes
- **Fix(groovy)**: No-paren call detection, entity deduplication, and reference-intent merging.
---

## v0.10.1 — Groovy Language Support (Phase 10)
- **Feat(parser)**: Full Groovy language support with ad-hoc reference extraction and a dedicated E2E suite.
---

## v0.10.0 — Build Systems & CI/CD Support
 - ✅ **Build Systems Support (Phase 9)**: Maven `pom.xml` (dependencies + plugins via roxmltree), Gradle `build.gradle` (deps + plugins + tasks), and Jenkinsfile pipeline (stages + steps) extraction
 - ✅ **22 unit tests + 8 E2E tests** (Maven search, pom.xml explore, Gradle dep/task search, Jenkins stage/step search)
 - ✅ **BuildDependency, BuildPlugin, BuildTask, PipelineStage, PipelineStep entity kinds** with explore_file formatting
---

## v0.9.3 — Python Search Stability & CI Fixes
 - ✅ Fixed CLI `explore` & `search` queries that queried the default collection instead of test collection by appending `-r "$REPO_NAME"`
 - ✅ Python CLI search bug handled; resolved `knot search` queries failing in specific collection bounds
 - ✅ Replaced unreliable `nc -z` network checks with Neo4j-specific Docker health checks (`docker inspect`)
 - ✅ 426 unit tests | 23 Python E2E | 22 Rust E2E | 10 Kotlin E2E
---

## v0.9.2 — Python Resolution Fixes
- **Fix(python)**: `self.method()` resolution and inherited-method resolution; CI fixes.
---

## v0.9.1 — Python References (Phases 3-6)
- **Feat(parser)**: Python calls, imports, inheritance, decorators, and type hints.
---

## v0.9.0 — Python Extraction (Phase 2)
- **Feat(parser)**: Python class, function, method, async, and lambda extraction.
---

## v0.8.12 — Python Support (Phase 1)
- **Feat(parser)**: Python (Phase 1) via `tree-sitter-python` — entity kinds, pipeline wiring, and CI E2E coverage.
---

## v0.8.11 — Rust Support
 - ✅ Support `.rs` files with tree-sitter-rust parser
 - ✅ Struct, enum, union, trait, and impl block extraction
 - ✅ Function, method, macro definition and invocation tracking
 - ✅ Type alias, constant, static, and module extraction with signatures
 - ✅ Docstring extraction for all Rust entity types
 - ✅ O(N) nested macro traversal optimization for large Rust codebases
 - ✅ 17 unit tests for Rust entity and reference extraction
 - ✅ 22 end-to-end integration tests covering all Rust language constructs
---

## v0.8.10 — CLI UX & Corporate Network Support
 - ✅ **Human-friendly output formatting**: Colorized table output as default with per-entity-kind ANSI colors
 - ✅ **Interactive result navigation**: Pager support via `less -R -e` with auto-exit at end of content
 - ✅ **Configurable output formats**: `--output` flag supports `table` (default), `json`, and `markdown`
 - ✅ **Custom CA Certificates**: `--custom-ca-certs` / `KNOT_CUSTOM_CA_CERTS` for corporate SSL-inspecting proxies
 - ✅ **O(N) Macro Traversal Optimization** (v0.8.11): Substring skipping for deeply nested `token_tree` nodes
---

## v0.8.7 — Enhanced Rust Type Reference Detection in Macros
 - ✅ **Macro Type Reference Extraction**: Type references inside macro invocations (`vec![]`, `println!()`, `assert!()`, `format!()`, etc.) are now correctly captured
 - ✅ **Intelligent String Filtering**: Filters out false positives from string literals using quote-counting heuristics
 - ✅ **Comprehensive Edge Case Handling**: Validates identifiers, handles nested macros, supports `macro_rules!` definitions
 - ✅ **Improved Accuracy**: EntityKind references increased by +95.7% (46→90 references), now captures test function usage
 - ✅ **Enhanced Test Coverage**: Added 4 new tests for token_tree extraction covering various macro types and edge cases
---

## v0.8.6 — Rust Type Aliases, Constants, and Docstrings
 - ✅ **Rust Type Alias Extraction**: Extracts type alias declarations with full signature (e.g., `type Callback = fn(u32) -> u32`)
 - ✅ **Rust Constant/Static Extraction**: Captures `const` and `static mut` declarations with type signatures
 - ✅ **Rust Docstring Support**: Full doc comment extraction for Rust entities (handles nested `doc_comment` nodes in tree-sitter-rust)
 - ✅ **Rich Vector Embeddings**: Type signatures and documentation are now included in embeddings for better semantic search
 - ✅ **Improved Search Ranking**: Rust entities like `Callback` now rank in top 5 search results when querying by name
---

## v0.8.5 — Rust Module Refactoring & Clippy Fixes
 - ✅ **Rust Module Refactoring**: Extracted Rust parsing logic into dedicated `src/pipeline/parser/languages/rust.rs` for better maintainability and mirroring existing language module architecture.
 - ✅ **Clippy Compliance**: Fixed unused import (`uuid::Uuid`) and unnecessary `mut` warning in Rust module tests.
 - ✅ **Rust Support Complete**: Phase 8 implementation fully integrated with 17 unit tests and 22 E2E test cases passing.
---

## v0.8.4 — Agent-Skills Documentation Installer & Lightweight Clients
 - ✅ **Dry-Run Mode**: MCP server can run in offline mode for quality checks on deployment platforms.
 - ✅ **Platform-Agnostic**: Removed all platform-specific references; compatible with any deployment platform.
 - ✅ **Enhanced Reliability**: Graceful handling of missing database connections for validation scenarios.
---

## v0.8.3 — MCP Dry-Run Mode for Deployment Quality Checks
- **Feat(mcp)**: Dry-run mode for running the MCP server in deployment-platform quality checks without live databases.
---

## v0.8.2 — Quality & Doc Refactor
 - ✅ **MCP Quality**: Enhanced tool descriptions for better agent discovery and usage safety.
 - ✅ **Token-Efficient Docs**: Modularized agent skill guide into `docs/agent-skills/` for on-demand loading.
 - ✅ **Rust Phase 1**: Infrastructure prepared for Rust 2024 integration.
 - ✅ **Rust Phase 2-5**: Complete Rust language support including entity extraction, macro tracking, and comprehensive E2E testing (v0.8.x).
---

## v0.8.1 — CLI UX & Docker Integration
 - ✅ **Silenced CLI Logs**: Default log level set to `error` for `knot` CLI (cleaner Markdown output).
 - ✅ **100% E2E Dual-Testing**: All 35 integration tests simultaneously verify both MCP and CLI.
 - ✅ **Docker CLI Support**: Official Docker image now includes the `knot` binary.
 - ✅ **Agent Guidance**: Enhanced `.knot-agent.md` with signature-based search warnings.

---

## v0.8.0
- **Feature(cli)**: New `knot` CLI sharing one core with the MCP server; every E2E test checks both front ends.

---

## v0.7.4
- **Feature(query)**: Signature-based lookups in `find_callers` and `find_references` (e.g. `registerUser(String`).

---

## v0.7.3
- **Feature(mcp)**: Clearer MCP tool output.
- **Feature(kotlin)**: Kotlin annotations are captured as decorators.

---

## v0.7.2
- **Chore**: Version bump and `cargo fmt` fixes.

---

## v0.7.1
- **Chore**: Fixed `collapsible_if` and `items_after_test_module` clippy warnings.

---

## v0.7.0
- **Feature(kotlin)**: Kotlin support (Phase 5) via `tree-sitter-kotlin-ng`.
- **Test**: Kotlin E2E suite.

---

## v0.6.6
- **Feature(web)**: More web ecosystem features.

---

## v0.6.5-patch1
- **Feature(web)**: Finished Phase 4 of the hybrid web ecosystem.

---

## v0.6.5
- **Feature(web)**: Hybrid web ecosystem (Phase 4): links between JavaScript, HTML and CSS (DOM ids, CSS classes, imports).

---

## v0.6.4
- **Feature(css)**: CSS and SCSS indexing (Phase 3): selectors and variables.

---

## v0.6.3
- **Feature(web)**: HTML/JSX support, indexing `id` and `className` attributes.
- **Chore**: Startup banner shows the release version.

---

## v0.6.2
- **Fixed(typescript)**: Decorator references are read from the parent `export_statement` node.

---

## v0.6.1
- **Chore**: Version bump.

---

## v0.6.0
- **Feature(javascript)**: JavaScript/Node.js support with entity deduplication.
- **Feature(typescript)**: Getter support.
- **Fixed(db)**: Neo4j persistence fixes.
- **Feature(cli)**: CLI improvements.

---

## v0.5.4
- **Perf(watch)**: Faster watch mode.

---

## v0.5.3
- **Fixed(watch)**: Clean mode is turned off after the first run in watch mode.
- **Test**: Unit tests for the runner and watch modules.

---

## v0.5.2
- **Feature(watch)**: Real-time watch mode (`--watch`).
- **Feature(cross-repo)**: Cross-repository dependency analysis (v0.5.1).
- **Feature(pipeline)**: Parallel streaming pipeline using MPSC channels and per-worker logs (v0.5.0).
- **Test**: Unit tests for the streaming pipeline, cross-repo analysis and watch mode.

---

## v0.4.3
- **Refactor(mcp)**: MCP tool execution split into modules.

---

## v0.4.2
- **Refactor(indexer)**: Indexer orchestration split into modules.

---

## v0.4.1
- **Refactor**: Parser, db, models and MCP tools split into modules; `parse.rs` became a `parser` submodule.

---

## v0.4.0
- **Feature(indexer)**: Incremental indexing with memory-efficient chunking.

---

## v0.3.5
- **Fixed(index)**: Orphaned reference intents are no longer duplicated.

---

## v0.3.4
- **Feature(parser)**: Better capture of orphaned reference intents.

---

## v0.3.3.1
- **Fixed(parser)**: `covered_ranges` indices line up with the entities vector in the fallback pass.

---

## v0.3.3
- **Feature(parser)**: A fallback pass captures orphaned reference intents.

---

## v0.3.2
- **Fixed(build)**: Missing `Cargo.lock` added.
- **CI**: Docker image publishing disabled.

---

## v0.3.1
- **Feature(jsx)**: Tracks JSX/React component usage (v0.3.0).
- **Fixed(parser)**: Missing files for the Tree-sitter JSX fix added.
- **Docs**: Multi-language roadmap.

---

## v0.2.6
- **Feature(resolve)**: Tracks enum and static member usage.
- **Fixed(parser)**: Fixed a Tree-sitter query syntax error and a type mismatch in `compute_fqn_and_context`.

---

## v0.2.5
- **Feature(graph)**: Typed relationships (`EXTENDS`, `IMPLEMENTS`, `REFERENCES`).

---

## v0.2.4
- **Fixed(typescript)**: TypeScript abstract classes and methods are supported.

---

## v0.2.3
- **Feature(typescript)**: CommonJS TypeScript (`.cts`) files are supported.
- **Docs**: AI agent auto-configuration and the knot-mcp tool priority directive.

---

## v0.2.2
- **Chore(dist)**: Dropped the `aarch64-unknown-linux-gnu` target because of cross-linker errors; renamed the workflows.

---

## v0.2.1
- **Chore**: Version bump.

---

## v0.2.0
- **Feature(release)**: Automated multi-platform releases with `cargo-dist`.
- **Perf(db)**: Qdrant payload index on `repo_name` (v0.1.3).
- **Feature**: Logical multi-repository isolation (v0.1.2).
- **Feature(parser)**: Constant and enum kinds, plus decorator extraction (v0.1.1).
