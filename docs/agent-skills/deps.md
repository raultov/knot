# Knot Deps: Repository Dependency Graph

**Command:** `knot deps <repo_name> [--depth <N>] [--reverse] [--output <format>]`

## Purpose

Traverse the `DEPENDS_ON` graph between indexed repositories. Knot auto-discovers
cross-repository dependencies from build-system files (Maven `pom.xml`, Gradle
`build.gradle` and `build.gradle.kts`, Cargo `Cargo.toml`, npm `package.json`,
etc.) and stores them as `:DEPENDS_ON` edges between `:Repository` nodes in
Neo4j.

`knot deps` answers:
- "Which repositories does this project depend on?"
- "Which projects depend on this library?" (with `--reverse`)
- "How deep does the dependency chain go?" (with `--depth`)

## Parameters

- **`<repo_name>`** (required): The repository to inspect. Must match a
  `:Repository.name` already present in the graph. Use `knot repos` to discover
  the available names.

- **`--depth <N>`**: Maximum depth for transitive traversal (default: 3, max: 10 — the bound is enforced; larger values are clamped to 10, values below 1 to 1).
  - `1` = direct dependencies only
  - `2` = direct + one level deeper
  - `3` = the default and the deepest level usually needed in practice
  - Maximum: 10 (enforced; larger values are clamped)
  - Applies to **both** directions: with `--reverse` it controls how many
    levels of dependents are followed (transitive impact analysis).

- **`--reverse`**: Show **reverse** dependencies — repositories that depend
  ON this one. Useful for "who depends on this shared library?" impact analysis.

- **`--output <format>`**: `table` (default), `json`, or `markdown`.

## Output Format

### Table (default)

```
# Dependencies of `my-app`

+-- auth-lib
|   +-- crypto-core
+-- billing-api
```

A transitive dependency is nested under the repository it comes through:
here `my-app` declares `auth-lib` and `billing-api`, and `crypto-core` comes
through `auth-lib`. A repository reached by several paths is listed once,
under its shortest one (`--depth 1` lists the direct dependencies only).

What only the tests, fixtures and examples of the repository depend on is not in
the tree. A line after it names those repositories:

```
Only its tests, fixtures and examples declare a build dependency on: `mock-kit`
```

### JSON

```json
[
  { "repo_name": "auth-lib", "depth": 1, "via": null },
  { "repo_name": "billing-api", "depth": 1, "via": null },
  { "repo_name": "crypto-core", "depth": 2, "via": "auth-lib" }
]
```

`depth` counts the hops from the queried repository; `via` names the
repository a transitive one is reached through (`null` for a direct one).
What only tests, fixtures and examples depend on is left out.

### Reverse with `--reverse`

```
# Repositories that depend on `auth-lib`

+-- my-app
+-- admin-portal
+-- mobile-app

Only the tests, fixtures and examples of these declare a build dependency on it: `playground`
```

## When to Use Deps

### 1. Onboarding to a Multi-Repository Workspace

When you join a project that has several repositories, start with `knot repos`
to see what is indexed, then `knot deps <name>` to understand the topology.

```bash
knot repos
# Found 4 repos: backend, frontend, shared-lib, mobile-app

knot deps backend --depth 2
# backend depends on: shared-lib, auth-service
# auth-service depends on: shared-lib
```

### 2. Breaking-Change Impact Analysis (Library Author)

Before making a breaking change to a shared library, find every consumer:

```bash
knot deps auth-lib --reverse
# my-app, admin-portal, mobile-app all depend on this
```

Then for each consumer, trace who calls a specific function of the library:

```bash
knot callers "TokenVerifier.verify" --repo my-app
```

### 3. Verifying Auto-Discovered Dependencies

After indexing a new repository, confirm that knot picked up the build-system
declarations:

```bash
# After running knot-indexer against /path/to/new-app
knot deps new-app
# Should list everything declared in pom.xml / build.gradle(.kts) / Cargo.toml
```

### 4. Diagnosing Circular Dependencies

If a transitive query shows a cycle (e.g. `A` depends on `B` and `B` depends on
`A`), the tool will still report the names. Investigate with `callers` and
`explore` to understand the coupling.

## Cross-Repository Call Resolution

`DEPENDS_ON` edges are not just informational — they enable **cross-repository
call resolution**. When no entity of the repositories in scope has the name
`knot callers` is given, knot looks it up in the repositories they depend on
(up to three levels away), and lists only the references made from the scope.

This means that if you have:

- `auth-lib` indexed (defines `TokenVerifier.verify()`)
- `my-app` indexed, with a `DEPENDS_ON` edge to `auth-lib`

Then `knot callers "TokenVerifier.verify" --repo my-app` shows the calls to
`TokenVerifier.verify()` made from `my-app`, with a note saying that a
dependency declares it. Name the method: `knot callers "TokenVerifier"` lists
who references the class itself, not the calls to its methods. To see the
callers in every consumer, search the library instead
(`--repo auth-lib`).

The calls made from the tests, fixtures and examples of `my-app` into what only
they depend on are resolved in the same way, and found from `my-app`. This goes
no further: what the fixtures of `auth-lib` depend on is not looked up for
`my-app`.

## Workflow Patterns

### Pattern: Library Author — Pre-Release Safety Check

```bash
# 1. Who consumes the library?
knot deps my-lib --reverse
# → my-app, billing-service, mobile-app

# 2. For each consumer, find the most-called entry points
knot callers "my_lib_init" --repo my-app
knot callers "my_lib_init" --repo billing-service

# 3. If the change is breaking, coordinate with each consumer team
```

### Pattern: New Hire — Map the Workspace

```bash
# 1. List everything
knot repos

# 2. Pick a starting point and see what it depends on
knot deps backend --depth 2

# 3. Drill into a specific dependency
knot explore "src/auth/verifier.ts" --repo auth-lib
```

### Pattern: Build-System Refactor

```bash
# 1. Snapshot current dependency graph
knot deps monolith --depth 3 --output json > /tmp/deps-before.json

# 2. Refactor pom.xml / build.gradle(.kts) / Cargo.toml

# 3. Re-index
knot-indexer --repo-path /path/to/monolith

# 4. Compare graphs
knot deps monolith --depth 3 --output json > /tmp/deps-after.json
diff /tmp/deps-before.json /tmp/deps-after.json
```

## Limitations

- **Only indexed repositories appear**: A dependency declared in `pom.xml` but
  not yet indexed will not show up in `knot deps`. The corresponding
  `:Repository` node is created only when you run `knot-indexer` against that
  path. Use `knot repos` to see what is currently indexed.
- **Build-system-driven**: Edge discovery comes from `pom.xml`,
  `build.gradle`, `build.gradle.kts`, `Cargo.toml`, and `package.json` — it
  does not crawl source code for `import` statements.
- **Bidirectional linking**: Indexing **either** side of the relationship
  creates the `DEPENDS_ON` edge. Index the consumer and it links to already
  indexed libraries; index a library *after* its consumer and the reverse
  sweep links every already-indexed consumer without re-indexing them. The
  edge appears on whichever run notices the match, also one with no file
  changed — no `--clean` required.
- **Renamed dependencies**: a dependency under another name than its own
  (`net = { package = "acme-net" }` in `Cargo.toml`, also when a workspace
  renames it for its members, `"kit": "npm:@acme/ui-kit@^1.0.0"` in
  `package.json`) links to the crate or the package it is really on. The alias
  is in its signature (`alias: net`).
- **Dependencies of some targets and optional ones** link as any other:
  `[target.'cfg(unix)'.dependencies]` in `Cargo.toml` (`target: cfg(unix)` in
  the signature) and `optionalDependencies` in `package.json`
  (`scope: optional`).
- **Maven expressions**: a coordinate may name the project
  (`${project.groupId}`, `${project.version}`, those of its `<parent>`
  included) or a property of the same `pom.xml`. One that only a parent POM
  declares is not read: the dependency keeps the expression as it is written
  and links to nothing.
- **Gradle version catalog**: `libs.nacos.client`, `libs.bundles.web` and
  `alias(libs.plugins.boot)` are what `gradle/libs.versions.toml` declares at
  the root of the build. A catalog of another name, or one that
  `settings.gradle` declares, is not read: a dependency named after it links to
  nothing.
- **The identity follows the manifest**: deleting, gitignoring or renaming a
  library's build manifest, or that of one of its modules, clears or changes
  that identity at its next run, and removes the `DEPENDS_ON` edges of the
  consumers that no longer declare anything it builds.
- **A dependency on a module links to its repository**: a repository is known by
  its root build manifest, but it builds every package that one of its manifests
  declares: Maven modules, Gradle subprojects, the packages of an npm or Cargo
  workspace, the NuGet packages of a solution. When several repositories build
  the same one, as a fork does, the dependency is on the consumer itself if it
  is one of them (no edge), then on the repository known by it, then on the one
  with its manifest nearest to the root, then on the first by name.
- **Fixtures, examples and private packages are no targets**: a manifest under a
  directory such as `test`, `fixtures`, `examples` or `demo`, or a nested
  `package.json` with `"private": true`, does not stand for the package it
  names, unless the repository is known by it.
- **Dependencies of fixtures and examples are told apart**: when only manifests
  under those directories declare a dependency, its edge is `FIXTURES_DEPEND_ON`
  instead of `DEPENDS_ON`: a line after the tree names it, and the JSON leaves it
  out. Another manifest declaring it makes it a dependency like any other. A
  repository with no other manifest is one of examples, and has their
  dependencies.
- **Helm chart dependencies are not linked**: no repository is identified by
  its chart, so a chart dependency resolves to nothing. This is a known
  limitation (candidate for a follow-up fix).

## Troubleshooting

### "No dependencies found" but `pom.xml` lists dependencies

**Cause:** The depended-on repository has not been indexed yet.

**Solutions:**
- Run `knot-indexer --repo-path /path/to/dependency` — the `DEPENDS_ON` edge
  is created by that run itself (the reverse sweep links every already
  indexed consumer)
- Verify with `knot repos` that both repositories are present

### `knot deps` reports declared dependencies but none indexed

When a repository declares build dependencies but none of them resolves to an
indexed repository, the output says so explicitly instead of a bare
"No dependencies found.":

```
`job-watch-ui` declares 35 build dependencies on other projects, but none of
them resolves to a repository indexed in knot.
...
Declared build dependencies (35):
  npm:@eslint/js:^9.39.5
  npm:@hookform/resolvers:^5.7.1
  ...
```

**Cause:** None of the declared dependency artifacts is an indexed
repository — entity extraction worked, linking correctly found nothing to
link.

**Solutions:**
- Check `knot repos` for what *is* indexed; the full declared list (as a
  reference to the identity names the consumers match on) is right there
- Index the dependency's own repository with
  `knot-indexer --repo-path <path>` — the edge is created by that run
- The `--output json` shape is unchanged (array of `{ "repo_name": ... }`);
  the explanation only appears in the human-readable output

Other empty-result explanations:

- `Repository \`X\` is not indexed.` — the queried name has no `:Repository`
  node; check the spelling against `knot repos`.
- `No dependencies found: \`X\` declares no build dependencies on other
  projects` — its manifests declare none, or only some on its own modules, or
  only those of its tests, fixtures and examples do.
- `Cannot determine dependents of \`X\`: the repository has no matchable build
  identity, nor has a module of it` — the reverse lookup cannot answer because
  no manifest gives a usable build-system identity (e.g.
  `build_system: "none"`); re-index it with a build manifest. This is never
  conflated with "nobody declares it".

### Declared dependency resolves, but no DEPENDS_ON edge yet

If a declared dependency **resolves** to an indexed repository but the edge
is missing, the output says so explicitly instead of claiming the dependency
is not indexed:

```
`job-watch` declares 24 build dependencies on other projects; 1 of them resolve
to a repository indexed in knot but have no DEPENDS_ON edge yet:
  cdp-browser-lite:0.3.4 -> cdp-browser-lite
The graph is stale: re-index either side to create the edge(s)
(`knot-indexer --repo-path <path>` on `job-watch` or on the
dependency's own repository).
```

The same distinction exists in reverse: if indexed repositories **declare**
the queried repository, or a module of it, but the edges are missing, they are
named with what they declare:

```
No DEPENDS_ON edges point at `cdp-browser-lite`, but 2 indexed repositories
declare it as a build dependency, or a module of it:
  chrome-control-mcp (declares `cdp-browser-lite:0.3`)
  job-watch (declares `cdp-browser-lite:0.3.4`)
The graph is stale: re-index either side to create the edge(s).
```

**Cause:** a stale graph — the consumer was indexed before the library
existed (or before its identity was matchable) and linking did not run since.
A declared artifact that resolves is never reported as "not indexed"; the
three outcomes (edge exists / resolves without edge / does not resolve) are
always reported separately.

### Repository name in `knot deps` does not match the directory

Knot uses the identity declared in the build manifest: the npm package `name`
field (including `@scope/name`, which is stored split as scope + package),
Maven's `<groupId>:<artifactId>` (with the groupId of the `<parent>` when the
project has none of its own), Gradle's `group` (the one the project sets, not
that of a task or a publication, else the one that `subprojects` or
`allprojects` sets in a build file above it, else the one in the
`gradle.properties` beside its build file, or at the root of the build) with
the directory of `build.gradle` or `build.gradle.kts` (at the repository root,
the `rootProject.name` of `settings.gradle` or `settings.gradle.kts`, else the
repository's directory), Cargo's `[package].name`, or MSBuild's `<PackageId>`.
A declared dependency is matched within its own ecosystem: a Maven or Gradle
one never links to a crate named like its group. The dashes-to-underscores
conversion applies to Rust crates picked up without a nearest-crate anchor
only — it does not apply to npm, Maven, or Gradle names. Use `knot repos` to
confirm the canonical name.

### Results look stale after a build-file change

Re-index the consumer repository:

```bash
knot-indexer --repo-path /path/to/consumer
```

The next `knot deps` will reflect the new build-system state.

## See Also

- `knot repos` — list every indexed repository and its status
- `knot search` — semantic + structural code search
- `knot callers` — reverse dependency lookup within and across repositories
- `knot explore` — file anatomy inspection
