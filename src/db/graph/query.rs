use anyhow::{Context, Result};
use neo4rs::query;

use super::{GraphDb, RepoDependency, RepoQueryExt};

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MatchTier {
    ExactFqn,
    FqnSuffix,
    ExactName,
    SignaturePrefix,
    /// Anchored prefix match on target entity name for queries under [`MIN_FUZZY_LEN`].
    NamePrefix,
    Fuzzy,
}

/// Lightweight projection of an Entity used as a root candidate.
///
/// Distinct from [`TargetRow`] (which lacks `signature`/`docstring`) because
/// the subgraph root is rendered in the response and surfaced through the
/// `root_resolution` disclosure — so the fields the consumer expects to see
/// must be present on the candidate row.
///
/// This is the canonical type; `models::RootCandidateLite` is an alias of it
/// so the wire payload and the db projection cannot drift apart.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct RootCandidate {
    pub uuid: String,
    pub name: String,
    pub fqn: Option<String>,
    pub kind: Option<String>,
    pub signature: Option<String>,
    pub docstring: Option<String>,
    pub file_path: Option<String>,
    pub start_line: Option<i64>,
}

impl MatchTier {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::ExactFqn => "exact_fqn",
            Self::FqnSuffix => "fqn_suffix",
            Self::ExactName => "exact_name",
            Self::SignaturePrefix => "signature_prefix",
            Self::NamePrefix => "name_prefix",
            Self::Fuzzy => "fuzzy",
        }
    }
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct TargetRow {
    pub uuid: String,
    pub name: String,
    pub fqn: String,
    pub kind: String,
    pub file_path: String,
    pub start_line: i64,
    /// Repository the resolved target belongs to (`""` when the node predates
    /// repo attribution). Makes `resolution.targets[]` self-labeling.
    pub repo_name: String,
    /// Declared signature, used to address one overload by its parameter
    /// list (issue #37). Absent for entities without one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub signature: Option<String>,
}

/// Minimum length of the query string for Fuzzy match to be enabled.
/// This prevents very short queries from matching almost everything.
pub const MIN_FUZZY_LEN: usize = 4;

/// Default maximum number of targets to return before truncating.
/// Keeps the performance reasonable and prevents huge outputs.
pub const DEFAULT_MAX_TARGETS: usize = 25;

/// Hard ceiling for the number of targets a single resolution may return.
/// Callers may raise the cap up to this value (MCP `max_targets` /
/// CLI `--max-targets`) but never beyond it.
pub const MAX_TARGETS_CEILING: usize = 500;

pub fn target_resolution_tiers(name: &str) -> Vec<(MatchTier, &'static str)> {
    let mut tiers = Vec::new();

    // A bare name equal to a bare FQN is indistinguishable from a name match;
    // gating on separators keeps intent explicit and lets name homonyms
    // (class vs module-level function) surface via ExactName.
    // This mirrors the FqnSuffix gating.
    if name.contains('.') || name.contains("::") {
        tiers.push((MatchTier::ExactFqn, "target.fqn = $name"));
        tiers.push((
            MatchTier::FqnSuffix,
            "target.fqn ENDS WITH '.' + $name OR target.fqn ENDS WITH '::' + $name",
        ));
    }

    // `Motor.startWithSpeed:`, `Motor.boost`, as Objective-C is written about.
    if name.contains('.') {
        tiers.push((
            MatchTier::ExactFqn,
            "target.kind STARTS WITH 'objc_' AND target.fqn = replace($name, '.', '::')",
        ));
    }

    tiers.push((MatchTier::ExactName, "target.name = $name"));

    if name.contains('(') {
        tiers.push((
            MatchTier::SignaturePrefix,
            "(target.name + COALESCE(target.signature, '')) STARTS WITH $name",
        ));
    }

    if name.len() >= MIN_FUZZY_LEN {
        tiers.push((
            MatchTier::Fuzzy,
            "toLower(target.fqn) CONTAINS $name_lower \
             OR toLower(target.name + COALESCE(target.signature, '')) CONTAINS $name_lower",
        ));
    } else if !name.is_empty() {
        // Below MIN_FUZZY_LEN, CONTAINS degenerates into matching unrelated
        // names (`use` is a substring of every `*STATUSES` constant), so the
        // short-query tier is an anchored prefix on the name only. The FQN is
        // deliberately excluded: Rust/Java FQNs start with the crate/package,
        // so an FQN prefix would match a whole repository. The empty-name
        // guard matters because `STARTS WITH ''` is true for every row.
        tiers.push((
            MatchTier::NamePrefix,
            "toLower(target.name) STARTS WITH $name_lower",
        ));
    }

    tiers
}

/// Root-preference rank for an entity kind (wire format, i.e. the snake_case
/// string stored in Neo4j — `SubgraphNode.kind` is read straight from the
/// `root.kind` property, and `EntityKind`'s wire form is its `Display` impl,
/// `src/models/entity.rs:148-265`). Lower ranks win.
///
/// Seed list lifted from `EntityKind::is_type_like` minus the
/// namespaces: a `csharp_namespace` named like a type must not outrank the
/// type. Namespaces are containers, ranked below callables.
pub fn root_kind_rank(kind: Option<&str>) -> u8 {
    let Some(kind) = kind else {
        return 4;
    };
    match kind {
        // --- rank 0: type declarations --------------------------------------
        // `class` / `interface` / `enum` (generic, language-agnostic Display forms)
        "class" | "interface" | "enum"
        // Kotlin
        | "kotlin_class" | "kotlin_interface" | "kotlin_object"
        | "kotlin_companion_object" | "kotlin_enum"
        // Rust
        | "rust_struct" | "rust_enum" | "rust_union" | "rust_trait"
        | "rust_type_alias"
        // Python
        | "python_class"
        // C / C++
        | "c_struct" | "cpp_class" | "objc_class" | "objc_protocol"
        | "objc_category"
        // Groovy
        | "groovy_class" | "groovy_interface" | "groovy_trait" | "groovy_enum"
        // C#
        | "csharp_class" | "csharp_interface" | "csharp_struct" | "csharp_record"
        | "csharp_enum" | "csharp_delegate" => 0,

        // --- rank 1: callables -----------------------------------------------
        "method" | "function"
        | "kotlin_function" | "kotlin_method"
        | "rust_function" | "rust_method" | "rust_macro_def"
        | "rust_impl"
        | "python_function" | "python_method"
        | "c_function" | "cpp_method" | "objc_method"
        | "csharp_method" | "csharp_constructor" | "csharp_local_function"
        | "csharp_operator" | "csharp_indexer"
        | "groovy_method" | "groovy_function"
        | "macro_definition"
        | "scss_function" | "scss_mixin"
        | "vcl_subroutine" | "vcl_builtin_sub"
        | "vcc_function" | "vcc_method" => 1,

        // --- rank 2: members / data ------------------------------------------
        "constant"
        | "kotlin_property"
        | "rust_constant" | "rust_static"
        | "python_constant"
        | "objc_property"
        | "csharp_property" | "csharp_field" | "csharp_constant" | "csharp_event"
        | "groovy_property"
        | "config_property"
        | "helm_value"
        | "css_variable"
        | "scss_variable" => 2,

        // --- rank 3: containers ----------------------------------------------
        "rust_module" | "python_module"
        | "cpp_namespace" | "csharp_namespace"
        | "markdown_document" | "markdown_section" => 3,

        // --- rank 4: everything else (build_, k8s_, HTML_, vtc_, project_identity, …)
        _ => 4,
    }
}

/// Order root candidates by `(root_kind_rank, file_path, start_line, uuid)`.
///
/// The trailing `(file_path, start_line, uuid)` tail is a total order —
/// required because neither `name` nor `fqn` is unique (`<module>` entities
/// share both; partial classes share both; etc.). Mirrors the tail of
/// `find_entities_by_name_prefix`.
///
/// `Option` fields default to a deterministic empty/`0` value so the sort
/// is total even when a row misses any of them.
pub fn rank_root_candidates(mut candidates: Vec<RootCandidate>) -> Vec<RootCandidate> {
    candidates.sort_by(|a, b| {
        let ra = root_kind_rank(a.kind.as_deref());
        let rb = root_kind_rank(b.kind.as_deref());
        ra.cmp(&rb)
            .then_with(|| a.file_path.cmp(&b.file_path))
            .then_with(|| a.start_line.cmp(&b.start_line))
            .then_with(|| a.uuid.cmp(&b.uuid))
    });
    candidates
}

/// Relationship types the `find_references` buckets cover in a single
/// round-trip, via `type(r)` in the projection.
///
/// Produced-and-consumed edges only: `CONTAINS` (containment, not use) and
/// `DEPENDS_ON` and `FIXTURES_DEPEND_ON` (repository level, served by `knot
/// deps`) are deliberately absent, and `GENERIC_BOUND` is never built by the
/// pipeline.
pub fn find_references_rel_labels() -> &'static str {
    "CALLS|EXTENDS|IMPLEMENTS|REFERENCES|MACRO_CALLS|REFERENCES_DOM|USES_CSS_CLASS\
     |IMPORTS_SCRIPT|IMPORTS_STYLESHEET|USES_BACKEND|USES_PROBE|USES_ACL\
     |INCLUDES|IMPORTS_VMOD|DECLARED_UNUSED|ROUTES_TO"
}

pub fn relationship_query(rel_labels: &str, repo_scoped: bool) -> String {
    let repo_filter = if repo_scoped {
        "WHERE target.repo_name IN $repo_names AND target.uuid IN $target_uuids"
    } else {
        "WHERE target.uuid IN $target_uuids"
    };

    format!(
        "MATCH (entity:Entity)-[r:{rel_labels}]->(target:Entity)
         {repo_filter}
         RETURN type(r) AS rel_type,
                entity.name, entity.kind, entity.file_path, entity.start_line, entity.signature,
                entity.repo_name AS repo_name,
                coalesce(entity.is_test_context, false) AS is_test_context,
                target.name AS target_name, target.fqn AS target_fqn,
                target.file_path AS target_file_path,
                target.start_line AS target_start_line, target.signature AS target_signature,
                target.repo_name AS target_repo_name
         ORDER BY target.fqn, entity.file_path, entity.start_line"
    )
}

/// Cipher for the `overridden_by` bucket: implementations/overrides declared
/// in subtypes of the resolved targets.
pub fn overridden_by_query(repo_scoped: bool) -> String {
    let repo_filter = if repo_scoped {
        "WHERE target.repo_name IN $repo_names AND target.uuid IN $target_uuids"
    } else {
        "WHERE target.uuid IN $target_uuids"
    };

    format!(
        "MATCH (entity:Entity)-[:OVERRIDES*1..]->(target:Entity)
         {repo_filter}
           AND entity.uuid <> target.uuid
         RETURN DISTINCT entity.name, entity.kind, entity.file_path, entity.start_line, entity.signature,
                entity.repo_name AS repo_name,
                coalesce(entity.is_test_context, false) AS is_test_context,
                target.name AS target_name, target.fqn AS target_fqn,
                target.file_path AS target_file_path,
                target.start_line AS target_start_line, target.signature AS target_signature,
                target.repo_name AS target_repo_name
         ORDER BY target.fqn, entity.file_path, entity.start_line"
    )
}

/// Cipher for the `overrides` bucket: the supertype methods the resolved
/// targets implement or override. The projection is mirrored (target ↔ entity)
/// so both buckets share `parse_reference_row` — including the repo aliases,
/// which are swapped for the same reason (`target.repo_name` labels the row's
/// *entity*, `entity.repo_name` labels the row's *target*).
pub fn overrides_query(repo_scoped: bool) -> String {
    let repo_filter = if repo_scoped {
        "WHERE entity.repo_name IN $repo_names AND entity.uuid IN $target_uuids"
    } else {
        "WHERE entity.uuid IN $target_uuids"
    };

    format!(
        "MATCH (entity:Entity)-[:OVERRIDES*1..]->(target:Entity)
         {repo_filter}
           AND entity.uuid <> target.uuid
         RETURN DISTINCT target.name AS `entity.name`, target.kind AS `entity.kind`,
                target.file_path AS `entity.file_path`, target.start_line AS `entity.start_line`,
                target.signature AS `entity.signature`,
                target.repo_name AS repo_name,
                coalesce(target.is_test_context, false) AS is_test_context,
                entity.name AS target_name, entity.fqn AS target_fqn,
                entity.file_path AS target_file_path,
                entity.start_line AS target_start_line, entity.signature AS target_signature,
                entity.repo_name AS target_repo_name
         ORDER BY entity.file_path, entity.start_line"
    )
}

/// Cipher for the `dispatched_calls` bucket: callers whose `CALLS` edge is
/// bound to a method related to a resolved target through `OVERRIDES`, in
/// either direction — calls bound to an override of the target (the target
/// is an interface/superclass method) and calls bound to a supertype method
/// the target overrides (dynamic dispatch can reach the target). Siblings are
/// excluded: both legs are directed. Rows carry the *bound* method as their
/// target so the reader sees which declaration the call statically names.
pub fn dispatched_calls_query(repo_scoped: bool) -> String {
    let repo_filter = if repo_scoped {
        "WHERE target.repo_name IN $repo_names AND target.uuid IN $target_uuids"
    } else {
        "WHERE target.uuid IN $target_uuids"
    };

    format!(
        "CALL {{
           MATCH (bound:Entity)-[:OVERRIDES*1..]->(target:Entity)
           {repo_filter}
           RETURN bound
           UNION
           MATCH (target:Entity)-[:OVERRIDES*1..]->(bound:Entity)
           {repo_filter}
           RETURN bound
         }}
         WITH bound WHERE NOT bound.uuid IN $target_uuids
         MATCH (entity:Entity)-[:CALLS]->(bound)
         RETURN DISTINCT entity.name, entity.kind, entity.file_path, entity.start_line, entity.signature,
                entity.repo_name AS repo_name,
                coalesce(entity.is_test_context, false) AS is_test_context,
                bound.name AS target_name, bound.fqn AS target_fqn,
                bound.file_path AS target_file_path,
                bound.start_line AS target_start_line, bound.signature AS target_signature,
                bound.repo_name AS target_repo_name
         ORDER BY target_fqn, entity.file_path, entity.start_line"
    )
}

/// Cipher for the `http_calls` bucket (issue #46): HTTP client calls linked
/// by `HTTP_CALLS` to a resolved endpoint, or to the endpoint routing to a
/// resolved handler. Rows carry the endpoint as their target.
pub fn http_calls_query(repo_scoped: bool) -> String {
    let repo_filter = if repo_scoped {
        "AND target.repo_name IN $repo_names"
    } else {
        ""
    };

    format!(
        "MATCH (entity:Entity)-[:HTTP_CALLS]->(target:Entity)
         OPTIONAL MATCH (target)-[:ROUTES_TO]->(handler:Entity)
         WITH entity, target, handler
         WHERE (target.uuid IN $target_uuids OR handler.uuid IN $target_uuids)
           {repo_filter}
         RETURN DISTINCT entity.name, entity.kind, entity.file_path, entity.start_line, entity.signature,
                entity.repo_name AS repo_name,
                coalesce(entity.is_test_context, false) AS is_test_context,
                target.name AS target_name, target.fqn AS target_fqn,
                target.file_path AS target_file_path,
                target.start_line AS target_start_line, target.signature AS target_signature,
                target.repo_name AS target_repo_name
         ORDER BY target_fqn, entity.file_path, entity.start_line"
    )
}

pub fn find_callers_query(repo_names: &[String]) -> String {
    if !repo_names.is_empty() {
        "MATCH (caller:Entity)-[:CALLS]->(callee:Entity)
         WHERE callee.repo_name IN $repo_names
           AND (callee.name = $name
            OR callee.fqn = $name)
         RETURN caller.name, caller.kind, caller.file_path, caller.start_line, caller.signature,
                caller.repo_name AS repo_name"
            .to_string()
    } else {
        "MATCH (caller:Entity)-[:CALLS]->(callee:Entity)
         WHERE callee.name = $name
            OR callee.fqn = $name
         RETURN caller.name, caller.kind, caller.file_path, caller.start_line, caller.signature,
                caller.repo_name AS repo_name"
            .to_string()
    }
}

pub fn get_file_entities_query(repo_names: &[String]) -> String {
    if repo_names.len() == 1 {
        "MATCH (e:Entity {file_path: $file_path, repo_name: $repo_name})
         RETURN e.name, e.kind, e.signature, e.docstring, e.start_line, e.decorators
         ORDER BY e.start_line"
            .to_string()
    } else if repo_names.len() > 1 {
        "MATCH (e:Entity)
         WHERE e.file_path = $file_path AND e.repo_name IN $repo_names
         RETURN e.name, e.kind, e.signature, e.docstring, e.start_line, e.decorators
         ORDER BY e.start_line"
            .to_string()
    } else {
        "MATCH (e:Entity {file_path: $file_path})
         RETURN e.name, e.kind, e.signature, e.docstring, e.start_line, e.decorators
         ORDER BY e.start_line"
            .to_string()
    }
}

pub fn get_file_outgoing_references_query(repo_names: &[String]) -> String {
    // The outgoing-reference edge set mirrors `find_references_rel_labels`
    // minus the file-level IMPORTS/INCLUDES/DECLARED_UNUSED edges, whose
    // targets are file containers rather than the definitions this section
    // lists (IMPORTS_SCRIPT/IMPORTS_STYLESHEET reach `explore` through
    // their own pipeline instead).
    if repo_names.len() == 1 {
        "MATCH (src:Entity {file_path: $file_path, repo_name: $repo_name})
              -[r:CALLS|EXTENDS|IMPLEMENTS|REFERENCES|MACRO_CALLS|REFERENCES_DOM|USES_CSS_CLASS|USES_BACKEND|USES_PROBE|USES_ACL]->
              (dst:Entity)
         WHERE dst.file_path <> $file_path OR NOT dst.repo_name IN $repo_names
         RETURN type(r) AS rel,
                dst.name AS name,
                dst.kind AS kind,
                dst.file_path AS file_path,
                dst.start_line AS line
         ORDER BY rel, name"
            .to_string()
    } else if repo_names.len() > 1 {
        "MATCH (src:Entity)
              -[r:CALLS|EXTENDS|IMPLEMENTS|REFERENCES|MACRO_CALLS|REFERENCES_DOM|USES_CSS_CLASS|USES_BACKEND|USES_PROBE|USES_ACL]->
              (dst:Entity)
         WHERE src.file_path = $file_path AND src.repo_name IN $repo_names
           AND (dst.file_path <> $file_path OR NOT dst.repo_name IN $repo_names)
         RETURN type(r) AS rel,
                dst.name AS name,
                dst.kind AS kind,
                dst.file_path AS file_path,
                dst.start_line AS line
         ORDER BY rel, name"
            .to_string()
    } else {
        "MATCH (src:Entity {file_path: $file_path})
              -[r:CALLS|EXTENDS|IMPLEMENTS|REFERENCES|MACRO_CALLS|REFERENCES_DOM|USES_CSS_CLASS|USES_BACKEND|USES_PROBE|USES_ACL]->
              (dst:Entity)
         WHERE dst.file_path <> $file_path
         RETURN type(r) AS rel,
                dst.name AS name,
                dst.kind AS kind,
                dst.file_path AS file_path,
                dst.start_line AS line
         ORDER BY rel, name"
            .to_string()
    }
}

/// Cipher for the read-only file listing used by the `list_files` CLI
/// subcommand and MCP tool: distinct repo-relative paths of the scoped
/// repositories with their entity counts, deterministically ordered.
/// `prefix` pre-narrows paths via Cypher's literal `STARTS WITH` (the
/// directory-boundary rule is applied per page by `path_matches` caller-side,
/// so `src/api` pre-fetches `src/api-notes.md` but discards it during paged
/// filtering). `None` (no prefix) lists every file of the scope.
pub fn list_files_query(repo_scoped: bool) -> String {
    let prefix_clause = "WHERE e.file_path STARTS WITH $prefix ";
    let repo_clause = if repo_scoped {
        "AND e.repo_name IN $repo_names "
    } else {
        ""
    };
    format!(
        "MATCH (e:Entity) \
         {prefix_clause}{repo_clause}\
         RETURN e.file_path AS file_path, e.repo_name AS repo_name, count(e) AS entity_count \
         ORDER BY e.repo_name, e.file_path \
         SKIP $skip \
         LIMIT $limit"
    )
}

/// HTTP endpoints (issue #33) with the handler each one routes to, ordered
/// by `(repo_name, name)`, those of one name by their place. `limit` bounds
/// the read.
pub fn list_endpoints_query(repo_scoped: bool) -> String {
    let repo_clause = if repo_scoped {
        "WHERE e.repo_name IN $repo_names "
    } else {
        ""
    };
    format!(
        "MATCH (e:Entity {{kind: 'http_endpoint'}}) \
         {repo_clause}\
         OPTIONAL MATCH (e)-[:ROUTES_TO]->(h:Entity) \
         RETURN e.repo_name AS repo_name, e.name AS name, e.file_path AS file_path, \
                e.start_line AS start_line, h.fqn AS handler_fqn \
         ORDER BY e.repo_name, e.name, e.file_path, e.start_line, e.uuid \
         LIMIT $limit"
    )
}

/// Cypher for the SUFFIX fallback of `explore_file` (§4 step 5 of
/// `docs/specs/relative_file_paths.md`). The suffix is bound as `$suffix`,
/// never written into the query: a path with a quote stays a path (issue
/// #71). A relative suffix matches on a `/` boundary (`bar/baz.rs` never
/// matches `foobar/baz.rs`) or as the whole stored path, since repo-root
/// files are stored without a leading slash; an absolute one keeps the plain
/// `ENDS WITH`. The files that are the path itself come first, so the limit
/// never leaves them out.
pub fn find_files_by_suffix_query(suffix: &str, repo_names: &[String]) -> String {
    let suffix_match = if suffix.starts_with('/') {
        "e.file_path ENDS WITH $suffix"
    } else {
        "(e.file_path ENDS WITH '/' + $suffix OR e.file_path = $suffix)"
    };
    let repo_filter = if repo_names.is_empty() {
        ""
    } else {
        " AND e.repo_name IN $repo_names"
    };
    format!(
        "MATCH (e:Entity) \
         WHERE {suffix_match}{repo_filter} \
         RETURN DISTINCT e.file_path AS file_path, e.repo_name AS repo_name \
         ORDER BY file_path <> $suffix, file_path, repo_name LIMIT 50"
    )
}

/// Cipher for the caller-recall bridge: the `(caller_uuid, target_uuid)`
/// pairs that CALL any of the given target UUIDs. Used by
/// `search_hybrid_context` to pull the callers of the strongest semantic
/// hits into the candidate pool and to count how many top roots each
/// caller touches — a shared caller of several roots is strong evidence of
/// the described behaviour's entry point (`login` calls both
/// `normalize_email` and `verify_credentials_or_fail`).
pub fn caller_links_query(repo_scoped: bool) -> String {
    let repo_filter = if repo_scoped {
        "AND caller.repo_name IN $repo_names"
    } else {
        ""
    };
    format!(
        "MATCH (caller:Entity)-[:CALLS]->(target:Entity)
         WHERE target.uuid IN $target_uuids {repo_filter}
         RETURN DISTINCT caller.uuid AS caller_uuid, target.uuid AS target_uuid
         ORDER BY caller_uuid, target_uuid
         LIMIT $limit"
    )
}

/// Per-entity row of the re-rank's root-set coverage annotation
/// ([`QueryExt::fetch_root_coverage`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RootCoverage {
    /// Entity the row annotates (the Qdrant↔Neo4j bridge key).
    pub uuid: String,
    /// Fully qualified name of the entity (`""` when the node predates FQN
    /// attribution). Absent from the Qdrant payload, so the search pipeline
    /// must fetch it here for the generic-name guard in `rank`.
    pub fqn: String,
    /// How many of the top semantic roots the entity calls directly.
    pub direct_roots: usize,
    /// How many top roots the entity reaches through exactly one helper
    /// (`(e)-[:CALLS]->(helper)-[:CALLS]->(root)`), *excluding* roots it
    /// already calls directly — transitive coverage never double counts.
    pub transitive_roots: usize,
    /// Total outgoing CALLS degree of the entity, independent of the root
    /// set. Consumed by `rank`'s neutral-kind behavior boost: a kind the
    /// taxonomy scores neutral (`constant`…) whose node orchestrates ≥ 2
    /// calls is behavior, not a bare constant.
    pub out_degree: usize,
}

/// Cipher for the re-rank's root-set coverage annotation. Both patterns are
/// anchored on the indexed `uuid` at *both* ends, so the expansion is driven
/// by `$pool_uuids`/`$root_uuids` (the caller caps both) rather than by the
/// graph's fan-out: depth is fixed at 2 hops and every `collect` is bounded
/// by the root set, never by the caller's in-degree.
pub fn root_coverage_query(repo_scoped: bool) -> String {
    let repo_filter = if repo_scoped {
        "AND e.repo_name IN $repo_names"
    } else {
        ""
    };
    format!(
        "MATCH (e:Entity)
         WHERE e.uuid IN $pool_uuids {repo_filter}
         OPTIONAL MATCH (e)-[:CALLS]->(d:Entity) WHERE d.uuid IN $root_uuids
         WITH e, collect(DISTINCT d.uuid) AS direct
         OPTIONAL MATCH (e)-[:CALLS]->(:Entity)-[:CALLS]->(t:Entity)
           WHERE t.uuid IN $root_uuids AND NOT t.uuid IN direct
         WITH e, direct, collect(DISTINCT t.uuid) AS indirect
         OPTIONAL MATCH (e)-[:CALLS]->(o:Entity)
         WITH e, direct, indirect, count(DISTINCT o) AS out_degree
         RETURN e.uuid AS uuid, e.fqn AS fqn,
                size(direct) AS direct_roots, size(indirect) AS transitive_roots,
                out_degree
         ORDER BY uuid
         LIMIT $limit"
    )
}

/// Cipher for the two-hop caller-recall bridge: callers of the callers of
/// `target_uuids` (entry points that reach a top semantic root through
/// exactly one helper). Anchored on `$target_uuids` at both ends so the
/// expansion is driven by the caller's seed cap, never by graph fan-out;
/// `caller.uuid IN $target_uuids` is excluded because one-hop callers are
/// already fetched by [`caller_links_query`].
pub fn caller_links_depth2_query(repo_scoped: bool) -> String {
    let repo_filter = if repo_scoped {
        "AND caller.repo_name IN $repo_names"
    } else {
        ""
    };
    format!(
        "MATCH (caller:Entity)-[:CALLS]->(helper:Entity)-[:CALLS]->(target:Entity)
         WHERE target.uuid IN $target_uuids
           AND NOT caller.uuid IN $target_uuids {repo_filter}
         RETURN DISTINCT caller.uuid AS caller_uuid, target.uuid AS target_uuid
         ORDER BY caller_uuid, target_uuid
         LIMIT $limit"
    )
}

/// Cipher for one tier of the reference-target resolution ladder used by
/// `resolve_reference_targets`. `predicate` is the post-`WHERE` match
/// expression produced by `target_resolution_tiers` (e.g.
/// `target.fqn = $name`); `repo_scoped` toggles the `repo_name IN` guard.
pub fn reference_target_query(predicate: &str, repo_scoped: bool) -> String {
    let repo_clause = if repo_scoped {
        "target.repo_name IN $repo_names AND "
    } else {
        ""
    };

    format!(
        "MATCH (target:Entity)
         WHERE {repo_clause}({predicate})
         RETURN target.uuid, target.name, target.fqn, target.kind, target.file_path,
                target.start_line, target.repo_name, target.signature
         ORDER BY target.fqn"
    )
}

/// `Foo.bar(int, int)` → `("Foo.bar", "int, int")`: a query ending in a
/// balanced parameter list addresses one overload (issue #37). `None` for a
/// plain name and for an unbalanced signature prefix (`create(User,boolean`).
pub fn split_overload_query(name: &str) -> Option<(&str, &str)> {
    let without_close = name.strip_suffix(')')?;
    let open = name.find('(')?;
    let base = name[..open].trim();
    if base.is_empty() {
        return None;
    }
    let params = &without_close[open + 1..];
    let mut depth = 0i32;
    for c in params.chars() {
        match c {
            '(' => depth += 1,
            ')' if depth == 0 => return None,
            ')' => depth -= 1,
            _ => {}
        }
    }
    (depth == 0).then_some((base, params))
}

/// The `targets` whose declared parameters the query's `params` address, and
/// the others. Among the overloads of one FQN, those matching `?` for `?`
/// win: `Max(int?)` and `Max(int)` each address their own (issue #180).
fn addressed_overloads(targets: Vec<TargetRow>, params: &str) -> (Vec<TargetRow>, Vec<TargetRow>) {
    use crate::pipeline::ingest::{AddressMatch, params_address};
    let mut matching = Vec::new();
    let mut others = Vec::new();
    for target in targets {
        match target
            .signature
            .as_deref()
            .and_then(|sig| params_address(params, sig, &target.name))
        {
            Some(address) => matching.push((address, target)),
            None => others.push(target),
        }
    }
    let exact: std::collections::HashSet<(String, String)> = matching
        .iter()
        .filter(|(address, _)| *address == AddressMatch::Exact)
        .map(|(_, target)| (target.repo_name.clone(), target.fqn.clone()))
        .collect();
    let matching = matching
        .into_iter()
        .filter(|(address, target)| {
            *address == AddressMatch::Exact
                || !exact.contains(&(target.repo_name.clone(), target.fqn.clone()))
        })
        .map(|(_, target)| target)
        .collect();
    (matching, others)
}

/// `@Transactional` → `Transactional`: a query written as a decorator or an
/// annotation names the decorator function or annotation type (issue #161).
/// Anything else, a lone `@` included, is kept as written.
pub fn strip_decorator_sigil(name: &str) -> &str {
    name.strip_prefix('@')
        .filter(|rest| rest.starts_with(|c: char| c.is_alphabetic() || c == '_'))
        .unwrap_or(name)
}

/// `r#type::parse` → `type::parse`: what a raw identifier of Rust names is
/// indexed without its prefix (issue #302), which no name of another language
/// starts with. A parameter list is kept, a signature being that of the source.
fn strip_raw_prefixes(name: &str) -> String {
    let (path, parameters) = name.split_at(name.find('(').unwrap_or(name.len()));
    let names = path
        .split("::")
        .map(|name| name.strip_prefix("r#").unwrap_or(name));
    names.collect::<Vec<_>>().join("::") + parameters
}

/// What a `Foo.bar(int, int)` query resolved to: the parameter list, and —
/// when no overload of `Foo.bar` takes it — the overloads that exist.
struct OverloadQuery {
    params: String,
    matched: bool,
    candidates: Vec<String>,
}

/// Outcome of resolving a subgraph root by name: the ranked winner, the
/// ladder tier that produced it, the un-truncated tier count, and every
/// candidate of the winning tier in rank order (already bounded by the
/// ladder's `LIMIT 25`) — so callers can build the `root_resolution`
/// disclosure without re-running the tier query.
pub(crate) struct ResolvedSubgraphRoot {
    pub winner: RootCandidate,
    pub tier: MatchTier,
    pub total_candidates: usize,
    /// All candidates of the winning tier, in rank order.
    pub ranked: Vec<RootCandidate>,
}

/// Outcome of the reference-target resolution ladder used by
/// [`GraphDbExt::find_references`].
///
/// `total` is the **pre-truncation** tier count: the tier Cypher carries no
/// `LIMIT` clause, so it is the real number of entities the queried name
/// resolved to. `targets` is capped at `max_targets` and is what relationship
/// buckets are built from — consumers must treat bucket counts as partial
/// whenever `truncated` is `true`.
///
/// `hidden_non_code` / `hidden_kinds` count the matched entities excluded by
/// the kind filter ([`crate::cli_tools::kinds::KindFilter`]) so the response
/// can disclose them instead of presenting a silently narrowed view.
pub(crate) struct ResolvedTargets {
    pub targets: Vec<TargetRow>,
    pub tier: MatchTier,
    pub truncated: bool,
    pub total: usize,
    pub hidden_non_code: usize,
    pub hidden_kinds: Vec<String>,
}

impl ResolvedTargets {
    /// Whether a target has the name queried: a substring or prefix match is
    /// only a suggestion.
    fn is_named(&self) -> bool {
        !self.targets.is_empty() && !matches!(self.tier, MatchTier::Fuzzy | MatchTier::NamePrefix)
    }
}

/// Leave in the buckets of `results` the rows whose `column` is one of
/// `repo_names`: `repo_name`, the repository a reference is made from, or
/// `target_repo_name`.
fn retain_rows_of(results: &mut serde_json::Value, column: &str, repo_names: &[String]) {
    let Some(buckets) = results.as_object_mut() else {
        return;
    };
    for rows in buckets
        .values_mut()
        .filter_map(serde_json::Value::as_array_mut)
    {
        rows.retain(|row| {
            row.get(column)
                .and_then(serde_json::Value::as_str)
                .is_some_and(|repo| repo_names.iter().any(|name| name == repo))
        });
    }
}

/// Fails for a list of allowed repositories beside a scope without names:
/// the queries of such a scope read the whole graph.
pub(crate) fn ensure_scope_is_named(
    repo_names: &[String],
    allowed_repos: Option<&[String]>,
) -> Result<()> {
    anyhow::ensure!(
        allowed_repos.is_none() || !repo_names.is_empty(),
        "allowed_repos needs a scope that names its repositories"
    );
    Ok(())
}

/// Leave in the buckets of `results` the references that
/// [`ReferenceOptions::allowed_repos`] allows beside the scope `repo_names`:
/// made from one of them, and bound to one of them, since a dispatched call
/// names another method than the target.
pub(crate) fn retain_allowed_rows(
    results: &mut serde_json::Value,
    repo_names: &[String],
    allowed_repos: Option<&[String]>,
) {
    let Some(allowed) = allowed_repos else {
        return;
    };
    let allowed = [repo_names, allowed].concat();
    retain_rows_of(results, "repo_name", &allowed);
    retain_rows_of(results, "target_repo_name", &allowed);
}

/// Cap a resolved target list, preserving the true pre-truncation total.
///
/// Mirrors `finalize_nodes` in `query_subgraph.rs`: the length must be
/// measured **before** `truncate`, otherwise downstream consumers report the
/// sample size as the total (the v1.10.0 truncation-reporting bug).
fn finalize_targets(
    targets: Vec<TargetRow>,
    tier: MatchTier,
    max_targets: usize,
) -> ResolvedTargets {
    let total = targets.len();
    let truncated = total > max_targets;
    let mut targets = targets;
    if truncated {
        targets.truncate(max_targets);
    }
    ResolvedTargets {
        targets,
        tier,
        truncated,
        total,
        hidden_non_code: 0,
        hidden_kinds: Vec::new(),
    }
}

/// Maximum number of declared overloads listed when a parameter list
/// matches none of them.
const OVERLOAD_CANDIDATES_CAP: usize = 10;

/// Maximum number of distinct hidden kinds named in the disclosure; the
/// full picture is always recoverable via `kinds=all`.
const HIDDEN_KINDS_DISCLOSURE_CAP: usize = 6;

/// Split resolved target rows into `(allowed, hidden)` under `filter`.
///
/// Free function so the partition contract is unit-testable without a
/// database: the ladder treats "every row hidden" the same as "no rows"
/// (it keeps walking tiers), and callers need the hidden side only for the
/// disclosure message.
fn partition_by_kind(
    rows: Vec<TargetRow>,
    filter: &crate::cli_tools::kinds::KindFilter,
) -> (Vec<TargetRow>, Vec<TargetRow>) {
    let mut allowed = Vec::new();
    let mut hidden = Vec::new();
    for row in rows {
        if filter.allows(&row.kind) {
            allowed.push(row);
        } else {
            hidden.push(row);
        }
    }
    (allowed, hidden)
}

/// Fold one tier's hidden rows into the accumulated disclosure state:
/// deduplicating by `uuid` (a row may match in several tiers) and keeping
/// the distinct kind list sorted and capped for rendering.
fn fold_hidden(
    hidden_rows: Vec<TargetRow>,
    hidden_uuids: &mut std::collections::HashSet<String>,
    hidden_kinds: &mut Vec<String>,
) -> usize {
    let mut newly_hidden = 0usize;
    for row in hidden_rows {
        if hidden_uuids.insert(row.uuid.clone()) {
            newly_hidden += 1;
        }
        if !hidden_kinds.contains(&row.kind) {
            hidden_kinds.push(row.kind.clone());
        }
    }
    hidden_kinds.sort();
    newly_hidden
}

/// What [`QueryExt::find_references_with`] resolves a name to, and answers.
#[derive(Debug, Clone, Copy, Default)]
pub struct ReferenceOptions<'a> {
    /// Raises the cap on the targets (default: [`DEFAULT_MAX_TARGETS`], hard
    /// ceiling: [`MAX_TARGETS_CEILING`]). `None` keeps the default: an
    /// explicit `Some(n)` is how callers opt in to the full impact set when
    /// the response reports a truncated target list.
    pub max_targets: Option<usize>,
    /// The entity kinds a target may have
    /// ([`crate::cli_tools::kinds::KindFilter`]): `None` keeps the default
    /// code-only scope (documentation/config/build metadata can never be
    /// presented as resolved targets), `all` disables filtering, and any
    /// other spec is an explicit alias/exact-kind list.
    pub kinds: Option<&'a str>,
    /// The repositories that may appear in the answer besides those of the
    /// scope; `None` allows every one the graph holds. It is for an embedder
    /// that must not answer from all of them, such as knot-server with those
    /// out of its registry. A reference made from another repository, or bound
    /// to one of its methods, is left out, and a name the scope does not
    /// declare is looked up only in the allowed dependencies, reached through
    /// no other. It applies before the targets are counted and cut, which a
    /// filter over the answer could not undo. The scope must name its
    /// repositories: that of every one is an error.
    pub allowed_repos: Option<&'a [String]>,
}

/// How many levels of dependencies the calls of a repository are resolved
/// through.
const DEPENDENCY_DEPTH: u32 = 3;

/// The repositories reached from `root` in at most `max_depth` of the `edges`,
/// those of fixtures being followed from `root` alone: what the fixtures of a
/// dependency depend on is nothing to its consumers (issue #311). With
/// `allowed`, only those it names, and only through those it names.
fn reachable_dependencies(
    root: &str,
    edges: &[RepoDependency],
    max_depth: u32,
    allowed: Option<&[String]>,
) -> std::collections::BTreeSet<String> {
    let mut reached = std::collections::BTreeSet::new();
    let mut level = vec![root];
    for _ in 0..max_depth {
        let mut next = Vec::new();
        for edge in edges {
            if level.contains(&edge.consumer.as_str())
                && (edge.consumer == root || !edge.by_fixtures)
                && edge.on != root
                && allowed.is_none_or(|names| names.contains(&edge.on))
                && reached.insert(edge.on.clone())
            {
                next.push(edge.on.as_str());
            }
        }
        level = next;
    }
    reached
}

impl GraphDb {
    /// The repositories whose entities the code of `repo_names` may name: those
    /// they depend on, themselves aside, within `allowed` when given
    /// ([`reachable_dependencies`]); none for the scope of every repository.
    pub(crate) async fn dependencies_of_scope(
        &self,
        repo_names: &[String],
        allowed: Option<&[String]>,
    ) -> Result<Vec<String>> {
        let edges = self
            .find_dependency_edges(repo_names, DEPENDENCY_DEPTH, false)
            .await?;
        let dependencies: std::collections::BTreeSet<String> = repo_names
            .iter()
            .flat_map(|root| reachable_dependencies(root, &edges, DEPENDENCY_DEPTH, allowed))
            .filter(|name| !repo_names.contains(name))
            .collect();
        Ok(dependencies.into_iter().collect())
    }

    /// Shared Cypher execution for both caller-bridge depths (`depth2`
    /// selects `caller_links_depth2_query` over `caller_links_query`).
    /// Inherent implementation helper behind [`QueryExt::find_caller_links`]
    /// and [`QueryExt::find_caller_links_depth2`]; not part of the trait.
    async fn find_caller_links_depth2_matching(
        &self,
        target_uuids: &[String],
        repo_names: &[String],
        limit: usize,
        depth2: bool,
    ) -> Result<Vec<(String, String)>> {
        if target_uuids.is_empty() {
            return Ok(Vec::new());
        }
        let query_str = if depth2 {
            caller_links_depth2_query(!repo_names.is_empty())
        } else {
            caller_links_query(!repo_names.is_empty())
        };
        let mut q = query(&query_str)
            .param("target_uuids", target_uuids.to_vec())
            .param("limit", limit as i64);
        if !repo_names.is_empty() {
            q = q.param("repo_names", repo_names.to_vec());
        }

        let mut rows = self
            .graph
            .execute(q)
            .await
            .context("Failed to query Neo4j for caller-recall bridge")?;

        let mut links = Vec::new();
        while let Ok(Some(row)) = rows.next().await {
            match (
                row.get::<String>("caller_uuid"),
                row.get::<String>("target_uuid"),
            ) {
                (Ok(caller), Ok(target)) => links.push((caller, target)),
                _ => continue,
            }
        }
        Ok(links)
    }

    /// [`Self::resolve_reference_targets`], plus overload addressing (issue
    /// #37): `Foo.bar(int, int)` resolves `Foo.bar` with the usual tiers and
    /// keeps the overloads whose declared parameters match. When none does,
    /// the full query walks the ladder as before (signature prefix, fuzzy);
    /// if that finds nothing either, the declared overloads are reported.
    async fn resolve_query_targets(
        &self,
        name: &str,
        repo_names: &[String],
        max_targets: usize,
        kind_filter: &crate::cli_tools::kinds::KindFilter,
    ) -> Result<(ResolvedTargets, Option<OverloadQuery>)> {
        let Some((base, params)) = split_overload_query(name) else {
            let resolved = self
                .resolve_reference_targets(name, repo_names, max_targets, kind_filter)
                .await?;
            return Ok((resolved, None));
        };
        let base_resolved = self
            .resolve_reference_targets(base, repo_names, MAX_TARGETS_CEILING, kind_filter)
            .await?;
        let (matching, others) = addressed_overloads(base_resolved.targets, params);
        let mut overload = OverloadQuery {
            params: format!("({})", params.trim()),
            matched: !matching.is_empty(),
            candidates: Vec::new(),
        };
        if overload.matched {
            let mut resolved = finalize_targets(matching, base_resolved.tier, max_targets);
            resolved.hidden_non_code = base_resolved.hidden_non_code;
            resolved.hidden_kinds = base_resolved.hidden_kinds;
            return Ok((resolved, Some(overload)));
        }

        let fallback = self
            .resolve_reference_targets(name, repo_names, max_targets, kind_filter)
            .await?;
        if !fallback.targets.is_empty() || others.is_empty() {
            return Ok((fallback, None));
        }
        overload.candidates = others
            .iter()
            .take(OVERLOAD_CANDIDATES_CAP)
            .map(|target| {
                let params = target
                    .signature
                    .as_deref()
                    .and_then(|sig| crate::pipeline::ingest::overload_params(sig, &target.name))
                    .unwrap_or_default();
                format!("{}{params}", target.fqn)
            })
            .collect();
        Ok((fallback, Some(overload)))
    }

    async fn resolve_reference_targets(
        &self,
        name: &str,
        repo_names: &[String],
        max_targets: usize,
        kind_filter: &crate::cli_tools::kinds::KindFilter,
    ) -> Result<ResolvedTargets> {
        let tiers = target_resolution_tiers(name);

        let repo_scoped = !repo_names.is_empty();

        // Hidden rows accumulate across tiers, deduplicated by uuid: a row
        // may match in ExactName and again in Fuzzy when an earlier tier
        // produced no *allowed* hits and the ladder kept walking.
        let mut hidden_uuids = std::collections::HashSet::new();
        let mut hidden_kinds: Vec<String> = Vec::new();
        let mut hidden_non_code = 0usize;

        for (tier, predicate) in tiers {
            let query_str = reference_target_query(predicate, repo_scoped);

            // `name_lower` is only consumed by the Fuzzy tier's predicate;
            // binding it on every tier keeps the call sites uniform (an
            // unused query parameter is harmless in neo4rs).
            let mut q = query(&query_str)
                .param("name", name)
                .param("name_lower", name.to_lowercase());
            if repo_scoped {
                q = q.param("repo_names", repo_names.to_vec());
            }

            let mut rows = self.graph.execute(q).await.context(format!(
                "Failed to resolve targets for tier {}",
                tier.as_str()
            ))?;

            let mut targets = Vec::new();
            while let Ok(Some(row)) = rows.next().await {
                let uuid = row.get::<String>("target.uuid").unwrap_or_default();
                let name = row.get::<String>("target.name").unwrap_or_default();
                let fqn = row.get::<String>("target.fqn").unwrap_or_default();
                let kind = row.get::<String>("target.kind").unwrap_or_default();
                let file_path = row.get::<String>("target.file_path").unwrap_or_default();
                let start_line = row.get::<i64>("target.start_line").unwrap_or(0);
                let repo_name = row.get::<String>("target.repo_name").unwrap_or_default();
                let signature = row.get::<String>("target.signature").ok();

                targets.push(TargetRow {
                    uuid,
                    name,
                    fqn,
                    kind,
                    file_path,
                    start_line,
                    repo_name,
                    signature,
                });
            }

            if targets.is_empty() {
                continue;
            }

            let (allowed, hidden) = partition_by_kind(targets, kind_filter);
            hidden_non_code += fold_hidden(hidden, &mut hidden_uuids, &mut hidden_kinds);

            if !allowed.is_empty() {
                let mut resolved = finalize_targets(allowed, tier, max_targets);
                resolved.hidden_non_code = hidden_non_code;
                hidden_kinds.truncate(HIDDEN_KINDS_DISCLOSURE_CAP);
                resolved.hidden_kinds = hidden_kinds;
                return Ok(resolved);
            }
            // Every hit of this tier was filtered out: keep walking the
            // ladder — an all-metadata tier must not shadow a code hit in
            // a later tier.
        }

        let default_tier = target_resolution_tiers(name)
            .last()
            .map(|(tier, _)| *tier)
            .unwrap_or(MatchTier::ExactName);
        Ok(ResolvedTargets {
            targets: Vec::new(),
            tier: default_tier,
            truncated: false,
            total: 0,
            hidden_non_code,
            hidden_kinds: {
                let mut kinds = hidden_kinds;
                kinds.truncate(HIDDEN_KINDS_DISCLOSURE_CAP);
                kinds
            },
        })
    }

    /// Resolve a user-supplied entity name to exactly one root candidate,
    /// walking the same tier ladder as `resolve_reference_targets` with early
    /// stop, then applying `rank_root_candidates` inside the winning tier.
    ///
    /// Returns `Some(...)` only when the ladder produced at least one hit.
    /// `total_candidates` is the **un-truncated** tier count (the ladder
    /// queries `LIMIT 25` for ranking fairness; the caller may surface this
    /// in the disclosure). `ranked` carries the winning tier's full candidate
    /// list from the same query that produced the winner, so callers never
    /// need to re-run the tier.
    pub(crate) async fn resolve_subgraph_root(
        &self,
        name: &str,
        repo_name: &str,
    ) -> Result<Option<ResolvedSubgraphRoot>> {
        let tiers = target_resolution_tiers(name);

        for (tier, predicate) in tiers {
            // Build a query per tier. The predicates are local-name aware
            // (e.g. `target.fqn = $name`) — they are reused verbatim from
            // `target_resolution_tiers(name)`.
            let query_str = format!(
                "MATCH (target:Entity)
                 WHERE target.repo_name = $repo_name AND ({predicate})
                 RETURN target.uuid, target.name, target.fqn, target.kind,
                        target.signature, target.docstring, target.file_path, target.start_line
                 ORDER BY target.fqn, target.file_path, target.start_line, target.uuid
                 LIMIT 25"
            );

            let q = query(&query_str)
                .param("name", name)
                // Unused by every tier except Fuzzy, whose predicate matches
                // on the lowercased form; binding it unconditionally keeps
                // this call site in lockstep with `resolve_reference_targets`.
                .param("name_lower", name.to_lowercase())
                .param("repo_name", repo_name);

            let mut rows = self.graph.execute(q).await.context(format!(
                "Failed to resolve subgraph root for tier {}",
                tier.as_str()
            ))?;

            let mut candidates = Vec::new();
            while let Ok(Some(row)) = rows.next().await {
                candidates.push(RootCandidate {
                    uuid: row.get::<String>("target.uuid").unwrap_or_default(),
                    name: row.get::<String>("target.name").unwrap_or_default(),
                    fqn: row.get::<String>("target.fqn").ok(),
                    kind: row.get::<String>("target.kind").ok(),
                    signature: row.get::<String>("target.signature").ok(),
                    docstring: row.get::<String>("target.docstring").ok(),
                    file_path: row.get::<String>("target.file_path").ok(),
                    start_line: row.get::<i64>("target.start_line").ok(),
                });
            }

            if !candidates.is_empty() {
                let total = candidates.len();
                let ranked = rank_root_candidates(candidates);
                // Safe: ranked is non-empty (candidates was non-empty above).
                let winner = ranked.first().cloned().expect("ranked non-empty");
                return Ok(Some(ResolvedSubgraphRoot {
                    winner,
                    tier,
                    total_candidates: total,
                    ranked,
                }));
            }
        }

        Ok(None)
    }

    /// Run one reference query and collect its rows.
    ///
    /// `label` only feeds the error context so a failure names the bucket that
    /// broke.
    async fn collect_reference_rows(
        &self,
        query_str: &str,
        target_uuids: &[String],
        repo_names: &[String],
        label: &str,
    ) -> Result<Vec<serde_json::Value>> {
        let mut q = query(query_str).param("target_uuids", target_uuids.to_vec());
        if !repo_names.is_empty() {
            q = q.param("repo_names", repo_names.to_vec());
        }

        let mut rows = self
            .graph
            .execute(q)
            .await
            .context(format!("Failed to query Neo4j for {label} relationships"))?;

        let mut collected = Vec::new();
        while let Ok(Some(row)) = rows.next().await {
            collected.push(parse_reference_row(row));
        }
        Ok(collected)
    }

    /// Run `q`, scoped to `repo_names` when any, and map every row with
    /// `to_json` into a JSON array. `what` only feeds the error context.
    async fn collect_json_rows(
        &self,
        mut q: neo4rs::Query,
        repo_names: &[String],
        what: &str,
        to_json: impl Fn(neo4rs::Row) -> serde_json::Value,
    ) -> Result<serde_json::Value> {
        if !repo_names.is_empty() {
            q = q.param("repo_names", repo_names.to_vec());
        }
        let mut rows = self
            .graph
            .execute(q)
            .await
            .context(format!("Failed to query Neo4j for {what}"))?;
        let mut results = Vec::new();
        while let Ok(Some(row)) = rows.next().await {
            results.push(to_json(row));
        }
        Ok(serde_json::json!(results))
    }
}

/// Extension trait for query and read operations.
#[expect(
    async_fn_in_trait,
    reason = "async trait method is required for the db interfaces"
)]
pub trait QueryExt {
    async fn get_entities_with_dependencies(
        &self,
        uuids: &[String],
        repo_names: &[String],
    ) -> Result<serde_json::Value>;
    async fn find_references(
        &self,
        entity_name: &str,
        repo_names: &[String],
        max_targets: usize,
        kinds: Option<&str>,
    ) -> Result<serde_json::Value>;
    /// [`QueryExt::find_references`] with every option.
    async fn find_references_with(
        &self,
        entity_name: &str,
        repo_names: &[String],
        options: ReferenceOptions<'_>,
    ) -> Result<serde_json::Value>;
    /// Reference buckets of already-resolved targets, keyed exactly like
    /// [`QueryExt::find_references`] minus its `resolution` block. Used when
    /// the caller already holds the entity UUIDs (search enrichment), so no
    /// name-based resolution can merge homonyms.
    async fn find_references_for_targets(
        &self,
        target_uuids: &[String],
        repo_names: &[String],
    ) -> Result<serde_json::Value>;
    async fn find_callers(
        &self,
        entity_name: &str,
        repo_names: &[String],
    ) -> Result<serde_json::Value>;
    async fn get_file_entities(
        &self,
        file_path: &str,
        repo_names: &[String],
    ) -> Result<serde_json::Value>;
    async fn find_entities_by_name_prefix(
        &self,
        prefix: &str,
        repo_names: &[String],
        files: &[String],
        limit: usize,
    ) -> Result<serde_json::Value>;
    async fn get_file_outgoing_references(
        &self,
        file_path: &str,
        repo_names: &[String],
    ) -> Result<serde_json::Value>;
    /// Suffix-based fallback used by `explore_file` (§4 of
    /// `docs/specs/relative_file_paths.md`): the distinct
    /// `(file_path, repo_name)` pairs whose stored path ends with `suffix`
    /// (see [`find_files_by_suffix_query`]).
    async fn find_files_by_suffix(
        &self,
        suffix: &str,
        repo_names: &[String],
    ) -> Result<serde_json::Value>;

    /// Read-only file listing (see [`list_files_query`]): distinct
    /// `(file_path, repo_name)` pairs with entity counts, ordered by
    /// `(repo_name, file_path)`. `prefix` is the normalized repo-relative
    /// directory prefix ("" = list everything); `skip` and `limit` control pagination.
    async fn list_files(
        &self,
        prefix: &str,
        repo_names: &[String],
        skip: usize,
        limit: usize,
    ) -> Result<serde_json::Value>;

    /// HTTP endpoints with their handlers (see [`list_endpoints_query`]),
    /// at most `limit` rows.
    async fn list_endpoints(
        &self,
        repo_names: &[String],
        limit: usize,
    ) -> Result<serde_json::Value>;

    /// Caller-recall bridge: `(caller_uuid, target_uuid)` CALL edges
    /// crossing any of `target_uuids`, scoped to `repo_names` (empty =
    /// all). `limit` caps the pair count. Used by `search_hybrid_context`
    /// to add the callers of its top semantic hits to the candidate pool
    /// and to weight callers by how many top roots they touch.
    async fn find_caller_links(
        &self,
        target_uuids: &[String],
        repo_names: &[String],
        limit: usize,
    ) -> Result<Vec<(String, String)>>;

    /// Two-hop variant of [`find_caller_links`]: callers of the callers of
    /// `target_uuids` (`(caller)-[:CALLS]->(helper)-[:CALLS]->(target)`).
    /// Recalls entry points that reach a top semantic root through exactly
    /// one helper when no direct caller was seeded; `limit` caps the pair
    /// count the same way.
    async fn find_caller_links_depth2(
        &self,
        target_uuids: &[String],
        repo_names: &[String],
        limit: usize,
    ) -> Result<Vec<(String, String)>>;

    /// Root-set coverage annotation for the `search_hybrid_context` re-rank:
    /// for each pool UUID, its FQN plus how many of the top semantic roots it
    /// calls directly (`(e)-[:CALLS]->(root)`) and through exactly one helper
    /// (`(e)-[:CALLS]->(helper)-[:CALLS]->(root)`, excluding direct ones).
    /// `limit` caps the returned row count. One bounded round trip replaces
    /// both the per-row FQN lookup and the old bridge-side caller counting.
    async fn fetch_root_coverage(
        &self,
        pool_uuids: &[String],
        root_uuids: &[String],
        repo_names: &[String],
        limit: usize,
    ) -> Result<Vec<RootCoverage>>;
}

impl QueryExt for GraphDb {
    /// Fetch entities by UUIDs along with their dependencies (outgoing CALLS relationships).
    async fn get_entities_with_dependencies(
        &self,
        uuids: &[String],
        repo_names: &[String],
    ) -> Result<serde_json::Value> {
        if uuids.is_empty() {
            return Ok(serde_json::json!([]));
        }

        let mut results = Vec::new();

        let repo_clause = if !repo_names.is_empty() {
            " AND m.repo_name IN $repo_names"
        } else {
            ""
        };
        let query_str = format!(
            "MATCH (m:Entity) WHERE m.uuid = $uuid{repo_clause}
             OPTIONAL MATCH (m)-[:CALLS]->(dep:Entity)
             RETURN m.name, m.kind, m.fqn, m.signature, m.docstring, m.file_path,
                    m.start_line, m.repo_name AS repo_name,
                    collect(DISTINCT coalesce(dep.fqn, dep.name)) as dependencies"
        );

        for uuid in uuids {
            let mut q = query(&query_str).param("uuid", uuid.as_str());
            if !repo_names.is_empty() {
                q = q.param("repo_names", repo_names.to_vec());
            }

            let mut row = self
                .graph
                .execute(q)
                .await
                .context("Failed to query Neo4j for entity dependencies")?;

            if let Ok(Some(row_data)) = row.next().await {
                let name = row_data.get::<String>("m.name").ok();
                let kind = row_data.get::<String>("m.kind").ok();
                let fqn = row_data.get::<String>("m.fqn").ok();
                let signature = row_data.get::<String>("m.signature").ok();
                let docstring = row_data.get::<String>("m.docstring").ok();
                let file_path = row_data.get::<String>("m.file_path").ok();
                let start_line = row_data.get::<i64>("m.start_line").ok();
                let repo_name = row_data.get::<String>("repo_name").ok();
                let dependencies = qualified_callee_labels(
                    &row_data
                        .get::<Vec<String>>("dependencies")
                        .unwrap_or_default(),
                );

                let entity_json = serde_json::json!({
                    "uuid": uuid,
                    "name": name,
                    "kind": kind,
                    "fqn": fqn,
                    "signature": signature,
                    "docstring": docstring,
                    "file_path": file_path,
                    "start_line": start_line,
                    "repo_name": repo_name,
                    "dependencies": dependencies,
                });

                results.push(entity_json);
            }
        }

        Ok(serde_json::json!(results))
    }

    /// Find all entities that reference a given entity via any produced
    /// relationship type (see [`find_references_rel_labels`]). Returns
    /// results grouped by relationship type.
    ///
    /// `kinds` scopes the target resolution (`None` = default code-kind
    /// filter, `all` = no filtering, otherwise an alias/exact-kind list —
    /// see [`crate::cli_tools::kinds::KindFilter`]).
    async fn find_references(
        &self,
        entity_name: &str,
        repo_names: &[String],
        max_targets: usize,
        kinds: Option<&str>,
    ) -> Result<serde_json::Value> {
        let options = ReferenceOptions {
            max_targets: Some(max_targets),
            kinds,
            ..Default::default()
        };
        self.find_references_with(entity_name, repo_names, options)
            .await
    }

    async fn find_references_with(
        &self,
        entity_name: &str,
        repo_names: &[String],
        options: ReferenceOptions<'_>,
    ) -> Result<serde_json::Value> {
        ensure_scope_is_named(repo_names, options.allowed_repos)?;
        let kind_filter = crate::cli_tools::kinds::KindFilter::parse(options.kinds);

        // Clamp the requested cap so a caller cannot push a huge scan silently.
        let max_targets = options
            .max_targets
            .unwrap_or(DEFAULT_MAX_TARGETS)
            .clamp(1, MAX_TARGETS_CEILING);

        // Stage 1: Resolve targets
        let name = &strip_raw_prefixes(strip_decorator_sigil(entity_name));
        let (mut resolved, mut overload) = self
            .resolve_query_targets(name, repo_names, max_targets, &kind_filter)
            .await?;

        // What the scope calls but does not declare is a dependency's (issue
        // #207).
        let mut dependencies = Vec::new();
        if !resolved.is_named() {
            let candidates = self
                .dependencies_of_scope(repo_names, options.allowed_repos)
                .await?;
            if !candidates.is_empty() {
                let found = self
                    .resolve_query_targets(name, &candidates, max_targets, &kind_filter)
                    .await?;
                if found.0.is_named() {
                    (resolved, overload) = found;
                    dependencies = candidates;
                }
            }
        }

        let target_uuids: Vec<String> = resolved.targets.iter().map(|t| t.uuid.clone()).collect();

        // Stages 2 and 3: the buckets of the resolved targets.
        let in_dependencies = !dependencies.is_empty();
        let target_repos = if in_dependencies {
            &dependencies
        } else {
            repo_names
        };
        let mut results = self
            .find_references_for_targets(&target_uuids, target_repos)
            .await?;
        if in_dependencies {
            retain_rows_of(&mut results, "repo_name", repo_names);
        }
        retain_allowed_rows(&mut results, repo_names, options.allowed_repos);

        // Add the resolution info — `total_targets` is the real pre-truncation
        // entity count so downstream formatters can quantify truncation; the
        // kind-filter fields disclose what the filter removed.
        results["resolution"] = serde_json::json!({
            "query": entity_name,
            "tier": resolved.tier,
            "fuzzy": matches!(resolved.tier, MatchTier::Fuzzy),
            "truncated": resolved.truncated,
            "total_targets": resolved.total,
            "kind_filter": kind_filter.wire_label(),
            "hidden_non_code": resolved.hidden_non_code,
            "hidden_kinds": resolved.hidden_kinds,
            "targets": resolved.targets
        });
        if in_dependencies {
            results["resolution"]["in_dependencies_of"] = serde_json::json!(repo_names);
        }
        if let Some(overload) = overload {
            results["resolution"]["overload"] = serde_json::json!({
                "params": overload.params,
                "matched": overload.matched,
                "candidates": overload.candidates,
            });
        }

        Ok(results)
    }

    async fn find_references_for_targets(
        &self,
        target_uuids: &[String],
        repo_names: &[String],
    ) -> Result<serde_json::Value> {
        // Every bucket the multi-label query can produce is pre-initialized;
        // empty ones stay as `[]` so the wire shape is stable (formatters
        // and tests rely on the keys existing).
        let mut results = serde_json::json!({
            "calls": [],
            "extends": [],
            "implements": [],
            "references": [],
            "macro_calls": [],
            "references_dom": [],
            "uses_css_class": [],
            "imports_script": [],
            "imports_stylesheet": [],
            "uses_backend": [],
            "uses_probe": [],
            "uses_acl": [],
            "includes": [],
            "imports_vmod": [],
            "declared_unused": [],
            "routes_to": [],
            "overridden_by": [],
            "overrides": [],
            "dispatched_calls": [],
            "http_calls": []
        });

        if target_uuids.is_empty() {
            return Ok(results);
        }

        // Stage 2: one labelled multi-relationship query instead of one
        // round-trip per bucket. The global `ORDER BY` remains the intra-bucket
        // order; the stable partition below preserves it per bucket.
        let query_str = relationship_query(find_references_rel_labels(), !repo_names.is_empty());
        let rows = self
            .collect_reference_rows(&query_str, target_uuids, repo_names, "references")
            .await?;
        partition_reference_rows(&rows, &mut results);

        // Stage 3: OVERRIDES buckets, the calls that reach a target through
        // dynamic dispatch (bound to an override or a supertype), and the
        // HTTP client calls reaching a target endpoint or handler.
        for (result_key, query_str) in [
            ("overridden_by", overridden_by_query(!repo_names.is_empty())),
            ("overrides", overrides_query(!repo_names.is_empty())),
            (
                "dispatched_calls",
                dispatched_calls_query(!repo_names.is_empty()),
            ),
            ("http_calls", http_calls_query(!repo_names.is_empty())),
        ] {
            let rows = self
                .collect_reference_rows(&query_str, target_uuids, repo_names, result_key)
                .await?;
            if let Some(arr) = results.get_mut(result_key) {
                *arr = serde_json::json!(rows);
            }
        }

        Ok(results)
    }

    /// Find all entities that call a given entity (reverse dependency lookup).
    /// **Deprecated:** Use `find_references()` instead for comprehensive relationship tracking.
    async fn find_callers(
        &self,
        entity_name: &str,
        repo_names: &[String],
    ) -> Result<serde_json::Value> {
        let mut results = Vec::new();

        let query_str = find_callers_query(repo_names);

        let mut q = query(&query_str).param("name", entity_name);
        if !repo_names.is_empty() {
            q = q.param("repo_names", repo_names.to_vec());
        }

        let mut rows = self
            .graph
            .execute(q)
            .await
            .context("Failed to query Neo4j for callers")?;

        while let Ok(Some(row)) = rows.next().await {
            let caller_json = serde_json::json!({
                "name": row.get::<String>("caller.name").ok(),
                "kind": row.get::<String>("caller.kind").ok(),
                "file_path": row.get::<String>("caller.file_path").ok(),
                "start_line": row.get::<i64>("caller.start_line").ok(),
                "signature": row.get::<String>("caller.signature").ok(),
                "repo_name": row.get::<String>("repo_name").ok(),
            });
            results.push(caller_json);
        }

        Ok(serde_json::json!(results))
    }

    /// Get all entities within a specific file.
    async fn get_file_entities(
        &self,
        file_path: &str,
        repo_names: &[String],
    ) -> Result<serde_json::Value> {
        let mut results = Vec::new();

        let query_str = get_file_entities_query(repo_names);

        let mut q = query(&query_str).param("file_path", file_path);
        if repo_names.len() == 1 {
            q = q.param("repo_name", repo_names[0].as_str());
        } else if repo_names.len() > 1 {
            q = q.param("repo_names", repo_names.to_vec());
        }

        let mut rows = self
            .graph
            .execute(q)
            .await
            .context("Failed to query Neo4j for file entities")?;

        while let Ok(Some(row)) = rows.next().await {
            let decorators = row.get::<Vec<String>>("e.decorators").unwrap_or_default();

            let entity_json = serde_json::json!({
                "name": row.get::<String>("e.name").ok(),
                "kind": row.get::<String>("e.kind").ok(),
                "signature": row.get::<String>("e.signature").ok(),
                "docstring": row.get::<String>("e.docstring").ok(),
                "start_line": row.get::<i64>("e.start_line").ok(),
                "decorators": decorators,
            });
            results.push(entity_json);
        }

        Ok(serde_json::json!(results))
    }

    async fn find_entities_by_name_prefix(
        &self,
        prefix: &str,
        repo_names: &[String],
        files: &[String],
        limit: usize,
    ) -> Result<serde_json::Value> {
        let repo_clause = if !repo_names.is_empty() {
            " AND m.repo_name IN $repo_names"
        } else {
            ""
        };
        let file_clause = if files.is_empty() {
            ""
        } else {
            " AND m.file_path IN $files"
        };

        let query_str = format!(
            "MATCH (m:Entity)
             WHERE toLower(m.name) STARTS WITH toLower($prefix){repo_clause}{file_clause}
             OPTIONAL MATCH (m)-[:CALLS]->(dep:Entity)
             RETURN m.uuid AS uuid, m.name, m.kind, m.fqn, m.signature, m.docstring,
                    m.file_path, m.start_line, m.repo_name AS repo_name,
                    collect(dep.name) as dependencies
             ORDER BY CASE WHEN toLower(m.name) = toLower($prefix) THEN 0 ELSE 1 END,
                      size(m.name),
                      m.fqn,
                      m.file_path,
                      m.start_line,
                      m.uuid
             LIMIT $limit"
        );

        let mut q = query(&query_str)
            .param("prefix", prefix)
            .param("files", files.to_vec())
            .param("limit", limit as i64);
        if !repo_names.is_empty() {
            q = q.param("repo_names", repo_names.to_vec());
        }

        let mut rows = self
            .graph
            .execute(q)
            .await
            .context("Failed to query Neo4j for entities by name prefix")?;

        let mut results = Vec::new();
        while let Ok(Some(row)) = rows.next().await {
            let entity_json = serde_json::json!({
                "uuid": row.get::<String>("uuid").ok(),
                "name": row.get::<String>("m.name").ok(),
                "kind": row.get::<String>("m.kind").ok(),
                "fqn": row.get::<String>("m.fqn").ok(),
                "signature": row.get::<String>("m.signature").ok(),
                "docstring": row.get::<String>("m.docstring").ok(),
                "file_path": row.get::<String>("m.file_path").ok(),
                "start_line": row.get::<i64>("m.start_line").ok(),
                "repo_name": row.get::<String>("repo_name").ok(),
                "dependencies": row.get::<Vec<String>>("dependencies").unwrap_or_default(),
            });
            results.push(entity_json);
        }

        Ok(serde_json::json!(results))
    }

    async fn get_file_outgoing_references(
        &self,
        file_path: &str,
        repo_names: &[String],
    ) -> Result<serde_json::Value> {
        let mut results = Vec::new();

        let query_str = get_file_outgoing_references_query(repo_names);

        let mut q = query(&query_str).param("file_path", file_path);
        if repo_names.len() == 1 {
            q = q
                .param("repo_name", repo_names[0].as_str())
                .param("repo_names", repo_names.to_vec());
        } else if repo_names.len() > 1 {
            q = q.param("repo_names", repo_names.to_vec());
        }

        let mut rows = self
            .graph
            .execute(q)
            .await
            .context("Failed to query Neo4j for file outgoing references")?;

        while let Ok(Some(row)) = rows.next().await {
            let entry = serde_json::json!({
                "rel": row.get::<String>("rel").ok(),
                "name": row.get::<String>("name").ok(),
                "kind": row.get::<String>("kind").ok(),
                "file_path": row.get::<String>("file_path").ok(),
                "line": row.get::<i64>("line").ok(),
            });
            results.push(entry);
        }

        Ok(serde_json::json!(results))
    }

    async fn find_files_by_suffix(
        &self,
        suffix: &str,
        repo_names: &[String],
    ) -> Result<serde_json::Value> {
        let query_str = find_files_by_suffix_query(suffix, repo_names);
        let q = query(&query_str).param("suffix", suffix);
        self.collect_json_rows(q, repo_names, "files by suffix", |row| {
            serde_json::json!({
                "file_path": row.get::<String>("file_path").ok(),
                "repo_name": row.get::<String>("repo_name").ok(),
            })
        })
        .await
    }

    /// Read-only file listing (see [`list_files_query`]).
    async fn list_files(
        &self,
        prefix: &str,
        repo_names: &[String],
        skip: usize,
        limit: usize,
    ) -> Result<serde_json::Value> {
        let query_str = list_files_query(!repo_names.is_empty());
        let mut q = query(&query_str)
            .param("prefix", prefix.to_string())
            .param("skip", skip as i64)
            .param("limit", limit as i64);
        if !repo_names.is_empty() {
            q = q.param("repo_names", repo_names.to_vec());
        }

        let mut rows = self
            .graph
            .execute(q)
            .await
            .context("Failed to query Neo4j for file listing")?;

        let mut results = Vec::new();
        while let Ok(Some(row)) = rows.next().await {
            results.push(serde_json::json!({
                "file_path": row.get::<String>("file_path").ok(),
                "repo_name": row.get::<String>("repo_name").ok(),
                "entity_count": row.get::<i64>("entity_count").ok(),
            }));
        }
        Ok(serde_json::json!(results))
    }

    /// HTTP endpoints with their handlers (see [`list_endpoints_query`]).
    async fn list_endpoints(
        &self,
        repo_names: &[String],
        limit: usize,
    ) -> Result<serde_json::Value> {
        let query_str = list_endpoints_query(!repo_names.is_empty());
        let q = query(&query_str).param("limit", limit as i64);
        self.collect_json_rows(q, repo_names, "HTTP endpoints", |row| {
            serde_json::json!({
                "repo_name": row.get::<String>("repo_name").ok(),
                "name": row.get::<String>("name").ok(),
                "file_path": row.get::<String>("file_path").ok(),
                "start_line": row.get::<i64>("start_line").ok(),
                "handler_fqn": row.get::<String>("handler_fqn").ok(),
            })
        })
        .await
    }

    /// Caller-recall bridge: `(caller_uuid, target_uuid)` edges. One
    /// bounded query; a failure surfaces to the caller, which treats the
    /// bridge as best-effort.
    async fn find_caller_links(
        &self,
        target_uuids: &[String],
        repo_names: &[String],
        limit: usize,
    ) -> Result<Vec<(String, String)>> {
        self.find_caller_links_depth2_matching(target_uuids, repo_names, limit, false)
            .await
    }

    /// Two-hop caller-recall bridge (see trait docs).
    async fn find_caller_links_depth2(
        &self,
        target_uuids: &[String],
        repo_names: &[String],
        limit: usize,
    ) -> Result<Vec<(String, String)>> {
        self.find_caller_links_depth2_matching(target_uuids, repo_names, limit, true)
            .await
    }

    /// Root-set coverage annotation (see trait docs). One bounded query; a
    /// failure surfaces to the caller, which treats the annotation as
    /// best-effort and keeps the un-annotated pool.
    async fn fetch_root_coverage(
        &self,
        pool_uuids: &[String],
        root_uuids: &[String],
        repo_names: &[String],
        limit: usize,
    ) -> Result<Vec<RootCoverage>> {
        if pool_uuids.is_empty() || root_uuids.is_empty() {
            return Ok(Vec::new());
        }
        let query_str = root_coverage_query(!repo_names.is_empty());
        let mut q = query(&query_str)
            .param("pool_uuids", pool_uuids.to_vec())
            .param("root_uuids", root_uuids.to_vec())
            .param("limit", limit as i64);
        if !repo_names.is_empty() {
            q = q.param("repo_names", repo_names.to_vec());
        }

        let mut rows = self
            .graph
            .execute(q)
            .await
            .context("Failed to query Neo4j for root-set coverage")?;

        let mut coverage = Vec::new();
        while let Ok(Some(row)) = rows.next().await {
            if let (Ok(uuid), Ok(fqn), Ok(direct), Ok(transitive), Ok(out_degree)) = (
                row.get::<String>("uuid"),
                row.get::<String>("fqn"),
                row.get::<i64>("direct_roots"),
                row.get::<i64>("transitive_roots"),
                row.get::<i64>("out_degree"),
            ) {
                coverage.push(RootCoverage {
                    uuid,
                    fqn,
                    direct_roots: direct.max(0) as usize,
                    transitive_roots: transitive.max(0) as usize,
                    out_degree: out_degree.max(0) as usize,
                });
            }
        }
        Ok(coverage)
    }
}

/// Short display label of a callee FQN: its last two segments, keeping the
/// FQN's own separator (`com.x.Adjuster.computeValue` → `Adjuster.computeValue`,
/// `knot::db::GraphDb::connect` → `GraphDb::connect`). The owning type (or
/// module) tells homonym callees apart without the full package path; a
/// path-like owner keeps only its last path component.
pub(crate) fn qualified_callee_label(fqn: &str) -> String {
    let Some((owner_path, member, separator)) = split_last_segment(fqn) else {
        return fqn.to_string();
    };
    let owner = split_last_segment(owner_path).map_or(owner_path, |(_, owner, _)| owner);
    let owner = owner.rsplit('/').next().unwrap_or(owner);
    if owner.is_empty() {
        member.to_string()
    } else {
        format!("{owner}{separator}{member}")
    }
}

/// Split `fqn` at its last `::` or `.` separator, whichever comes later.
fn split_last_segment(fqn: &str) -> Option<(&str, &str, &'static str)> {
    let colon = fqn.rfind("::").map(|i| (i, "::"));
    let dot = fqn.rfind('.').map(|i| (i, "."));
    let (index, separator) = match (colon, dot) {
        (Some(c), Some(d)) => {
            if c.0 > d.0 {
                c
            } else {
                d
            }
        }
        (c, d) => c.or(d)?,
    };
    Some((&fqn[..index], &fqn[index + separator.len()..], separator))
}

/// Map callee FQNs to [`qualified_callee_label`], dropping duplicate labels
/// while keeping first-seen order.
fn qualified_callee_labels(fqns: &[String]) -> Vec<String> {
    let mut seen = std::collections::HashSet::new();
    fqns.iter()
        .map(|fqn| qualified_callee_label(fqn))
        .filter(|label| seen.insert(label.clone()))
        .collect()
}

fn parse_reference_row(row: neo4rs::Row) -> serde_json::Value {
    serde_json::json!({
        "name": row.get::<String>("entity.name").ok(),
        "kind": row.get::<String>("entity.kind").ok(),
        "file_path": row.get::<String>("entity.file_path").ok(),
        "start_line": row.get::<i64>("entity.start_line").ok(),
        "signature": row.get::<String>("entity.signature").ok(),
        "repo_name": row.get::<String>("repo_name").ok(),
        "is_test_context": row.get::<bool>("is_test_context").unwrap_or(false),
        "target_name": row.get::<String>("target_name").ok(),
        "target_fqn": row.get::<String>("target_fqn").ok(),
        "target_file_path": row.get::<String>("target_file_path").ok(),
        "target_start_line": row.get::<i64>("target_start_line").ok(),
        "target_signature": row.get::<String>("target_signature").ok(),
        "target_repo_name": row.get::<String>("target_repo_name").ok(),
        // Present only in the multi-label reference query; absent (from the
        // old single-label shape without the rel alias) it maps to `None`,
        // which the partition falls back to `references` for.
        "rel_type": row.get::<String>("rel_type").ok(),
    })
}

/// Bucket-key mapping from a Cypher relationship label to the JSON result
/// key `find_references` fills. Rows from the multi-label query land here;
/// `OVERRIDES` rows need nothing here — the `overridden_by` / `overrides`
/// buckets come from their own mirrored queries (Stage 3).
fn reference_bucket_key(rel_type: &str) -> Option<&'static str> {
    match rel_type {
        "CALLS" => Some("calls"),
        "EXTENDS" => Some("extends"),
        "IMPLEMENTS" => Some("implements"),
        "REFERENCES" => Some("references"),
        "MACRO_CALLS" => Some("macro_calls"),
        "REFERENCES_DOM" => Some("references_dom"),
        "USES_CSS_CLASS" => Some("uses_css_class"),
        "IMPORTS_SCRIPT" => Some("imports_script"),
        "IMPORTS_STYLESHEET" => Some("imports_stylesheet"),
        "USES_BACKEND" => Some("uses_backend"),
        "USES_PROBE" => Some("uses_probe"),
        "USES_ACL" => Some("uses_acl"),
        "INCLUDES" => Some("includes"),
        "IMPORTS_VMOD" => Some("imports_vmod"),
        "DECLARED_UNUSED" => Some("declared_unused"),
        "ROUTES_TO" => Some("routes_to"),
        _ => None,
    }
}

/// Distribute multi-label reference rows into the result buckets.
///
/// Deliberately a **stable** partition: the Cypher carries a global
/// `ORDER BY target.fqn, entity.file_path, entity.start_line`, and walking
/// the rows in query order while appending preserves that per-bucket order
/// exactly — the determinism contract the v1.9.4 fix pinned.
///
/// Rows lacking `rel_type` (legacy single-label wire shape) fall back to
/// `references`; rows with an unknown `rel_type` are skipped rather than
/// misfiled.
fn partition_reference_rows(rows: &[serde_json::Value], results: &mut serde_json::Value) {
    for row in rows {
        let bucket = match row.get("rel_type").and_then(|v| v.as_str()) {
            None => "references",
            Some(rel_type) => match reference_bucket_key(rel_type) {
                Some(bucket) => bucket,
                None => continue,
            },
        };
        if let Some(arr) = results.get_mut(bucket).and_then(|v| v.as_array_mut()) {
            arr.push(row.clone());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{GraphDb, QueryExt, ReferenceOptions, RepoDependency};
    use crate::db::graph::test_utils::{
        ALLOWED_REPOS_PREFIX, connect_test_db, wipe_allowed_repos_graph, write_allowed_repos_graph,
    };

    #[ignore = "requires the E2E Neo4j (AGENTS.md, \"Ignored tests\")"]
    #[tokio::test]
    async fn test_get_entities_with_dependencies_empty() {
        let graph_db = connect_test_db().await;

        let result = graph_db.get_entities_with_dependencies(&[], &[]).await;
        assert!(result.is_ok());
        let json = result.unwrap();
        assert!(json.is_array());
        assert_eq!(json.as_array().unwrap().len(), 0);
    }

    #[ignore = "requires the E2E Neo4j (AGENTS.md, \"Ignored tests\")"]
    #[tokio::test]
    async fn test_get_entities_with_dependencies() {
        let graph_db = connect_test_db().await;

        let uuids = vec!["550e8400-e29b-41d4-a716-446655440000".to_string()];
        let result = graph_db
            .get_entities_with_dependencies(&uuids, &["test-repo".to_string()])
            .await;
        // Should not fail even if UUID doesn't exist
        assert!(result.is_ok());
    }

    #[ignore = "requires the E2E Neo4j (AGENTS.md, \"Ignored tests\")"]
    #[tokio::test]
    async fn test_find_references() {
        let graph_db = connect_test_db().await;

        let result = graph_db
            .find_references("nonexistent_entity", &[], DEFAULT_MAX_TARGETS, None)
            .await;
        assert!(result.is_ok());
        let json = result.unwrap();
        assert!(json.is_object());
        assert!(json.get("calls").is_some());
        assert!(json.get("extends").is_some());
        assert!(json.get("implements").is_some());
        assert!(json.get("references").is_some());
    }

    #[ignore = "requires the E2E Neo4j (AGENTS.md, \"Ignored tests\")"]
    #[tokio::test]
    async fn test_find_references_with_repo() {
        let graph_db = connect_test_db().await;

        let result = graph_db
            .find_references(
                "nonexistent_entity",
                &["test-repo".to_string()],
                DEFAULT_MAX_TARGETS,
                None,
            )
            .await;
        assert!(result.is_ok());
    }

    /// The callers of `Token.verify` in `scope`, one target at most, as
    /// `<total_targets> <truncated> <repositories of the targets>
    /// <bucket:repository of the caller, …>`.
    async fn token_callers(graph_db: &GraphDb, scope: &str, allowed: Option<&[&str]>) -> String {
        let repo = |name: &str| format!("{ALLOWED_REPOS_PREFIX}{name}");
        let allowed: Option<Vec<String>> =
            allowed.map(|names| names.iter().map(|name| repo(name)).collect());
        let options = ReferenceOptions {
            max_targets: Some(1),
            allowed_repos: allowed.as_deref(),
            ..Default::default()
        };
        let answer = graph_db
            .find_references_with("Token.verify", &[repo(scope)], options)
            .await
            .expect("the lookup answers");
        let repos = |prefix: &str, rows: &serde_json::Value| -> Vec<String> {
            rows.as_array()
                .into_iter()
                .flatten()
                .map(|row| row["repo_name"].as_str().unwrap_or_default())
                .map(|name| format!("{prefix}{}", name.trim_start_matches(ALLOWED_REPOS_PREFIX)))
                .collect()
        };
        let mut callers: Vec<String> = answer
            .as_object()
            .expect("an object of buckets")
            .iter()
            .flat_map(|(bucket, rows)| repos(&format!("{bucket}:"), rows))
            .collect();
        callers.sort();
        let resolution = &answer["resolution"];
        format!(
            "{} {} {} {}",
            resolution["total_targets"],
            resolution["truncated"],
            repos("", &resolution["targets"]).join(","),
            callers.join(",")
        )
    }

    #[ignore = "requires the E2E Neo4j (AGENTS.md, \"Ignored tests\")"]
    #[tokio::test]
    async fn test_find_references_from_allowed_repositories_only() {
        let graph_db = connect_test_db().await;
        write_allowed_repos_graph(&graph_db).await;
        let mut answers = Vec::new();
        for (scope, allowed) in [
            // What only the dependencies of the scope declare.
            ("app", None),
            ("app", Some(["app", "lib"].as_slice())),
            ("app", Some(["app"].as_slice())),
            // The references to what the scope declares.
            ("lib", None),
            ("lib", Some(["lib", "app"].as_slice())),
            ("lib", Some([].as_slice())),
        ] {
            answers.push(token_callers(&graph_db, scope, allowed).await);
        }
        let options = ReferenceOptions {
            allowed_repos: Some(&[]),
            ..Default::default()
        };
        let every_repository = graph_db
            .find_references_with("Token.verify", &[], options)
            .await;
        wipe_allowed_repos_graph(&graph_db).await;

        assert_eq!(
            answers,
            [
                "2 true lib calls:app,dispatched_calls:app",
                "1 false lib calls:app",
                "0 false  ",
                "1 false lib calls:app,calls:gone,dispatched_calls:app,overridden_by:gone",
                "1 false lib calls:app",
                "1 false lib ",
            ]
        );
        assert!(every_repository.is_err());
    }

    #[ignore = "requires the E2E Neo4j (AGENTS.md, \"Ignored tests\")"]
    #[tokio::test]
    async fn test_find_callers() {
        let graph_db = connect_test_db().await;

        let result = graph_db.find_callers("nonexistent_entity", &[]).await;
        assert!(result.is_ok());
        let json = result.unwrap();
        assert!(json.is_array());
    }

    #[ignore = "requires the E2E Neo4j (AGENTS.md, \"Ignored tests\")"]
    #[tokio::test]
    async fn test_find_callers_with_repo() {
        let graph_db = connect_test_db().await;

        let result = graph_db
            .find_callers("nonexistent_entity", &["test-repo".to_string()])
            .await;
        assert!(result.is_ok());
    }

    #[ignore = "requires the E2E Neo4j (AGENTS.md, \"Ignored tests\")"]
    #[tokio::test]
    async fn test_get_file_entities() {
        let graph_db = connect_test_db().await;

        let result = graph_db
            .get_file_entities("/test/path/File.java", &[])
            .await;
        assert!(result.is_ok());
        let json = result.unwrap();
        assert!(json.is_array());
    }

    #[ignore = "requires the E2E Neo4j (AGENTS.md, \"Ignored tests\")"]
    #[tokio::test]
    async fn test_get_file_entities_with_repo() {
        let graph_db = connect_test_db().await;

        let result = graph_db
            .get_file_entities("/test/path/File.java", &["test-repo".to_string()])
            .await;
        assert!(result.is_ok());
    }

    #[ignore = "requires the E2E Neo4j (AGENTS.md, \"Ignored tests\")"]
    #[tokio::test]
    async fn param_binding_uses_repo_names_list() {
        let graph_db = connect_test_db().await;

        let rows = graph_db
            .collect_reference_rows(
                "MATCH (target:Entity) WHERE target.repo_name IN $repo_names RETURN target.name AS `entity.name`",
                &["uuid-1".to_string()],
                &["repo1".to_string(), "repo2".to_string()],
                "test",
            )
            .await;
        assert!(rows.is_ok());
    }

    use super::{
        DEFAULT_MAX_TARGETS, MAX_TARGETS_CEILING, MatchTier, RootCandidate, TargetRow,
        caller_links_depth2_query, caller_links_query, dispatched_calls_query, finalize_targets,
        find_callers_query, find_files_by_suffix_query, find_references_rel_labels, fold_hidden,
        get_file_entities_query, get_file_outgoing_references_query, list_endpoints_query,
        overridden_by_query, overrides_query, partition_by_kind, partition_reference_rows,
        rank_root_candidates, reference_bucket_key, reference_target_query, relationship_query,
        root_coverage_query, root_kind_rank, target_resolution_tiers,
    };

    #[test]
    fn test_tier_ladder_order_for_plain_name() {
        // A plain name skips FqnSuffix and ExactFqn: every FQN ends with `.<name>`, so the
        // suffix tier would shadow the more precise ExactName tier, and bare name FQN matching is indistinguishable from exact name.
        // "Offline" has len 7, so it gets Fuzzy tier, but no signature prefix because no '('
        let tiers = target_resolution_tiers("Offline");
        let mapped: Vec<MatchTier> = tiers.iter().map(|(t, _)| *t).collect();
        assert_eq!(mapped, vec![MatchTier::ExactName, MatchTier::Fuzzy]);

        // "Off" has len 3, so it gets NamePrefix instead of Fuzzy
        let tiers = target_resolution_tiers("Off");
        let mapped: Vec<MatchTier> = tiers.iter().map(|(t, _)| *t).collect();
        assert_eq!(mapped, vec![MatchTier::ExactName, MatchTier::NamePrefix]);
    }

    #[test]
    fn test_tier_ladder_includes_fqn_suffix_for_qualified_name() {
        let tiers = target_resolution_tiers("Config::load");
        let mapped: Vec<MatchTier> = tiers.iter().map(|(t, _)| *t).collect();
        assert_eq!(
            mapped,
            vec![
                MatchTier::ExactFqn,
                MatchTier::FqnSuffix,
                MatchTier::ExactName,
                MatchTier::Fuzzy
            ]
        );
    }

    /// Issue #254: the dotted name of a method of Objective-C, with arguments
    /// or without, is its FQN once nothing has it as it is written.
    #[test]
    fn test_tier_ladder_reads_dotted_names_of_objective_c() {
        for name in ["Motor.boost", "Motor.startWithSpeed:"] {
            let tiers = target_resolution_tiers(name);
            let mapped: Vec<MatchTier> = tiers.iter().map(|(t, _)| *t).collect();
            assert_eq!(
                mapped,
                vec![
                    MatchTier::ExactFqn,
                    MatchTier::FqnSuffix,
                    MatchTier::ExactFqn,
                    MatchTier::ExactName,
                    MatchTier::Fuzzy
                ],
                "unexpected ladder for `{name}`"
            );
            assert!(tiers[2].1.contains("target.kind STARTS WITH 'objc_'"));
            assert!(tiers[2].1.contains("replace($name, '.', '::')"));
        }
    }

    #[test]
    fn test_tier_ladder_includes_signature_prefix_when_parenthesised() {
        let tiers = target_resolution_tiers("accept(List");
        let mapped: Vec<MatchTier> = tiers.iter().map(|(t, _)| *t).collect();
        assert_eq!(
            mapped,
            vec![
                MatchTier::ExactName,
                MatchTier::SignaturePrefix,
                MatchTier::Fuzzy
            ]
        );
    }

    #[test]
    fn test_tier_ladder_uses_name_prefix_for_short_names() {
        let tiers = target_resolution_tiers("Id");
        let mapped: Vec<MatchTier> = tiers.iter().map(|(t, _)| *t).collect();
        assert_eq!(mapped, vec![MatchTier::ExactName, MatchTier::NamePrefix]);
    }

    #[test]
    fn short_query_ladder_has_name_prefix_and_no_fuzzy() {
        let tiers = target_resolution_tiers("use");
        let mapped: Vec<MatchTier> = tiers.iter().map(|(t, _)| *t).collect();
        assert!(mapped.contains(&MatchTier::NamePrefix));
        assert!(!mapped.contains(&MatchTier::Fuzzy));
    }

    #[test]
    fn name_prefix_predicate_is_anchored_lowered_and_param_bound() {
        let tiers = target_resolution_tiers("use");
        let (_, pred) = tiers
            .iter()
            .find(|(t, _)| *t == MatchTier::NamePrefix)
            .expect("name_prefix tier for short query");
        assert!(pred.contains("STARTS WITH"));
        assert!(pred.contains("toLower("));
        assert!(pred.contains("$name_lower"));
        assert!(!pred.contains("CONTAINS"));
        assert!(!pred.contains("target.fqn"));
    }

    #[test]
    fn long_query_ladder_is_unchanged_by_prefix_tier() {
        let tiers = target_resolution_tiers("useS");
        let mapped: Vec<MatchTier> = tiers.iter().map(|(t, _)| *t).collect();
        assert_eq!(mapped, vec![MatchTier::ExactName, MatchTier::Fuzzy]);
        assert!(!mapped.contains(&MatchTier::NamePrefix));
    }

    #[test]
    fn exact_name_precedes_name_prefix_tier() {
        let tiers = target_resolution_tiers("use");
        let mapped: Vec<MatchTier> = tiers.iter().map(|(t, _)| *t).collect();
        let exact_idx = mapped
            .iter()
            .position(|t| *t == MatchTier::ExactName)
            .unwrap();
        let prefix_idx = mapped
            .iter()
            .position(|t| *t == MatchTier::NamePrefix)
            .unwrap();
        assert!(exact_idx < prefix_idx);
    }

    #[test]
    fn signature_prefix_precedes_name_prefix_for_short_query() {
        let tiers = target_resolution_tiers("f(x");
        let mapped: Vec<MatchTier> = tiers.iter().map(|(t, _)| *t).collect();
        assert_eq!(
            mapped,
            vec![
                MatchTier::ExactName,
                MatchTier::SignaturePrefix,
                MatchTier::NamePrefix
            ]
        );
    }

    #[test]
    fn empty_query_gets_no_prefix_tier() {
        let tiers = target_resolution_tiers("");
        let mapped: Vec<MatchTier> = tiers.iter().map(|(t, _)| *t).collect();
        assert_eq!(mapped, vec![MatchTier::ExactName]);
        assert!(!mapped.contains(&MatchTier::NamePrefix));
    }

    #[test]
    fn test_dotted_query_starts_with_exact_fqn() {
        let tiers = target_resolution_tiers("Foo.bar");
        let mapped: Vec<MatchTier> = tiers.iter().map(|(t, _)| *t).collect();
        assert_eq!(mapped[0], MatchTier::ExactFqn);

        let tiers = target_resolution_tiers("Foo::bar");
        let mapped: Vec<MatchTier> = tiers.iter().map(|(t, _)| *t).collect();
        assert_eq!(mapped[0], MatchTier::ExactFqn);
    }

    #[test]
    fn test_fqn_suffix_predicate_is_separator_anchored() {
        let tiers = target_resolution_tiers("GestureOwner.Off");
        let fqn_suffix_pred = tiers
            .iter()
            .find(|(t, _)| *t == MatchTier::FqnSuffix)
            .unwrap()
            .1;
        assert!(fqn_suffix_pred.contains("ENDS WITH '.' + $name"));
        assert!(fqn_suffix_pred.contains("ENDS WITH '::' + $name"));
        assert!(!fqn_suffix_pred.contains("CONTAINS"));
    }

    #[test]
    fn test_signature_predicate_is_prefix_anchored() {
        let tiers = target_resolution_tiers("accept(List");
        let sig_pred = tiers
            .iter()
            .find(|(t, _)| *t == MatchTier::SignaturePrefix)
            .unwrap()
            .1;
        assert!(sig_pred.contains("STARTS WITH $name"));
        assert!(!sig_pred.contains("CONTAINS"));
    }

    #[test]
    fn test_relationship_query_matches_on_uuid_set() {
        let query_str = relationship_query("CALLS", false);
        assert!(query_str.contains("target.uuid IN $target_uuids"));
        assert!(query_str.contains("ORDER BY target.fqn"));
        assert!(!query_str.contains("$repo_names"));
    }

    #[test]
    fn test_relationship_query_repo_scoped_variant() {
        let query_str = relationship_query("CALLS", true);
        assert!(query_str.contains("target.repo_name IN $repo_names"));
        assert!(query_str.contains("target.uuid IN $target_uuids"));
    }

    // ---- §Kind-filtered resolution + multi-label reference query ----------

    use crate::cli_tools::kinds::KindFilter;

    fn target_row(uuid: &str, kind: &str) -> TargetRow {
        TargetRow {
            uuid: uuid.to_string(),
            name: uuid.to_string(),
            fqn: format!("repo::{uuid}"),
            kind: kind.to_string(),
            file_path: "f.rs".to_string(),
            start_line: 1,
            repo_name: "repo".to_string(),
            signature: None,
        }
    }

    #[test]
    fn fuzzy_tier_predicate_is_case_insensitive_and_param_bound() {
        let tiers = target_resolution_tiers("hikari");
        let (_, fuzzy) = tiers
            .iter()
            .find(|(t, _)| *t == MatchTier::Fuzzy)
            .expect("fuzzy tier for 6-char name");
        assert!(fuzzy.contains("toLower("));
        assert!(fuzzy.contains("$name_lower"));
        // The raw case-sensitive form must be gone.
        assert!(!fuzzy.contains("target.fqn CONTAINS $name "));
        assert!(!fuzzy.contains(") CONTAINS $name OR"));
    }

    #[test]
    fn exact_tiers_keep_case_sensitive_exactness() {
        let tiers = target_resolution_tiers("Hikari");
        for (tier, pred) in &tiers {
            if matches!(
                tier,
                MatchTier::ExactFqn | MatchTier::FqnSuffix | MatchTier::ExactName
            ) {
                assert!(
                    pred.contains("$name"),
                    "exact tier {tier:?} must match the raw name"
                );
                assert!(!pred.contains("toLower"));
            }
        }
    }

    /// Issue #207: of the references to a dependency's entity, those of the
    /// repositories queried are kept.
    #[test]
    fn retain_rows_of_keeps_the_references_of_the_scope() {
        let mut results = serde_json::json!({
            "calls": [
                {"name": "login", "repo_name": "my-app"},
                {"name": "check", "repo_name": "auth-lib"},
                {"name": "orphan"},
            ],
            "extends": [],
        });
        super::retain_rows_of(&mut results, "repo_name", &["my-app".to_string()]);
        assert_eq!(
            results,
            serde_json::json!({
                "calls": [{"name": "login", "repo_name": "my-app"}],
                "extends": [],
            })
        );
    }

    #[test]
    fn retain_allowed_rows_reads_both_ends_of_a_reference() {
        let row =
            |from: &str, to: &str| serde_json::json!({"repo_name": from, "target_repo_name": to});
        let all = serde_json::json!({
            "calls": [row("lib", "lib"), row("app", "lib"), row("gone", "lib")],
            "dispatched_calls": [row("app", "gone")],
        });
        let kept = |allowed: Option<&[String]>| {
            let mut results = all.clone();
            super::retain_allowed_rows(&mut results, &["lib".to_string()], allowed);
            results
        };
        assert_eq!(kept(None), all);
        assert_eq!(
            kept(Some(&["app".to_string()])),
            serde_json::json!({"calls": [row("lib", "lib"), row("app", "lib")], "dispatched_calls": []})
        );
        assert_eq!(
            kept(Some(&[])),
            serde_json::json!({"calls": [row("lib", "lib")], "dispatched_calls": []})
        );
    }

    fn repo_dependency(consumer: &str, on: &str, by_fixtures: bool) -> RepoDependency {
        RepoDependency {
            consumer: consumer.to_string(),
            on: on.to_string(),
            by_fixtures,
        }
    }

    /// `app` depends on `mid` and `lib`, `mid` on `deep`, `deep` on `lib` and
    /// `far`, `far` on `beyond`, and `lib` back on `app`.
    #[test]
    fn reachable_dependencies_crosses_allowed_repositories_only() {
        let edges = [
            ("app", "mid"),
            ("app", "lib"),
            ("mid", "deep"),
            ("deep", "lib"),
            ("deep", "far"),
            ("far", "beyond"),
            ("lib", "app"),
        ]
        .map(|(consumer, on)| repo_dependency(consumer, on, false));
        let reach = |allowed: Option<&[&str]>| {
            let allowed: Option<Vec<String>> =
                allowed.map(|names| names.iter().map(|name| name.to_string()).collect());
            super::reachable_dependencies("app", &edges, 3, allowed.as_deref())
                .into_iter()
                .collect::<Vec<_>>()
                .join(",")
        };
        assert_eq!(reach(None), "deep,far,lib,mid", "three levels, not itself");
        assert_eq!(reach(Some(&["app", "lib"])), "lib");
        assert_eq!(reach(Some(&["mid", "deep"])), "deep,mid");
        assert_eq!(reach(Some(&["deep", "far"])), "", "only through mid");
        assert_eq!(reach(Some(&[])), "");
    }

    /// Issue #311: `app` depends on `shop`, and `shop` on `core`. Only the
    /// fixtures of `shop` depend on `lodash`, which depends on `base`, as only
    /// its own do on `jest`.
    #[test]
    fn reachable_dependencies_follows_the_fixtures_of_the_root_alone() {
        let edges = [
            ("app", "shop", false),
            ("shop", "core", false),
            ("shop", "lodash", true),
            ("lodash", "base", false),
            ("lodash", "jest", true),
        ]
        .map(|(consumer, on, by_fixtures)| repo_dependency(consumer, on, by_fixtures));
        for (root, expected) in [
            ("app", ["core", "shop"].as_slice()),
            ("shop", &["base", "core", "lodash"]),
            ("lodash", &["base", "jest"]),
        ] {
            let reached = super::reachable_dependencies(root, &edges, 3, None);
            assert_eq!(Vec::from_iter(reached), expected, "from {root}");
        }
    }

    #[test]
    fn partition_by_kind_separates_code_from_metadata() {
        let rows = vec![
            target_row("u1", "rust_function"),
            target_row("u2", "build_dependency"),
            target_row("u3", "markdown_section"),
            target_row("u4", "html_id"),
            target_row("u5", "vcl_backend"),
        ];
        let default = KindFilter::parse(None);
        let (allowed, hidden) = partition_by_kind(rows, &default);
        let names: Vec<&str> = allowed.iter().map(|r| r.uuid.as_str()).collect();
        assert_eq!(names, vec!["u1", "u4", "u5"]);
        assert_eq!(hidden.len(), 2);
    }

    #[test]
    fn partition_by_kind_honours_any_filter() {
        let rows = vec![
            target_row("u1", "rust_function"),
            target_row("u2", "build_dependency"),
        ];
        let any = KindFilter::parse(Some("all"));
        let (allowed, hidden) = partition_by_kind(rows, &any);
        assert_eq!(allowed.len(), 2);
        assert!(hidden.is_empty());
    }

    #[test]
    fn fold_hidden_dedupes_by_uuid_and_collects_sorted_kinds() {
        let mut uuids = std::collections::HashSet::new();
        let mut kinds: Vec<String> = Vec::new();
        let n1 = fold_hidden(
            vec![
                target_row("u1", "build_dependency"),
                target_row("u2", "markdown_section"),
            ],
            &mut uuids,
            &mut kinds,
        );
        // Same row seen again in a later tier (uuid duplicate), new kind.
        let n2 = fold_hidden(
            vec![
                target_row("u1", "build_dependency"),
                target_row("u3", "cargo_feature"),
            ],
            &mut uuids,
            &mut kinds,
        );
        assert_eq!(n1, 2);
        assert_eq!(n2, 1, "the repeated uuid must not recount");
        assert_eq!(
            kinds,
            vec!["build_dependency", "cargo_feature", "markdown_section"]
        );
    }

    #[test]
    fn rel_label_list_covers_every_produced_edge_type() {
        let labels = find_references_rel_labels();
        for label in [
            "CALLS",
            "EXTENDS",
            "IMPLEMENTS",
            "REFERENCES",
            "MACRO_CALLS",
            "REFERENCES_DOM",
            "USES_CSS_CLASS",
            "IMPORTS_SCRIPT",
            "IMPORTS_STYLESHEET",
            "USES_BACKEND",
            "USES_PROBE",
            "USES_ACL",
            "INCLUDES",
            "IMPORTS_VMOD",
            "DECLARED_UNUSED",
            "ROUTES_TO",
        ] {
            assert!(labels.contains(label), "{label} missing from {labels}");
        }
        // Deliberately excluded edge types.
        assert!(!labels.contains("CONTAINS"));
        assert!(!labels.contains("DEPENDS_ON"));
        assert!(!labels.contains("OVERRIDES"));
    }

    #[test]
    fn relationship_query_projects_rel_type() {
        let query_str = relationship_query(find_references_rel_labels(), false);
        assert!(query_str.contains("type(r) AS rel_type"));
        assert!(query_str.contains("|MACRO_CALLS"));
        assert!(query_str.contains("ORDER BY target.fqn"));
    }

    #[test]
    fn qualified_callee_label_keeps_owner_and_separator() {
        use super::qualified_callee_label;
        assert_eq!(
            qualified_callee_label("com.example.pricing.StandardAdjuster.computeValue"),
            "StandardAdjuster.computeValue"
        );
        assert_eq!(
            qualified_callee_label("knot::db::graph::GraphDb::find_references"),
            "GraphDb::find_references"
        );
        assert_eq!(
            qualified_callee_label("caller_summary::standard::compute_value"),
            "standard::compute_value"
        );
        assert_eq!(qualified_callee_label("Foo::bar"), "Foo::bar");
        assert_eq!(qualified_callee_label("helper"), "helper");
    }

    #[test]
    fn qualified_callee_label_uses_the_last_separator_kind() {
        use super::qualified_callee_label;
        // Mixed separators: the member hangs off the later one.
        assert_eq!(
            qualified_callee_label("pkg.mod::Type::method"),
            "Type::method"
        );
        assert_eq!(
            qualified_callee_label("pkg::mod.Type.method"),
            "Type.method"
        );
        // A path-like owner keeps only its last path component.
        assert_eq!(
            qualified_callee_label("src/utils/format::formatDate"),
            "format::formatDate"
        );
    }

    #[test]
    fn qualified_callee_labels_drop_duplicates_in_order() {
        let fqns = vec![
            "a.Alpha.run".to_string(),
            "b.Beta.stop".to_string(),
            "c.Alpha.run".to_string(),
        ];
        assert_eq!(
            super::qualified_callee_labels(&fqns),
            vec!["Alpha.run".to_string(), "Beta.stop".to_string()]
        );
    }

    #[test]
    fn parse_reference_row_carries_rel_type() {
        // parse_reference_row needs a real neo4rs::Row to run; the mapping
        // it feeds is what this test pins. Every produced label maps to its
        // own bucket; unknown labels are skipped by the partition.
        assert_eq!(reference_bucket_key("CALLS"), Some("calls"));
        assert_eq!(reference_bucket_key("EXTENDS"), Some("extends"));
        assert_eq!(reference_bucket_key("IMPLEMENTS"), Some("implements"));
        assert_eq!(reference_bucket_key("REFERENCES"), Some("references"));
        assert_eq!(reference_bucket_key("MACRO_CALLS"), Some("macro_calls"));
        assert_eq!(
            reference_bucket_key("REFERENCES_DOM"),
            Some("references_dom")
        );
        assert_eq!(
            reference_bucket_key("USES_CSS_CLASS"),
            Some("uses_css_class")
        );
        assert_eq!(
            reference_bucket_key("IMPORTS_SCRIPT"),
            Some("imports_script")
        );
        assert_eq!(
            reference_bucket_key("IMPORTS_STYLESHEET"),
            Some("imports_stylesheet")
        );
        assert_eq!(reference_bucket_key("USES_BACKEND"), Some("uses_backend"));
        assert_eq!(reference_bucket_key("INCLUDES"), Some("includes"));
        assert_eq!(
            reference_bucket_key("DECLARED_UNUSED"),
            Some("declared_unused")
        );
        assert_eq!(reference_bucket_key("ROUTES_TO"), Some("routes_to"));
        assert_eq!(reference_bucket_key("CONTAINS"), None);
        assert_eq!(reference_bucket_key("DEPENDS_ON"), None);
    }

    #[test]
    fn partition_reference_rows_is_order_preserving_per_bucket() {
        // The Cypher returns rows globally ordered; the per-bucket order
        // must be the order of arrival (v1.9.4 determinism contract).
        let rows: Vec<serde_json::Value> = [
            ("REFERENCES", "a"),
            ("MACRO_CALLS", "b1"),
            ("MACRO_CALLS", "b2"),
            ("REFERENCES", "c"),
            ("REFERENCES_DOM", "d"),
        ]
        .iter()
        .map(|(rel, name)| {
            serde_json::json!({"rel_type": rel, "name": name, "file_path": "f.rs", "start_line": 1})
        })
        .collect();

        let mut results = serde_json::json!({
            "calls": [],
            "extends": [],
            "implements": [],
            "references": [],
            "macro_calls": [],
            "references_dom": [],
        });
        partition_reference_rows(&rows, &mut results);

        let calls: Vec<&str> = results["references"]
            .as_array()
            .unwrap()
            .iter()
            .map(|r| r.get("name").and_then(|v| v.as_str()).unwrap())
            .collect();
        assert_eq!(calls, vec!["a", "c"], "bucket keeps arrival order");

        let macros: Vec<&str> = results["macro_calls"]
            .as_array()
            .unwrap()
            .iter()
            .map(|r| r.get("name").and_then(|v| v.as_str()).unwrap())
            .collect();
        assert_eq!(macros, vec!["b1", "b2"]);
        assert_eq!(results["references_dom"].as_array().unwrap().len(), 1);
    }

    #[test]
    fn partition_reference_rows_falls_back_for_legacy_rows() {
        // Pre-fix rows carry no rel_type; they were REFERENCES-only.
        let rows = vec![serde_json::json!({"name": "a", "file_path": "f.rs"})];
        let mut results = serde_json::json!({
            "calls": [],
            "extends": [],
            "implements": [],
            "references": [],
        });
        partition_reference_rows(&rows, &mut results);
        assert_eq!(results["references"].as_array().unwrap().len(), 1);
    }

    #[test]
    fn test_overridden_by_query_unscoped() {
        let query_str = overridden_by_query(false);
        assert!(query_str.contains("target.uuid IN $target_uuids"));
        assert!(!query_str.contains("$repo_names"));
    }

    #[test]
    fn test_overridden_by_query_repo_scoped() {
        let query_str = overridden_by_query(true);
        assert!(query_str.contains("target.repo_name IN $repo_names"));
        assert!(query_str.contains("target.uuid IN $target_uuids"));
    }

    #[test]
    fn test_overrides_query_unscoped() {
        let query_str = overrides_query(false);
        assert!(query_str.contains("entity.uuid IN $target_uuids"));
        assert!(!query_str.contains("$repo_names"));
    }

    #[test]
    fn test_overrides_query_repo_scoped() {
        let query_str = overrides_query(true);
        assert!(query_str.contains("entity.repo_name IN $repo_names"));
        assert!(query_str.contains("entity.uuid IN $target_uuids"));
    }

    #[test]
    fn dispatched_calls_query_walks_both_directed_override_legs() {
        for repo_scoped in [false, true] {
            let query_str = dispatched_calls_query(repo_scoped);
            assert!(query_str.contains("(bound:Entity)-[:OVERRIDES*1..]->(target:Entity)"));
            assert!(query_str.contains("(target:Entity)-[:OVERRIDES*1..]->(bound:Entity)"));
            // Undirected traversal would leak sibling implementations.
            assert!(!query_str.contains("-[:OVERRIDES*1..]-("));
            assert!(query_str.contains("UNION"));
            assert!(query_str.contains("NOT bound.uuid IN $target_uuids"));
            assert!(query_str.contains("MATCH (entity:Entity)-[:CALLS]->(bound)"));
            assert_eq!(
                query_str.matches("$repo_names").count(),
                if repo_scoped { 2 } else { 0 },
                "repo_scoped={repo_scoped}: {query_str}"
            );
        }
    }

    #[test]
    fn dispatched_calls_query_projects_bound_method_as_target() {
        let query_str = dispatched_calls_query(true);
        assert!(query_str.contains("entity.repo_name AS repo_name"));
        assert!(query_str.contains("bound.fqn AS target_fqn"));
        assert!(query_str.contains("bound.repo_name AS target_repo_name"));
        assert!(query_str.contains("ORDER BY target_fqn, entity.file_path, entity.start_line"));
    }

    #[test]
    fn test_find_callers_query_unscoped() {
        let query_str = find_callers_query(&[]);
        assert!(!query_str.contains("$repo_names"));
    }

    #[test]
    fn test_find_callers_query_repo_scoped() {
        let query_str = find_callers_query(&["a".to_string()]);
        assert!(query_str.contains("callee.repo_name IN $repo_names"));
    }

    // ---- reference repo attribution (v1.8.1) ----

    #[test]
    fn reference_target_query_preserves_tier_projection() {
        let scoped = reference_target_query("target.fqn = $name", true);
        assert!(scoped.contains("MATCH (target:Entity)"));
        assert!(scoped.contains("WHERE target.repo_name IN $repo_names AND (target.fqn = $name)"));
        assert!(scoped.contains(
            "RETURN target.uuid, target.name, target.fqn, target.kind, target.file_path"
        ));
        assert!(scoped.contains("target.start_line, target.repo_name"));
        assert!(scoped.contains("ORDER BY target.fqn"));

        let unscoped = reference_target_query("target.fqn = $name", false);
        assert!(unscoped.contains("WHERE (target.fqn = $name)"));
        assert!(!unscoped.contains("$repo_names"));
    }

    #[test]
    fn relationship_query_projects_both_repo_names() {
        for repo_scoped in [false, true] {
            let query_str = relationship_query("CALLS", repo_scoped);
            assert!(
                query_str.contains("entity.repo_name AS repo_name"),
                "repo_scoped={repo_scoped}: {query_str}"
            );
            assert!(
                query_str.contains("target.repo_name AS target_repo_name"),
                "repo_scoped={repo_scoped}: {query_str}"
            );
        }
    }

    #[test]
    fn overridden_by_query_projects_both_repo_names() {
        for repo_scoped in [false, true] {
            let query_str = overridden_by_query(repo_scoped);
            assert!(
                query_str.contains("entity.repo_name AS repo_name"),
                "repo_scoped={repo_scoped}: {query_str}"
            );
            assert!(
                query_str.contains("target.repo_name AS target_repo_name"),
                "repo_scoped={repo_scoped}: {query_str}"
            );
        }
    }

    #[test]
    fn overrides_query_projects_mirrored_repo_aliases() {
        for repo_scoped in [false, true] {
            let query_str = overrides_query(repo_scoped);
            // Mirrored projection: the Cipher `target` node is the row's
            // entity and the Cipher `entity` node is the row's target, so
            // the aliases MUST be swapped. Getting this backwards is silent.
            assert!(
                query_str.contains("target.repo_name AS repo_name"),
                "repo_scoped={repo_scoped}: {query_str}"
            );
            assert!(
                query_str.contains("entity.repo_name AS target_repo_name"),
                "repo_scoped={repo_scoped}: {query_str}"
            );
            assert!(
                !query_str.contains("entity.repo_name AS repo_name"),
                "unswapped alias leaked into the mirrored query: {query_str}"
            );
        }
    }

    #[test]
    fn reference_target_query_projects_repo_name() {
        for repo_scoped in [false, true] {
            let query_str = reference_target_query("target.name = $name", repo_scoped);
            assert!(
                query_str.contains("target.repo_name"),
                "repo_scoped={repo_scoped}: {query_str}"
            );
        }
    }

    #[test]
    fn find_callers_query_projects_caller_repo_name() {
        let unscoped = find_callers_query(&[]);
        assert!(unscoped.contains("caller.repo_name AS repo_name"));
        let scoped = find_callers_query(&["a".to_string()]);
        assert!(scoped.contains("caller.repo_name AS repo_name"));
    }

    #[test]
    fn reference_queries_keep_existing_order_by() {
        let rel = relationship_query("CALLS", true);
        assert!(rel.contains("ORDER BY target.fqn, entity.file_path, entity.start_line"));
        let overridden_by = overridden_by_query(true);
        assert!(overridden_by.contains("ORDER BY target.fqn, entity.file_path, entity.start_line"));
        let overrides = overrides_query(true);
        assert!(overrides.contains("ORDER BY entity.file_path, entity.start_line"));
        let tier = reference_target_query("target.name = $name", true);
        assert!(tier.contains("ORDER BY target.fqn"));
    }

    #[test]
    fn target_row_serializes_repo_name() {
        let row = TargetRow {
            uuid: "uuid-1".to_string(),
            name: "work".to_string(),
            fqn: "scope_alpha::src::shared_util::SharedUtil::work".to_string(),
            kind: "method".to_string(),
            file_path: "src/shared_util.ts".to_string(),
            start_line: 3,
            repo_name: "scope_alpha".to_string(),
            signature: None,
        };
        let serialized = serde_json::to_string(&row).expect("serialize TargetRow");
        assert!(serialized.contains("\"repo_name\":\"scope_alpha\""));
        let deserialized: TargetRow =
            serde_json::from_str(&serialized).expect("deserialize TargetRow");
        assert_eq!(deserialized.repo_name, "scope_alpha");
    }

    #[test]
    fn test_get_file_entities_query_unscoped() {
        let query_str = get_file_entities_query(&[]);
        assert!(query_str.contains("MATCH (e:Entity {file_path: $file_path})"));
        assert!(!query_str.contains("repo_name"));
    }

    #[test]
    fn caller_links_query_is_scoped_and_capped() {
        let unscoped = caller_links_query(false);
        assert!(unscoped.contains("-[:CALLS]->"));
        assert!(unscoped.contains("target.uuid IN $target_uuids"));
        assert!(
            !unscoped.contains("caller.repo_name"),
            "unscoped must not filter repo"
        );
        assert!(unscoped.contains("LIMIT $limit"));
        assert!(unscoped.contains("target.uuid AS target_uuid"));

        let scoped = caller_links_query(true);
        assert!(scoped.contains("caller.repo_name IN $repo_names"));
    }

    #[test]
    fn root_coverage_query_is_anchored_scoped_and_capped() {
        let unscoped = root_coverage_query(false);
        // Both hop patterns present, each anchored on the fixed root set.
        assert!(unscoped.contains("WHERE e.uuid IN $pool_uuids"));
        assert!(unscoped.contains("(e)-[:CALLS]->(d:Entity) WHERE d.uuid IN $root_uuids"));
        assert!(unscoped.contains("(e)-[:CALLS]->(:Entity)-[:CALLS]->(t:Entity)"));
        // Transitive coverage excludes roots already covered directly.
        assert!(unscoped.contains("NOT t.uuid IN direct"));
        assert!(unscoped.contains("AS direct_roots"));
        assert!(unscoped.contains("AS transitive_roots"));
        // Deterministic truncation.
        assert!(unscoped.contains("ORDER BY uuid"));
        assert!(unscoped.contains("LIMIT $limit"));
        assert!(
            !unscoped.contains("$repo_names"),
            "unscoped must not reference the repo filter"
        );

        let scoped = root_coverage_query(true);
        assert!(scoped.contains("e.repo_name IN $repo_names"));
        // The coverage row now carries the neutral-kind behavior boost's
        // input: the total outgoing CALLS degree.
        assert!(unscoped.contains("out_degree"));
    }

    #[test]
    fn caller_links_depth2_query_is_anchored_two_hopped_and_capped() {
        let unscoped = caller_links_depth2_query(false);
        // Two hops, anchored on the fixed seed at both ends.
        assert!(unscoped.contains("WHERE target.uuid IN $target_uuids"));
        assert!(
            unscoped
                .contains("(caller:Entity)-[:CALLS]->(helper:Entity)-[:CALLS]->(target:Entity)")
        );
        // One-hop callers are fetched by the depth-1 query; no overlap.
        assert!(unscoped.contains("NOT caller.uuid IN $target_uuids"));
        // Bounded, no path-varargs expansion.
        assert!(unscoped.contains("DISTINCT"));
        assert!(unscoped.contains("LIMIT $limit"));
        assert!(
            !unscoped.contains("$repo_names"),
            "unscoped must not reference the repo filter"
        );

        let scoped = caller_links_depth2_query(true);
        assert!(scoped.contains("caller.repo_name IN $repo_names"));
    }

    #[test]
    fn test_get_file_entities_query_single_repo() {
        let query_str = get_file_entities_query(&["repo-a".to_string()]);
        assert!(
            query_str.contains("MATCH (e:Entity {file_path: $file_path, repo_name: $repo_name})")
        );
    }

    #[test]
    fn test_get_file_entities_query_multi_repo() {
        let query_str = get_file_entities_query(&["repo-a".to_string(), "repo-b".to_string()]);
        assert!(
            query_str.contains("WHERE e.file_path = $file_path AND e.repo_name IN $repo_names")
        );
    }

    #[test]
    fn test_get_file_outgoing_references_query_unscoped() {
        let query_str = get_file_outgoing_references_query(&[]);
        assert!(query_str.contains("WHERE dst.file_path <> $file_path"));
        assert!(!query_str.contains("$repo_names"));
    }

    #[test]
    fn test_get_file_outgoing_references_query_repo_scoped() {
        let query_str = get_file_outgoing_references_query(&["repo-a".to_string()]);
        assert!(query_str.contains("NOT dst.repo_name IN $repo_names"));
    }

    /// Issue #301: the rows its limit leaves out are the same whenever the
    /// same files are indexed again, two endpoints of one name included.
    #[test]
    fn list_endpoints_query_orders_every_row() {
        for repo_scoped in [false, true] {
            assert!(list_endpoints_query(repo_scoped).ends_with(
                "ORDER BY e.repo_name, e.name, e.file_path, e.start_line, e.uuid LIMIT $limit"
            ));
        }
    }

    #[test]
    fn test_find_files_by_suffix_query_unscoped() {
        let query_str = find_files_by_suffix_query("Cargo.toml", &[]);
        assert!(query_str.contains("ORDER BY file_path <> $suffix, file_path, repo_name LIMIT 50"));
        assert!(!query_str.contains("$repo_names"));
    }

    #[test]
    fn test_find_files_by_suffix_query_repo_scoped() {
        let query_str = find_files_by_suffix_query("Cargo.toml", &["repo-a".to_string()]);
        assert!(query_str.contains("e.repo_name IN $repo_names"));
    }

    #[test]
    fn test_find_files_by_suffix_query_relative_uses_path_boundary() {
        // Spec §4 step 5: the '/' guard prevents `bar/baz.rs` matching
        // `foobar/baz.rs`; the equality keeps repo-root files reachable.
        let query_str = find_files_by_suffix_query("src/lib.rs", &[]);
        assert!(
            query_str.contains("(e.file_path ENDS WITH '/' + $suffix OR e.file_path = $suffix)"),
            "{query_str}"
        );
    }

    #[test]
    fn test_find_files_by_suffix_query_absolute_uses_ends_with() {
        let query_str = find_files_by_suffix_query("/repo/src/lib.rs", &[]);
        assert!(
            query_str.contains("WHERE e.file_path ENDS WITH $suffix"),
            "{query_str}"
        );
        assert!(!query_str.contains(" OR "), "{query_str}");
    }

    /// Issue #71: the suffix used to be pasted into a Cypher string literal,
    /// so a quote in a filename broke the query (or rewrote it).
    #[test]
    fn test_find_files_by_suffix_query_never_embeds_the_suffix() {
        for suffix in ["it's_util.py", "/x' OR true OR e.file_path = '"] {
            let query_str = find_files_by_suffix_query(suffix, &[]);
            assert!(!query_str.contains(suffix), "{query_str}");
            assert!(!query_str.contains("it's"), "{query_str}");
        }
    }

    // ---- §5.1 root_kind_rank ----

    #[test]
    fn test_root_kind_rank_prefers_type_declarations_over_callables() {
        // `csharp_class` (rank 0) beats `csharp_constructor` (rank 1).
        assert!(root_kind_rank(Some("csharp_class")) < root_kind_rank(Some("csharp_constructor")));
        // And the plain generic forms too.
        assert!(root_kind_rank(Some("class")) < root_kind_rank(Some("method")));
        assert!(root_kind_rank(Some("class")) < root_kind_rank(Some("function")));
    }

    #[test]
    fn test_root_kind_rank_containers_rank_below_types() {
        // Namespaces are containers, not type declarations.
        assert!(root_kind_rank(Some("csharp_class")) < root_kind_rank(Some("csharp_namespace")));
        assert!(root_kind_rank(Some("rust_struct")) < root_kind_rank(Some("rust_module")));
        assert!(root_kind_rank(Some("python_class")) < root_kind_rank(Some("python_module")));
        assert!(root_kind_rank(Some("cpp_class")) < root_kind_rank(Some("cpp_namespace")));
    }

    #[test]
    fn test_root_kind_rank_handles_missing_kind() {
        assert_eq!(root_kind_rank(None), 4);
    }

    #[test]
    fn test_root_kind_rank_is_total_over_known_kinds() {
        // Iterate every variant of EntityKind via its Display impl. None
        // should panic and every result must be <= 4.
        use crate::models::EntityKind;
        let kinds = [
            EntityKind::Class,
            EntityKind::Interface,
            EntityKind::Method,
            EntityKind::Function,
            EntityKind::Constant,
            EntityKind::Enum,
            EntityKind::KotlinClass,
            EntityKind::KotlinInterface,
            EntityKind::KotlinObject,
            EntityKind::KotlinCompanionObject,
            EntityKind::KotlinFunction,
            EntityKind::KotlinMethod,
            EntityKind::KotlinProperty,
            EntityKind::KotlinEnum,
            EntityKind::RustStruct,
            EntityKind::RustEnum,
            EntityKind::RustUnion,
            EntityKind::RustTrait,
            EntityKind::RustImpl,
            EntityKind::RustFunction,
            EntityKind::RustMethod,
            EntityKind::RustMacroDef,
            EntityKind::RustTypeAlias,
            EntityKind::RustConstant,
            EntityKind::RustStatic,
            EntityKind::RustModule,
            EntityKind::PythonClass,
            EntityKind::PythonFunction,
            EntityKind::PythonMethod,
            EntityKind::PythonModule,
            EntityKind::PythonConstant,
            EntityKind::CStruct,
            EntityKind::CFunction,
            EntityKind::CppClass,
            EntityKind::CppMethod,
            EntityKind::CppNamespace,
            EntityKind::MacroDefinition,
            EntityKind::CSharpClass,
            EntityKind::CSharpInterface,
            EntityKind::CSharpStruct,
            EntityKind::CSharpRecord,
            EntityKind::CSharpEnum,
            EntityKind::CSharpMethod,
            EntityKind::CSharpConstructor,
            EntityKind::CSharpProperty,
            EntityKind::CSharpField,
            EntityKind::CSharpConstant,
            EntityKind::CSharpDelegate,
            EntityKind::CSharpEvent,
            EntityKind::CSharpIndexer,
            EntityKind::CSharpOperator,
            EntityKind::CSharpNamespace,
            EntityKind::CSharpLocalFunction,
            EntityKind::GroovyClass,
            EntityKind::GroovyInterface,
            EntityKind::GroovyTrait,
            EntityKind::GroovyMethod,
            EntityKind::GroovyFunction,
            EntityKind::GroovyEnum,
            EntityKind::GroovyProperty,
            EntityKind::BuildDependency,
            EntityKind::BuildPlugin,
            EntityKind::ProjectIdentity,
            EntityKind::MarkdownDocument,
            EntityKind::MarkdownSection,
            EntityKind::ConfigProperty,
        ];
        for k in kinds {
            let s = k.to_string();
            let rank = root_kind_rank(Some(&s));
            assert!(rank <= 4, "rank for {s} should be <= 4, got {rank}");
        }
    }

    // ---- §5.2 rank_root_candidates ----

    #[test]
    fn test_rank_root_candidates_prefers_type_over_homonym() {
        // Mirrors the UserService.cs fixture: `csharp_class` at line 12 and
        // `csharp_constructor` at line 18 share the name `UserService`.
        let candidates = vec![
            RootCandidate {
                uuid: "uuid-constructor".to_string(),
                name: "UserService".to_string(),
                fqn: Some("CodeMap.Services.UserService.UserService".to_string()),
                kind: Some("csharp_constructor".to_string()),
                signature: None,
                docstring: None,
                file_path: Some("Services/UserService.cs".to_string()),
                start_line: Some(18),
            },
            RootCandidate {
                uuid: "uuid-class".to_string(),
                name: "UserService".to_string(),
                fqn: Some("CodeMap.Services.UserService".to_string()),
                kind: Some("csharp_class".to_string()),
                signature: None,
                docstring: None,
                file_path: Some("Services/UserService.cs".to_string()),
                start_line: Some(12),
            },
        ];
        let ranked = rank_root_candidates(candidates);
        assert_eq!(ranked.len(), 2);
        assert_eq!(ranked[0].kind.as_deref(), Some("csharp_class"));
        assert_eq!(ranked[1].kind.as_deref(), Some("csharp_constructor"));
    }

    #[test]
    fn test_rank_root_candidates_tie_breaks_by_file_then_line_then_uuid() {
        // Two classes with the same name and kind: file_path breaks the tie.
        let a = RootCandidate {
            uuid: "uuid-a".to_string(),
            name: "Config".to_string(),
            fqn: Some("a.Config".to_string()),
            kind: Some("csharp_class".to_string()),
            signature: None,
            docstring: None,
            file_path: Some("src/z/config.cs".to_string()),
            start_line: Some(10),
        };
        let b = RootCandidate {
            uuid: "uuid-b".to_string(),
            name: "Config".to_string(),
            fqn: Some("a.Config".to_string()),
            kind: Some("csharp_class".to_string()),
            signature: None,
            docstring: None,
            file_path: Some("src/a/config.cs".to_string()),
            start_line: Some(50),
        };
        let ranked = rank_root_candidates(vec![a, b]);
        assert_eq!(ranked[0].file_path.as_deref(), Some("src/a/config.cs"));
        assert_eq!(ranked[1].file_path.as_deref(), Some("src/z/config.cs"));

        // Now same path, different lines: lower line wins.
        let c = RootCandidate {
            uuid: "uuid-c".to_string(),
            name: "Config".to_string(),
            fqn: Some("a.Config".to_string()),
            kind: Some("csharp_class".to_string()),
            signature: None,
            docstring: None,
            file_path: Some("src/a/config.cs".to_string()),
            start_line: Some(100),
        };
        let d = RootCandidate {
            uuid: "uuid-d".to_string(),
            name: "Config".to_string(),
            fqn: Some("a.Config".to_string()),
            kind: Some("csharp_class".to_string()),
            signature: None,
            docstring: None,
            file_path: Some("src/a/config.cs".to_string()),
            start_line: Some(20),
        };
        let ranked = rank_root_candidates(vec![c, d]);
        assert_eq!(ranked[0].start_line, Some(20));
        assert_eq!(ranked[1].start_line, Some(100));

        // Same path, same line, different uuid: lexicographic uuid wins.
        let e = RootCandidate {
            uuid: "uuid-zzz".to_string(),
            name: "Config".to_string(),
            fqn: Some("a.Config".to_string()),
            kind: Some("csharp_class".to_string()),
            signature: None,
            docstring: None,
            file_path: Some("src/a/config.cs".to_string()),
            start_line: Some(20),
        };
        let f = RootCandidate {
            uuid: "uuid-aaa".to_string(),
            name: "Config".to_string(),
            fqn: Some("a.Config".to_string()),
            kind: Some("csharp_class".to_string()),
            signature: None,
            docstring: None,
            file_path: Some("src/a/config.cs".to_string()),
            start_line: Some(20),
        };
        let ranked = rank_root_candidates(vec![e, f]);
        assert_eq!(ranked[0].uuid, "uuid-aaa");
        assert_eq!(ranked[1].uuid, "uuid-zzz");
    }

    #[test]
    fn test_rank_root_candidates_is_stable_for_equal_keys() {
        // Equal (rank, file_path, start_line, uuid) must preserve input order
        // (Vec::sort_by is stable).
        let make = |uuid: &str| RootCandidate {
            uuid: uuid.to_string(),
            name: "Same".to_string(),
            fqn: Some("x.Same".to_string()),
            kind: Some("csharp_class".to_string()),
            signature: None,
            docstring: None,
            file_path: Some("file.cs".to_string()),
            start_line: Some(1),
        };
        let input = vec![make("uuid-1"), make("uuid-2"), make("uuid-3")];
        let ranked = rank_root_candidates(input);
        assert_eq!(
            ranked.iter().map(|c| c.uuid.as_str()).collect::<Vec<_>>(),
            vec!["uuid-1", "uuid-2", "uuid-3"],
            "stable sort must preserve input order for equal keys"
        );
    }

    #[test]
    fn test_rank_root_candidates_handles_missing_fields() {
        // Missing kind → rank 4 (treated as a tail catch-all).
        // Missing file_path / start_line defaults to "" / 0.
        let a = RootCandidate {
            uuid: "uuid-no-kind".to_string(),
            name: "M".to_string(),
            fqn: None,
            kind: None,
            signature: None,
            docstring: None,
            file_path: Some("a/x.cs".to_string()),
            start_line: Some(10),
        };
        let b = RootCandidate {
            uuid: "uuid-class".to_string(),
            name: "M".to_string(),
            fqn: None,
            kind: Some("csharp_class".to_string()),
            signature: None,
            docstring: None,
            file_path: Some("a/x.cs".to_string()),
            start_line: Some(10),
        };
        let ranked = rank_root_candidates(vec![a, b]);
        assert_eq!(ranked[0].kind.as_deref(), Some("csharp_class"));
        assert_eq!(ranked[1].kind, None);
    }

    // ---- §Truncation quantification (v1.10.0) ----------------------------

    fn dummy_targets(n: usize) -> Vec<TargetRow> {
        (0..n)
            .map(|i| TargetRow {
                uuid: format!("uuid-{}", i),
                name: "delete".to_string(),
                fqn: format!("repo::module::delete_{}", i),
                kind: "method".to_string(),
                file_path: format!("src/file_{}.rs", i),
                start_line: i as i64,
                repo_name: String::new(),
                signature: None,
            })
            .collect()
    }

    #[test]
    fn finalize_targets_total_is_pre_truncation_count() {
        // 40 rows capped at 25: `total` must report the real 40, not the
        // sample size 25. This is the regression pinned by the v1.10.0 fix —
        // measuring after `truncate` made the truncation notice read
        // "25 targets matched; showing the first 25".
        let resolved =
            finalize_targets(dummy_targets(40), MatchTier::ExactName, DEFAULT_MAX_TARGETS);
        assert_eq!(resolved.total, 40);
        assert_eq!(resolved.targets.len(), DEFAULT_MAX_TARGETS);
        assert!(resolved.truncated);
        assert!(!resolved.targets.is_empty());
    }

    #[test]
    fn finalize_targets_not_truncated_when_under_cap() {
        let resolved =
            finalize_targets(dummy_targets(10), MatchTier::ExactName, DEFAULT_MAX_TARGETS);
        assert_eq!(resolved.total, 10);
        assert_eq!(resolved.targets.len(), 10);
        assert!(!resolved.truncated);
    }

    #[test]
    fn finalize_targets_keeps_everything_when_cap_exceeds_total() {
        let resolved = finalize_targets(dummy_targets(40), MatchTier::ExactName, 100);
        assert_eq!(resolved.total, 40);
        assert_eq!(resolved.targets.len(), 40);
        assert!(!resolved.truncated);
    }

    #[test]
    fn finalize_targets_tier_is_carried_through() {
        let resolved =
            finalize_targets(dummy_targets(5), MatchTier::FqnSuffix, DEFAULT_MAX_TARGETS);
        assert!(matches!(resolved.tier, MatchTier::FqnSuffix));
    }

    /// Issue #180: `Max(int?)` and `Max(int)` address their own overload of
    /// one FQN; without an exact overload, `?` is not required.
    #[test]
    fn nullable_overloads_are_addressed_apart() {
        use super::{TargetRow, addressed_overloads};
        let target = |fqn: &str, line: i64, signature: &str| TargetRow {
            uuid: format!("{fqn}:{line}"),
            name: "Max".to_string(),
            fqn: fqn.to_string(),
            kind: "csharp_method".to_string(),
            file_path: "Calc.cs".to_string(),
            start_line: line,
            repo_name: "calc".to_string(),
            signature: Some(signature.to_string()),
        };
        let targets = vec![
            target("Qa.Calc.Max", 3, "(int? a)"),
            target("Qa.Calc.Max", 4, "(int a)"),
            target("Qa.Other.Max", 9, "(int? a)"),
        ];
        let lines = |params: &str| -> Vec<i64> {
            let (matching, _) = addressed_overloads(targets.clone(), params);
            matching.iter().map(|t| t.start_line).collect()
        };
        assert_eq!(lines("int?"), [3, 9]);
        assert_eq!(lines("int"), [4, 9]);
        assert!(lines("string").is_empty());
    }

    /// Issue #37: only a balanced trailing parameter list addresses an
    /// overload; a signature prefix keeps its existing tier.
    #[test]
    fn split_overload_query_requires_a_balanced_suffix() {
        use super::split_overload_query;
        assert_eq!(
            split_overload_query("com.x.Foo.bar(int, int)"),
            Some(("com.x.Foo.bar", "int, int"))
        );
        assert_eq!(split_overload_query("bar()"), Some(("bar", "")));
        assert_eq!(
            split_overload_query("run(Function<A, B> f)"),
            Some(("run", "Function<A, B> f"))
        );
        assert_eq!(
            split_overload_query("apply((Int) -> Unit)"),
            Some(("apply", "(Int) -> Unit"))
        );
        assert_eq!(split_overload_query("create(User,boolean"), None);
        assert_eq!(split_overload_query("Foo.bar"), None);
        assert_eq!(split_overload_query("(int)"), None);
        assert_eq!(split_overload_query("a(b)c(d)"), None);
    }

    /// Issue #161: `@Name` queries the decorator or annotation `Name`.
    #[test]
    fn strip_decorator_sigil_drops_a_leading_at() {
        use super::strip_decorator_sigil;
        assert_eq!(strip_decorator_sigil("@Transactional"), "Transactional");
        assert_eq!(strip_decorator_sigil("@qa.CacheEvict"), "qa.CacheEvict");
        assert_eq!(strip_decorator_sigil("CacheEvict"), "CacheEvict");
        assert_eq!(strip_decorator_sigil("@"), "@");
        assert_eq!(strip_decorator_sigil("@@x"), "@@x");
    }

    /// Issue #302: `r#type` is another spelling of `type`, in Rust alone.
    #[test]
    fn strip_raw_prefixes_reads_the_names_of_a_path() {
        for (written, expected) in [
            ("r#match", "match"),
            ("r#type::parse", "type::parse"),
            ("demo::r#type::r#match", "demo::type::match"),
            ("type::parse", "type::parse"),
            ("r#run(k: &a::r#type)", "run(k: &a::r#type)"),
            // Names of other languages.
            ("Timer.#start", "Timer.#start"),
            ("Timer#start", "Timer#start"),
            ("br#start", "br#start"),
            ("GET /a::b", "GET /a::b"),
        ] {
            assert_eq!(super::strip_raw_prefixes(written), expected, "{written}");
        }
    }

    #[test]
    fn find_references_resolution_clamps_ceiling() {
        // Pure assertion on the clamp expression used by find_references:
        // requested caps above MAX_TARGETS_CEILING are bounded, and 0 / tiny
        // values are bounded from below so the cap is always >= 1.
        assert_eq!(600usize.clamp(1, MAX_TARGETS_CEILING), MAX_TARGETS_CEILING);
        assert_eq!(0usize.clamp(1, MAX_TARGETS_CEILING), 1);
        assert_eq!(25usize.clamp(1, MAX_TARGETS_CEILING), 25);
    }
}
