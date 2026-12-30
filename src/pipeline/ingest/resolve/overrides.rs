//! Method-level `OVERRIDES` linking for override-capable languages
//! (Java, Kotlin, Groovy, C#).
//!
//! knot models inheritance only at the type level (`EXTENDS` / `IMPLEMENTS`).
//! This pass adds an additive, method-granular edge
//! `subtype.method -[OVERRIDES]-> supertype.method` so that reverse-dependency
//! queries can surface the relationship between an interface/superclass method
//! and its implementations/overrides.
//!
//! Design:
//! - **Additive only** — never mutates or removes existing entities/edges.
//! - **Override-capable guard** — a file-extension guard plus a kind
//!   allowlist. The generic `Class`/`Interface`/`Method` kinds are shared
//!   with TypeScript, so the extension guard is what keeps non-participating
//!   languages at zero `OVERRIDES` edges. C# joins the guard via dedicated
//!   `CSharp*` kinds and the `.cs` extension.
//! - **Nearest-declaration linking** — each method links only to the nearest
//!   declaration(s) of the same name walking up its type hierarchy. Full
//!   transitive visibility is resolved at query time with variable-length
//!   Cypher (`-[:OVERRIDES*1..]->`).
//! - **Overload-aware matching** — same-named declarations are filtered by
//!   arity and parameter types parsed from the raw signatures (see
//!   [`params`]); when several survive, the most specific wins. Methods
//!   without a parseable signature (e.g. synthetic Groovy accessors) fall back
//!   to name-only matching.
//! - **Batch plus graph context** — links the methods of the batch to the
//!   supertype declarations of the batch and, when indexing, to those of the
//!   supertypes outside it read from the graph (issue #61), so re-indexing a
//!   class alone keeps its edges to an unchanged interface, and a class
//!   implementing the interface of a library, indexed as a dependency, has
//!   its edges too (issue #224). Edges from an
//!   unchanged subtype into a re-indexed supertype are restored, not
//!   recomputed: a method added to the supertype gains no edge from it
//!   until the subtype is re-indexed.

mod params;

use std::collections::{HashMap, HashSet};

use uuid::Uuid;

use super::projects::Projects;
use crate::db::graph::{EntityMappings, OutsideDeclaration};
use crate::models::{EntityKind, RelationshipType, ResolutionEntity};

pub(super) use params::DeclaredArity;
pub(crate) use params::{
    AddressMatch, extended_type, overload_params, params_address, same_parameter_types,
};
use params::{ParamList, match_params};
use params::{declared_arity, last_param_is_array};

/// A method declared by an override-capable type.
#[derive(Clone)]
struct MethodEntry<'a> {
    name: &'a str,
    uuid: Uuid,
    idx: usize,
    /// Parsed parameter list; `None` when the signature is absent or unreadable.
    params: Option<ParamList>,
    /// The simple name of the interface a C# explicit implementation names
    /// (`void IStore.Save(int x)` → `IStore`), the only one it implements.
    explicit_interface: Option<String>,
}

/// The simple name of the interface a C# explicit implementation is written
/// with, as its signature carries it (`IStore.Save(int x)`,
/// `Qa.IStore<Qa.User>.Save(Qa.User u)` → `IStore`); `None` for a signature
/// starting at its parameter list (issue #158).
fn explicit_interface(signature: &str, method_name: &str) -> Option<String> {
    let (qualifier, _) = signature.split_once(&format!(".{method_name}("))?;
    if qualifier.contains('(') {
        return None;
    }
    let mut depth = 0usize;
    let unparameterized: String = qualifier
        .chars()
        .filter(|&c| match c {
            '<' => {
                depth += 1;
                false
            }
            '>' => {
                depth = depth.saturating_sub(1);
                false
            }
            _ => depth == 0,
        })
        .collect();
    let simple = unparameterized
        .rsplit(['.', ':'])
        .next()
        .map(str::trim)
        .filter(|name| !name.is_empty())?;
    Some(simple.to_string())
}

/// Source file extensions of override-capable languages. The guard is
/// applied FIRST to every entity; this is what excludes TypeScript, which
/// shares the generic `Class`/`Interface`/`Method` kinds.
const OVERRIDE_CAPABLE_EXTENSIONS: &[&str] =
    &[".java", ".kt", ".kts", ".groovy", ".gvy", ".gradle", ".cs"];

/// Groovy source extensions: default parameter values compile to one overload
/// per omittable parameter, so a declaration answers for several arities.
const DEFAULTS_EXPAND_ARITY_EXTENSIONS: &[&str] = &[".groovy", ".gvy", ".gradle"];

/// Kotlin source extensions: their signatures name JVM types the Kotlin way
/// (`Int`, `IntArray`), which Java and Groovy spell differently.
const KOTLIN_EXTENSIONS: &[&str] = &[".kt", ".kts"];

fn has_extension(file_path: &str, extensions: &[&str]) -> bool {
    extensions.iter().any(|ext| file_path.ends_with(ext))
}

/// JavaScript sources: a call may pass fewer arguments than declared (the
/// rest are `undefined`) or more (they are ignored), so arity never rules a
/// call target out.
const JAVASCRIPT_EXTENSIONS: &[&str] = &[".js", ".mjs", ".cjs", ".jsx"];

/// Whether the argument count of a call written in `file_path` constrains
/// its target (issue #38). False for JavaScript.
pub(super) fn call_arity_is_binding(file_path: &str) -> bool {
    !has_extension(file_path, JAVASCRIPT_EXTENSIONS)
}

/// The call-site arity of a method declared in `file_path`, with the
/// language rules [`declared_arity`] cannot see from the signature alone:
/// JavaScript parameters are all optional, and a trailing Groovy array
/// parameter accepts varargs.
pub(super) fn declared_call_arity(
    signature: &str,
    method_name: &str,
    file_path: &str,
) -> DeclaredArity {
    if !call_arity_is_binding(file_path) {
        return DeclaredArity::Variable;
    }
    if has_extension(file_path, DEFAULTS_EXPAND_ARITY_EXTENSIONS)
        && last_param_is_array(signature, method_name)
    {
        return DeclaredArity::Variable;
    }
    declared_arity(signature, method_name)
}

/// Returns `true` if the file path ends in an override-capable extension.
fn is_override_capable_file(file_path: &str) -> bool {
    has_extension(file_path, OVERRIDE_CAPABLE_EXTENSIONS)
}

/// Whether overloads declared in `file_path` span the class hierarchy, so a
/// call may bind to an inherited overload rather than the receiver's own
/// same-named method. True for the override-capable languages (Java, Kotlin,
/// Groovy, C#); in TypeScript a subclass method replaces the inherited one.
pub(super) fn overloads_span_hierarchy(file_path: &str) -> bool {
    is_override_capable_file(file_path)
}

/// Method-like kinds that can override/implement a supertype method.
///
/// `KotlinFunction` is intentionally excluded: top-level and extension
/// functions are statically dispatched and cannot override. `CSharpProperty`
/// is included because C# properties can be `virtual`/`override`.
fn is_override_capable_method(kind: &EntityKind) -> bool {
    matches!(
        kind,
        EntityKind::Method
            | EntityKind::KotlinMethod
            | EntityKind::GroovyMethod
            | EntityKind::CSharpMethod
            | EntityKind::CSharpProperty
    )
}

/// Type-like kinds that can declare overridable methods and participate in
/// an inheritance hierarchy (includes Kotlin objects/companions, enums, and
/// the C# type kinds).
fn is_override_capable_type(kind: &EntityKind) -> bool {
    matches!(
        kind,
        EntityKind::Class
            | EntityKind::Interface
            | EntityKind::Enum
            | EntityKind::KotlinClass
            | EntityKind::KotlinInterface
            | EntityKind::KotlinEnum
            | EntityKind::KotlinObject
            | EntityKind::KotlinCompanionObject
            | EntityKind::GroovyClass
            | EntityKind::GroovyInterface
            | EntityKind::GroovyTrait
            | EntityKind::GroovyEnum
            | EntityKind::CSharpClass
            | EntityKind::CSharpInterface
            | EntityKind::CSharpStruct
            | EntityKind::CSharpRecord
            | EntityKind::CSharpEnum
    )
}

/// Strips a method FQN down to its enclosing type FQN.
///
/// All override-capable parsers emit `method_fqn == type_fqn + "." + method_name`
/// (including nested classes `Outer.Inner.method` and Kotlin anonymous objects
/// `Foo.bar.<anonymous@30>.foo`). Returns `None` for top-level entities with no
/// enclosing type (e.g. a method FQN equal to its own name).
fn enclosing_type_fqn<'a>(method_fqn: &'a str, method_name: &str) -> Option<&'a str> {
    // Prefer stripping the exact ".<method_name>" suffix (robust for names that
    // themselves contain dots, though method names in these languages do not).
    if let Some(prefix) = method_fqn.strip_suffix(method_name)
        && let Some(without_dot) = prefix.strip_suffix('.')
        && !without_dot.is_empty()
    {
        return Some(without_dot);
    }
    // Fallback: strip the last dot-delimited segment.
    let idx = method_fqn.rfind('.')?;
    if idx == 0 {
        return None;
    }
    Some(&method_fqn[..idx])
}

/// Returns `true` if a method-like entity is a constructor and must be excluded.
///
/// Uses the name-based heuristic that covers all supported parsers: the method name
/// equals its enclosing type's name, or equals `<init>`.
fn is_constructor(method_name: &str, enclosing_type_name: &str) -> bool {
    method_name == "<init>" || method_name == enclosing_type_name
}

const CSHARP_EXTENSIONS: &[&str] = &[".cs"];

/// Where a type is declared, among those of its FQN: in a file or, in C#, where
/// the parts of a `partial` type are one type (issue #195), in a project.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Place<'a> {
    File(&'a str),
    /// The directory of the project, none for one of another repository, whose
    /// projects are not told apart.
    Project(&'a str),
    /// The files under no project, each of which any of them may compile.
    NoProject,
}

/// An entity of the batch or of its context, with its repository.
#[derive(Clone, Copy)]
struct Declared<'a> {
    repo_name: &'a str,
    entity: &'a ResolutionEntity,
    place: Place<'a>,
}

/// What tells a type from the others: its repository, its FQN and its place.
type TypeKey<'a> = (&'a str, &'a str, Place<'a>);

impl<'a> Declared<'a> {
    /// `entity`, of the repository `repo_name`, whose projects are `projects`
    /// when they are known.
    fn new(repo_name: &'a str, entity: &'a ResolutionEntity, projects: Option<&Projects>) -> Self {
        let file = entity.file_path.as_str();
        let place = if !has_extension(file, CSHARP_EXTENSIONS) {
            Place::File(file)
        } else if let Some(projects) = projects {
            let project = projects.csharp_project_of(file);
            project.map_or(Place::NoProject, Place::Project)
        } else {
            Place::Project("")
        };
        Self {
            repo_name,
            entity,
            place,
        }
    }

    /// The key of the type `fqn`, declared where this entity is.
    fn type_key(&self, fqn: &'a str) -> TypeKey<'a> {
        (self.repo_name, fqn, self.place)
    }
}

/// The entity standing for each type, any of the parts of a partial one, and
/// the index of every entity.
fn build_type_index<'a>(
    entities: &[Declared<'a>],
) -> (HashMap<TypeKey<'a>, Uuid>, HashMap<Uuid, usize>) {
    let mut types = HashMap::new();
    let mut uuid_to_index = HashMap::new();
    for (idx, declared) in entities.iter().enumerate() {
        let e = declared.entity;
        uuid_to_index.insert(e.uuid, idx);
        if is_override_capable_file(&e.file_path) && is_override_capable_type(&e.kind) {
            types.entry(declared.type_key(&e.fqn)).or_insert(e.uuid);
        }
    }
    (types, uuid_to_index)
}

type HierarchyMaps<'a> = (
    HashMap<Uuid, Vec<Uuid>>,
    HashMap<Uuid, Vec<MethodEntry<'a>>>,
);

fn collect_hierarchy<'a>(
    entities: &[Declared<'a>],
    types: &HashMap<TypeKey<'a>, Uuid>,
    uuid_to_index: &HashMap<Uuid, usize>,
) -> HierarchyMaps<'a> {
    let mut supertypes: HashMap<Uuid, Vec<Uuid>> = HashMap::new();
    let mut methods_by_type: HashMap<Uuid, Vec<MethodEntry<'_>>> = HashMap::new();
    // The entity standing for the type `uuid` is a part of.
    let whole = |uuid: Uuid| {
        uuid_to_index
            .get(&uuid)
            .map(|&idx| entities[idx])
            .and_then(|part| types.get(&part.type_key(&part.entity.fqn)))
            .copied()
            .unwrap_or(uuid)
    };

    for (idx, declared) in entities.iter().enumerate() {
        let e = declared.entity;
        if !is_override_capable_file(&e.file_path) {
            continue;
        }

        if is_override_capable_type(&e.kind) {
            let parents: Vec<Uuid> = e
                .relationships
                .iter()
                .filter(|(_, rel)| {
                    matches!(
                        rel,
                        RelationshipType::Extends | RelationshipType::Implements
                    )
                })
                .map(|(uuid, _)| whole(*uuid))
                .collect();
            if !parents.is_empty() {
                supertypes.entry(whole(e.uuid)).or_default().extend(parents);
            }
        } else if is_override_capable_method(&e.kind) {
            let Some(type_fqn) = enclosing_type_fqn(&e.fqn, &e.name) else {
                continue;
            };
            let Some(&type_uuid) = types.get(&declared.type_key(type_fqn)) else {
                continue;
            };
            if let Some(&type_idx) = uuid_to_index.get(&type_uuid)
                && is_constructor(&e.name, &entities[type_idx].entity.name)
            {
                continue;
            }
            let params = e.signature.as_deref().and_then(|sig| {
                ParamList::parse(
                    sig,
                    &e.name,
                    has_extension(&e.file_path, DEFAULTS_EXPAND_ARITY_EXTENSIONS),
                )
                .map(|list| list.with_kotlin_names(has_extension(&e.file_path, KOTLIN_EXTENSIONS)))
            });
            let explicit_interface = e
                .signature
                .as_deref()
                .filter(|_| has_extension(&e.file_path, CSHARP_EXTENSIONS))
                .and_then(|sig| explicit_interface(sig, &e.name));
            methods_by_type
                .entry(type_uuid)
                .or_default()
                .push(MethodEntry {
                    name: e.name.as_str(),
                    uuid: e.uuid,
                    idx,
                    params,
                    explicit_interface,
                });
        }
    }
    add_parts_of_no_project(
        entities,
        types,
        uuid_to_index,
        &mut supertypes,
        &mut methods_by_type,
    );
    (supertypes, methods_by_type)
}

/// Gives each type a C# project declares what the files of no project declare
/// of it, a `partial` type having parts in both, unless it has it too: such a
/// file may be a copy of one of the project.
fn add_parts_of_no_project<'a>(
    entities: &[Declared<'a>],
    types: &HashMap<TypeKey<'a>, Uuid>,
    uuid_to_index: &HashMap<Uuid, usize>,
    supertypes: &mut HashMap<Uuid, Vec<Uuid>>,
    methods_by_type: &mut HashMap<Uuid, Vec<MethodEntry<'a>>>,
) {
    let fqn = |uuid: &Uuid| {
        uuid_to_index
            .get(uuid)
            .map(|&idx| &entities[idx].entity.fqn)
    };
    let in_projects = types
        .iter()
        .filter(|((.., place), _)| matches!(place, Place::Project(_)));
    for ((repo_name, type_fqn, _), whole) in in_projects {
        let Some(part) = types.get(&(*repo_name, *type_fqn, Place::NoProject)) else {
            continue;
        };
        let mut inherited = supertypes.get(part).cloned().unwrap_or_default();
        let known = supertypes.entry(*whole).or_default();
        inherited.retain(|added| known.iter().all(|known| fqn(known) != fqn(added)));
        known.extend(inherited);

        let mut declared = methods_by_type.get(part).cloned().unwrap_or_default();
        let known = methods_by_type.entry(*whole).or_default();
        declared.retain(|added| {
            let is_same =
                |known: &MethodEntry<'_>| known.name == added.name && known.params == added.params;
            !known.iter().any(is_same)
        });
        known.extend(declared);
    }
}

/// The declarations of type `s` that `method` can override: same name, and —
/// when both signatures were parsed — compatible arity and parameter types.
/// Among the compatible declarations only the most specific ones are kept.
/// Declarations whose signature could not be compared are a fallback used only
/// when no comparable declaration matches.
fn declared_methods(
    methods_by_type: &HashMap<Uuid, Vec<MethodEntry<'_>>>,
    s: Uuid,
    method: &MethodEntry<'_>,
) -> Vec<Uuid> {
    let Some(candidates) = methods_by_type.get(&s) else {
        return Vec::new();
    };
    let mut best_score = None;
    let mut best = Vec::new();
    let mut uncomparable = Vec::new();
    for candidate in candidates.iter().filter(|c| c.name == method.name) {
        let (Some(sub), Some(sup)) = (&method.params, &candidate.params) else {
            uncomparable.push(candidate.uuid);
            continue;
        };
        let Some(score) = match_params(sub, sup) else {
            continue;
        };
        if best_score.is_none_or(|b| score > b) {
            best_score = Some(score);
            best.clear();
        }
        if best_score == Some(score) {
            best.push(candidate.uuid);
        }
    }
    if best.is_empty() { uncomparable } else { best }
}

/// The nearest declarations `method` of type `type_uuid` overrides, walking
/// its supertypes breadth-first. An explicit interface implementation only
/// takes the declarations of the interface it names (`type_names` gives
/// each type's simple name).
fn nearest_declarations(
    type_uuid: Uuid,
    method: &MethodEntry<'_>,
    supertypes: &HashMap<Uuid, Vec<Uuid>>,
    methods_by_type: &HashMap<Uuid, Vec<MethodEntry<'_>>>,
    type_names: &HashMap<Uuid, &str>,
) -> Vec<Uuid> {
    let mut declarations = Vec::new();
    let mut visited: HashSet<Uuid> = HashSet::new();
    visited.insert(type_uuid);
    let mut frontier: Vec<Uuid> = supertypes.get(&type_uuid).cloned().unwrap_or_default();

    while !frontier.is_empty() {
        let mut next: Vec<Uuid> = Vec::new();
        for s in frontier {
            if !visited.insert(s) {
                continue;
            }
            let named = method
                .explicit_interface
                .as_deref()
                .is_none_or(|interface| type_names.get(&s) == Some(&interface));
            let declared = if named {
                declared_methods(methods_by_type, s, method)
            } else {
                Vec::new()
            };
            if declared.is_empty() {
                if let Some(parents) = supertypes.get(&s) {
                    next.extend(parents.iter().copied());
                }
            } else {
                declarations.extend(declared);
            }
        }
        if !declarations.is_empty() {
            break;
        }
        frontier = next;
    }
    declarations
}

fn apply_override_edges(entities: &mut [ResolutionEntity], edges: Vec<(usize, Uuid)>) {
    for (idx, decl_uuid) in edges {
        let rels = &mut entities[idx].relationships;
        if !rels.contains(&(decl_uuid, RelationshipType::Overrides)) {
            rels.push((decl_uuid, RelationshipType::Overrides));
        }
    }
}

/// Adds `subtype.method -[Overrides]-> supertype.method` edges for override-capable entities.
///
/// Runs AFTER type-level `Extends`/`Implements` edges are resolved and BEFORE
/// upsert. Pure in-memory, batch-local, additive: it only pushes new
/// `RelationshipType::Overrides` tuples onto method entities' `relationships`.
pub(crate) fn link_method_overrides(entities: &mut [ResolutionEntity]) {
    let projects = Projects::of_files(entities.iter().map(|e| e.file_path.as_str()));
    link_method_overrides_with_context(entities, "", &projects, &[]);
}

/// [`link_method_overrides`], with `context` standing in for the supertypes
/// the batch of `repo_name`, whose projects are `projects`, does not hold: an
/// incremental run re-indexes a class without its unchanged interface (issue
/// #61), and that of a library is in another repository (issue #224).
/// `context` holds those types, each carrying its own supertypes as `Extends`
/// relationships, and their methods, as read from the graph. Its entities are
/// only declarations to link to: they gain no edge, and those also in the
/// batch are ignored.
pub(crate) fn link_method_overrides_with_context(
    entities: &mut [ResolutionEntity],
    repo_name: &str,
    projects: &Projects,
    context: &[OutsideDeclaration],
) {
    let edges = override_edges(entities, repo_name, projects, context);
    apply_override_edges(entities, edges);
}

/// The `(batch index, declaration)` override edges of the batch methods.
fn override_edges(
    batch: &[ResolutionEntity],
    repo_name: &str,
    projects: &Projects,
    context: &[OutsideDeclaration],
) -> Vec<(usize, Uuid)> {
    let batch_uuids: HashSet<Uuid> = batch.iter().map(|e| e.uuid).collect();
    let outside = context
        .iter()
        .filter(|outside| !batch_uuids.contains(&outside.entity.uuid))
        .map(|outside| {
            let projects = (outside.repo_name == repo_name).then_some(projects);
            Declared::new(&outside.repo_name, &outside.entity, projects)
        });
    let all: Vec<Declared<'_>> = batch
        .iter()
        .map(|entity| Declared::new(repo_name, entity, Some(projects)))
        .chain(outside)
        .collect();
    let (types, uuid_to_index) = build_type_index(&all);
    let (supertypes, methods_by_type) = collect_hierarchy(&all, &types, &uuid_to_index);
    let type_names: HashMap<Uuid, &str> = types
        .values()
        .filter_map(|uuid| Some((*uuid, all[*uuid_to_index.get(uuid)?].entity.name.as_str())))
        .collect();

    let mut edges: Vec<(usize, Uuid)> = Vec::new();
    let mut emitted: HashSet<(usize, Uuid)> = HashSet::new();

    for (&type_uuid, methods) in &methods_by_type {
        let linked: Vec<(&MethodEntry<'_>, Vec<Uuid>)> = methods
            .iter()
            .filter(|m| m.idx < batch.len())
            .map(|method| {
                let decls = nearest_declarations(
                    type_uuid,
                    method,
                    &supertypes,
                    &methods_by_type,
                    &type_names,
                );
                (method, decls)
            })
            .collect();
        // A declaration the type implements explicitly is not implemented
        // by its same-named public method too.
        let explicit: HashSet<Uuid> = linked
            .iter()
            .filter(|(method, _)| method.explicit_interface.is_some())
            .flat_map(|(_, decls)| decls.iter().copied())
            .collect();
        for (method, decls) in linked {
            for decl_uuid in decls {
                if method.explicit_interface.is_none() && explicit.contains(&decl_uuid) {
                    continue;
                }
                if emitted.insert((method.idx, decl_uuid)) {
                    edges.push((method.idx, decl_uuid));
                }
            }
        }
    }
    edges
}

/// What the graph must supply for [`link_method_overrides_with_context`]:
/// the supertypes the batch's types extend or implement but the batch does
/// not hold, and the names of the batch methods that may override one of
/// their declarations.
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct OutsideSupertypes {
    pub roots: Vec<Uuid>,
    pub method_names: Vec<String>,
}

/// The parts of the batch's C# types that it does not hold, `mappings` being
/// what the graph holds: a `partial` class may declare its base list and the
/// methods overriding those of its supertypes in different files.
pub(crate) fn parts_outside(entities: &[ResolutionEntity], mappings: &EntityMappings) -> Vec<Uuid> {
    let is_csharp = |file_path: &str| has_extension(file_path, CSHARP_EXTENSIONS);
    let types: HashSet<&str> = entities
        .iter()
        .filter(|e| is_csharp(&e.file_path) && is_override_capable_type(&e.kind))
        .map(|e| e.fqn.as_str())
        .collect();
    if types.is_empty() {
        return Vec::new();
    }
    let is_type = |uuid: &Uuid| {
        mappings
            .target_kinds
            .get(uuid)
            .is_some_and(is_override_capable_type)
    };
    let in_batch: HashSet<Uuid> = entities.iter().map(|e| e.uuid).collect();
    mappings
        .local_entities
        .iter()
        .filter(|(_, stored)| is_csharp(&stored.file_path) && types.contains(stored.fqn.as_str()))
        .map(|(uuid, _)| *uuid)
        .filter(|uuid| is_type(uuid) && !in_batch.contains(uuid))
        .collect()
}

/// The [`OutsideSupertypes`] of the batch, `parts` being its
/// [`parts_outside`]; empty when every supertype is in the batch or no batch
/// method can override.
pub(crate) fn outside_supertypes(
    entities: &[ResolutionEntity],
    parts: Vec<Uuid>,
) -> OutsideSupertypes {
    let in_batch: HashSet<Uuid> = entities.iter().map(|e| e.uuid).collect();
    let capable = || {
        entities
            .iter()
            .filter(|e| is_override_capable_file(&e.file_path))
    };
    let mut roots = parts;
    roots.extend(
        capable()
            .filter(|e| is_override_capable_type(&e.kind))
            .flat_map(|e| e.relationships.iter())
            .filter(|(uuid, rel)| {
                matches!(
                    rel,
                    RelationshipType::Extends | RelationshipType::Implements
                ) && !in_batch.contains(uuid)
            })
            .map(|(uuid, _)| *uuid),
    );
    let mut method_names: Vec<String> = capable()
        .filter(|e| is_override_capable_method(&e.kind))
        .map(|e| e.name.clone())
        .collect();
    if roots.is_empty() || method_names.is_empty() {
        return OutsideSupertypes::default();
    }
    roots.sort();
    roots.dedup();
    method_names.sort();
    method_names.dedup();
    OutsideSupertypes {
        roots,
        method_names,
    }
}

#[cfg(test)]
mod tests {
    use super::super::test_utils::mock_resolution_entity_with_kind;
    use super::*;
    use crate::models::{EntityKind, RelationshipType};

    /// Convenience: build a type entity in an override-capable file.
    fn capable_type(name: &str, fqn: &str, file: &str, kind: EntityKind) -> ResolutionEntity {
        mock_resolution_entity_with_kind(name, fqn, None, file, kind)
    }

    /// Convenience: build a method entity in an override-capable file.
    fn capable_method(name: &str, fqn: &str, file: &str, kind: EntityKind) -> ResolutionEntity {
        mock_resolution_entity_with_kind(name, fqn, None, file, kind)
    }

    /// Convenience: build a method entity carrying a parameter signature.
    fn method_with_sig(
        name: &str,
        fqn: &str,
        file: &str,
        kind: EntityKind,
        signature: &str,
    ) -> ResolutionEntity {
        let mut m = capable_method(name, fqn, file, kind);
        m.signature = Some(signature.to_string());
        m
    }

    fn has_override(e: &ResolutionEntity, target: Uuid) -> bool {
        e.relationships
            .contains(&(target, RelationshipType::Overrides))
    }

    fn override_count(e: &ResolutionEntity) -> usize {
        e.relationships
            .iter()
            .filter(|(_, r)| *r == RelationshipType::Overrides)
            .count()
    }

    /// Issue #158: the interface a C# explicit implementation's signature
    /// names, by simple name.
    #[test]
    fn explicit_interface_reads_the_signature_qualifier() {
        let cases = [
            ("IStore.Save(int x)", Some("IStore")),
            ("Qa.IStore.Save(int x)", Some("IStore")),
            ("IRepo<User>.Save(User u, bool b)", Some("IRepo")),
            ("Qa.IRepo<Qa.Pair<int, Qa.User>>.Save(int x)", Some("IRepo")),
            ("global::IStore.Save(int x)", Some("IStore")),
            ("(int x)", None),
            ("(Qa.Save(int) x)", None),
            ("Other.Find(int x)", None),
        ];
        for (signature, expected) in cases {
            assert_eq!(
                explicit_interface(signature, "Save").as_deref(),
                expected,
                "{signature}"
            );
        }
    }

    // --- Scenario A — Groovy interface implementation ---------------------
    #[test]
    fn scenario_a_groovy_interface_impl() {
        let iface = capable_type(
            "ISession",
            "nf.ISession",
            "ISession.groovy",
            EntityKind::GroovyInterface,
        );
        let iface_method = capable_method(
            "getUniqueId",
            "nf.ISession.getUniqueId",
            "ISession.groovy",
            EntityKind::GroovyMethod,
        );
        let mut cls = capable_type(
            "Session",
            "nf.Session",
            "Session.groovy",
            EntityKind::GroovyClass,
        );
        cls.relationships
            .push((iface.uuid, RelationshipType::Implements));
        let cls_method = capable_method(
            "getUniqueId",
            "nf.Session.getUniqueId",
            "Session.groovy",
            EntityKind::GroovyMethod,
        );

        let iface_method_uuid = iface_method.uuid;
        let mut entities = vec![iface, iface_method, cls, cls_method];
        link_method_overrides(&mut entities);

        // Session.getUniqueId -> ISession.getUniqueId
        assert!(has_override(&entities[3], iface_method_uuid));
        // ISession.getUniqueId has no outgoing OVERRIDES.
        assert_eq!(override_count(&entities[1]), 0);
    }

    // --- Scenario B — Java interface implementation -----------------------
    #[test]
    fn scenario_b_java_interface_impl() {
        let iface = capable_type(
            "Repository",
            "Repository",
            "Repo.java",
            EntityKind::Interface,
        );
        let iface_save = capable_method("save", "Repository.save", "Repo.java", EntityKind::Method);
        let mut cls = capable_type(
            "UserRepository",
            "UserRepository",
            "UserRepo.java",
            EntityKind::Class,
        );
        cls.relationships
            .push((iface.uuid, RelationshipType::Implements));
        let cls_save = capable_method(
            "save",
            "UserRepository.save",
            "UserRepo.java",
            EntityKind::Method,
        );

        let iface_save_uuid = iface_save.uuid;
        let mut entities = vec![iface, iface_save, cls, cls_save];
        link_method_overrides(&mut entities);

        assert!(has_override(&entities[3], iface_save_uuid));
    }

    // --- Scenario C — Kotlin superclass override --------------------------
    #[test]
    fn scenario_c_kotlin_superclass_override() {
        let base = capable_type("Base", "Base", "Base.kt", EntityKind::KotlinClass);
        let base_greet = capable_method("greet", "Base.greet", "Base.kt", EntityKind::KotlinMethod);
        let mut derived = capable_type("Derived", "Derived", "Derived.kt", EntityKind::KotlinClass);
        derived
            .relationships
            .push((base.uuid, RelationshipType::Extends));
        let derived_greet = capable_method(
            "greet",
            "Derived.greet",
            "Derived.kt",
            EntityKind::KotlinMethod,
        );

        let base_greet_uuid = base_greet.uuid;
        let mut entities = vec![base, base_greet, derived, derived_greet];
        link_method_overrides(&mut entities);

        assert!(has_override(&entities[3], base_greet_uuid));
    }

    // --- Scenario D — Multi-level hierarchy (nearest-declaration) ----------
    #[test]
    fn scenario_d_multilevel_nearest() {
        let a = capable_type("A", "A", "A.java", EntityKind::Interface);
        let a_run = capable_method("run", "A.run", "A.java", EntityKind::Method);
        let mut b = capable_type("B", "B", "B.java", EntityKind::Class);
        b.relationships.push((a.uuid, RelationshipType::Implements));
        let b_run = capable_method("run", "B.run", "B.java", EntityKind::Method);
        let mut c = capable_type("C", "C", "C.java", EntityKind::Class);
        c.relationships.push((b.uuid, RelationshipType::Extends));
        let c_run = capable_method("run", "C.run", "C.java", EntityKind::Method);

        let a_run_uuid = a_run.uuid;
        let b_run_uuid = b_run.uuid;
        let mut entities = vec![a, a_run, b, b_run, c, c_run];
        link_method_overrides(&mut entities);

        // C.run -> B.run (nearest only), NOT A.run.
        assert!(has_override(&entities[5], b_run_uuid));
        assert!(!has_override(&entities[5], a_run_uuid));
        assert_eq!(override_count(&entities[5]), 1);
        // B.run -> A.run.
        assert!(has_override(&entities[3], a_run_uuid));
    }

    // --- Scenario D2 — Skipped intermediate declaration (walk-through) -----
    #[test]
    fn scenario_d2_walk_through() {
        let a = capable_type("A", "A", "A.java", EntityKind::Interface);
        let a_run = capable_method("run", "A.run", "A.java", EntityKind::Method);
        // B implements A, but does NOT declare run.
        let mut b = capable_type("B", "B", "B.java", EntityKind::Class);
        b.relationships.push((a.uuid, RelationshipType::Implements));
        let mut c = capable_type("C", "C", "C.java", EntityKind::Class);
        c.relationships.push((b.uuid, RelationshipType::Extends));
        let c_run = capable_method("run", "C.run", "C.java", EntityKind::Method);

        let a_run_uuid = a_run.uuid;
        let mut entities = vec![a, a_run, b, c, c_run];
        link_method_overrides(&mut entities);

        // C.run -> A.run (B walked through transparently).
        assert!(has_override(&entities[4], a_run_uuid));
        assert_eq!(override_count(&entities[4]), 1);
    }

    // --- Scenario E — Diamond / cycle safety ------------------------------
    #[test]
    fn scenario_e_diamond_all_declare() {
        let top = capable_type("Top", "Top", "Top.java", EntityKind::Interface);
        let top_f = capable_method("f", "Top.f", "Top.java", EntityKind::Method);
        let mut left = capable_type("Left", "Left", "Left.java", EntityKind::Interface);
        left.relationships
            .push((top.uuid, RelationshipType::Extends));
        let left_f = capable_method("f", "Left.f", "Left.java", EntityKind::Method);
        let mut right = capable_type("Right", "Right", "Right.java", EntityKind::Interface);
        right
            .relationships
            .push((top.uuid, RelationshipType::Extends));
        let right_f = capable_method("f", "Right.f", "Right.java", EntityKind::Method);
        let mut impl_ = capable_type("Impl", "Impl", "Impl.java", EntityKind::Class);
        impl_
            .relationships
            .push((left.uuid, RelationshipType::Implements));
        impl_
            .relationships
            .push((right.uuid, RelationshipType::Implements));
        let impl_f = capable_method("f", "Impl.f", "Impl.java", EntityKind::Method);

        let top_f_uuid = top_f.uuid;
        let left_f_uuid = left_f.uuid;
        let right_f_uuid = right_f.uuid;
        let mut entities = vec![top, top_f, left, left_f, right, right_f, impl_, impl_f];
        link_method_overrides(&mut entities);

        // Impl.f -> Left.f and Right.f (nearest per path), not Top.f.
        let impl_f_e = &entities[7];
        assert!(has_override(impl_f_e, left_f_uuid));
        assert!(has_override(impl_f_e, right_f_uuid));
        assert!(!has_override(impl_f_e, top_f_uuid));
        assert_eq!(override_count(impl_f_e), 2);
        // Left.f -> Top.f, Right.f -> Top.f.
        assert!(has_override(&entities[3], top_f_uuid));
        assert!(has_override(&entities[5], top_f_uuid));
    }

    #[test]
    fn scenario_e_diamond_dedup_converging() {
        // Left/Right do NOT declare f -> Impl.f -> Top.f exactly once.
        let top = capable_type("Top", "Top", "Top.java", EntityKind::Interface);
        let top_f = capable_method("f", "Top.f", "Top.java", EntityKind::Method);
        let mut left = capable_type("Left", "Left", "Left.java", EntityKind::Interface);
        left.relationships
            .push((top.uuid, RelationshipType::Extends));
        let mut right = capable_type("Right", "Right", "Right.java", EntityKind::Interface);
        right
            .relationships
            .push((top.uuid, RelationshipType::Extends));
        let mut impl_ = capable_type("Impl", "Impl", "Impl.java", EntityKind::Class);
        impl_
            .relationships
            .push((left.uuid, RelationshipType::Implements));
        impl_
            .relationships
            .push((right.uuid, RelationshipType::Implements));
        let impl_f = capable_method("f", "Impl.f", "Impl.java", EntityKind::Method);

        let top_f_uuid = top_f.uuid;
        let mut entities = vec![top, top_f, left, right, impl_, impl_f];
        link_method_overrides(&mut entities);

        assert!(has_override(&entities[5], top_f_uuid));
        assert_eq!(override_count(&entities[5]), 1);
    }

    // --- Scenario F — FQN strip grouping (nested + no-match skip) ----------
    #[test]
    fn scenario_f_nested_class_grouping() {
        let outer_inner = capable_type("Inner", "Outer.Inner", "Outer.java", EntityKind::Interface);
        let inner_m = capable_method("m", "Outer.Inner.m", "Outer.java", EntityKind::Method);
        let mut sub = capable_type("Sub", "Sub", "Sub.java", EntityKind::Class);
        sub.relationships
            .push((outer_inner.uuid, RelationshipType::Implements));
        let sub_m = capable_method("m", "Sub.m", "Sub.java", EntityKind::Method);

        let inner_m_uuid = inner_m.uuid;
        let mut entities = vec![outer_inner, inner_m, sub, sub_m];
        link_method_overrides(&mut entities);

        assert!(has_override(&entities[3], inner_m_uuid));
    }

    #[test]
    fn scenario_f_unmatched_fqn_skipped() {
        // Method whose stripped FQN matches no type in the batch: no crash.
        let orphan = capable_method(
            "ghost",
            "NoSuchType.ghost",
            "Ghost.java",
            EntityKind::Method,
        );
        let mut entities = vec![orphan];
        link_method_overrides(&mut entities);
        assert_eq!(override_count(&entities[0]), 0);
    }

    // --- Scenario G — No false positives across unrelated types -----------
    #[test]
    fn scenario_g_unrelated_types() {
        let foo = capable_type("Foo", "Foo", "Foo.java", EntityKind::Class);
        let foo_p = capable_method("process", "Foo.process", "Foo.java", EntityKind::Method);
        let bar = capable_type("Bar", "Bar", "Bar.java", EntityKind::Class);
        let bar_p = capable_method("process", "Bar.process", "Bar.java", EntityKind::Method);

        let mut entities = vec![foo, foo_p, bar, bar_p];
        link_method_overrides(&mut entities);

        assert_eq!(override_count(&entities[1]), 0);
        assert_eq!(override_count(&entities[3]), 0);
    }

    // --- Scenario H — Overloads without signatures (name-only N×M fan-out) --
    #[test]
    fn scenario_h_overloads_without_signatures_fan_out() {
        let iface = capable_type("I", "I", "I.java", EntityKind::Interface);
        let i_visit_a = capable_method("visit", "I.visit", "I.java", EntityKind::Method);
        let i_visit_b = capable_method("visit", "I.visit", "I.java", EntityKind::Method);
        let mut impl_ = capable_type("Impl", "Impl", "Impl.java", EntityKind::Class);
        impl_
            .relationships
            .push((iface.uuid, RelationshipType::Implements));
        let impl_visit_a = capable_method("visit", "Impl.visit", "Impl.java", EntityKind::Method);
        let impl_visit_b = capable_method("visit", "Impl.visit", "Impl.java", EntityKind::Method);

        let ia = i_visit_a.uuid;
        let ib = i_visit_b.uuid;
        let mut entities = vec![
            iface,
            i_visit_a,
            i_visit_b,
            impl_,
            impl_visit_a,
            impl_visit_b,
        ];
        link_method_overrides(&mut entities);

        // No signature to compare: each Impl.visit links to both I.visit
        // declarations (N×M), the name-only fallback.
        assert!(has_override(&entities[4], ia));
        assert!(has_override(&entities[4], ib));
        assert!(has_override(&entities[5], ia));
        assert!(has_override(&entities[5], ib));
    }

    // --- Scenario H2 — Overloads with different arity (issue #30) ----------
    #[test]
    fn scenario_h2_arity_selects_the_overridden_overload() {
        let iface = capable_type(
            "SettingsService",
            "SettingsService",
            "SettingsService.java",
            EntityKind::Interface,
        );
        let one = method_with_sig(
            "update",
            "SettingsService.update",
            "SettingsService.java",
            EntityKind::Method,
            "(List<Setting> items)",
        );
        let two = method_with_sig(
            "update",
            "SettingsService.update",
            "SettingsService.java",
            EntityKind::Method,
            "(List<Setting> items, boolean skipValidation)",
        );
        let mut cls = capable_type(
            "DefaultSettingsService",
            "DefaultSettingsService",
            "DefaultSettingsService.java",
            EntityKind::Class,
        );
        cls.relationships
            .push((iface.uuid, RelationshipType::Implements));
        let impl_two = method_with_sig(
            "update",
            "DefaultSettingsService.update",
            "DefaultSettingsService.java",
            EntityKind::Method,
            "(List<Setting> items, boolean skipValidation)",
        );

        let (one_uuid, two_uuid) = (one.uuid, two.uuid);
        let mut entities = vec![iface, one, two, cls, impl_two];
        link_method_overrides(&mut entities);

        assert!(has_override(&entities[4], two_uuid));
        assert!(!has_override(&entities[4], one_uuid));
        assert_eq!(override_count(&entities[4]), 1);
    }

    // --- Scenario H3 — Walk past a type declaring only other arities -------
    #[test]
    fn scenario_h3_walks_past_incompatible_overloads() {
        let a = capable_type("A", "A", "A.java", EntityKind::Interface);
        let a_two = method_with_sig(
            "run",
            "A.run",
            "A.java",
            EntityKind::Method,
            "(int a, int b)",
        );
        let mut b = capable_type("B", "B", "B.java", EntityKind::Class);
        b.relationships.push((a.uuid, RelationshipType::Implements));
        let b_one = method_with_sig("run", "B.run", "B.java", EntityKind::Method, "(int a)");
        let mut c = capable_type("C", "C", "C.java", EntityKind::Class);
        c.relationships.push((b.uuid, RelationshipType::Extends));
        let c_two = method_with_sig(
            "run",
            "C.run",
            "C.java",
            EntityKind::Method,
            "(final int a, int b)",
        );

        let (a_two_uuid, b_one_uuid) = (a_two.uuid, b_one.uuid);
        let mut entities = vec![a, a_two, b, b_one, c, c_two];
        link_method_overrides(&mut entities);

        // C.run(int, int) skips B.run(int) and reaches A.run(int, int).
        assert!(has_override(&entities[5], a_two_uuid));
        assert!(!has_override(&entities[5], b_one_uuid));
        assert_eq!(override_count(&entities[5]), 1);
        // B.run(int) overrides nothing: A only declares the two-arg overload.
        assert_eq!(override_count(&entities[3]), 0);
    }

    // --- Scenario H4 — Same arity, parameter types decide ------------------
    #[test]
    fn scenario_h4_parameter_types_break_same_arity_ties() {
        let iface = capable_type(
            "Renderer",
            "Renderer",
            "Renderer.java",
            EntityKind::Interface,
        );
        let by_string = method_with_sig(
            "render",
            "Renderer.render",
            "Renderer.java",
            EntityKind::Method,
            "(String value)",
        );
        let by_long = method_with_sig(
            "render",
            "Renderer.render",
            "Renderer.java",
            EntityKind::Method,
            "(Long value)",
        );
        let mut cls = capable_type("Plain", "Plain", "Plain.java", EntityKind::Class);
        cls.relationships
            .push((iface.uuid, RelationshipType::Implements));
        let impl_string = method_with_sig(
            "render",
            "Plain.render",
            "Plain.java",
            EntityKind::Method,
            "(String value)",
        );

        let by_string_uuid = by_string.uuid;
        let mut entities = vec![iface, by_string, by_long, cls, impl_string];
        link_method_overrides(&mut entities);

        assert!(has_override(&entities[4], by_string_uuid));
        assert_eq!(override_count(&entities[4]), 1);
    }

    // --- Scenario H5 — Type variables, most specific overload wins ---------
    #[test]
    fn scenario_h5_type_variables_prefer_the_most_specific_overload() {
        let iface = capable_type("Store", "Store", "Store.kt", EntityKind::KotlinInterface);
        let by_var = method_with_sig(
            "put",
            "Store.put",
            "Store.kt",
            EntityKind::KotlinMethod,
            "(entry: T)",
        );
        let by_map = method_with_sig(
            "put",
            "Store.put",
            "Store.kt",
            EntityKind::KotlinMethod,
            "(entries: Map<String, T>)",
        );
        let mut cls = capable_type(
            "SettingStore",
            "SettingStore",
            "SettingStore.kt",
            EntityKind::KotlinClass,
        );
        cls.relationships
            .push((iface.uuid, RelationshipType::Implements));
        let impl_entry = method_with_sig(
            "put",
            "SettingStore.put",
            "SettingStore.kt",
            EntityKind::KotlinMethod,
            "(entry: Setting)",
        );
        let impl_map = method_with_sig(
            "put",
            "SettingStore.put",
            "SettingStore.kt",
            EntityKind::KotlinMethod,
            "(entries: Map<String, Setting>)",
        );

        let (var_uuid, map_uuid) = (by_var.uuid, by_map.uuid);
        let mut entities = vec![iface, by_var, by_map, cls, impl_entry, impl_map];
        link_method_overrides(&mut entities);

        assert!(has_override(&entities[4], var_uuid));
        assert_eq!(override_count(&entities[4]), 1);
        assert!(has_override(&entities[5], map_uuid));
        assert_eq!(override_count(&entities[5]), 1);
    }

    // --- Scenario H6 — Groovy defaults and the uncomparable fallback -------
    #[test]
    fn scenario_h6_groovy_default_parameters_and_missing_signatures() {
        let base = capable_type("Layout", "Layout", "Layout.groovy", EntityKind::GroovyClass);
        let with_default = method_with_sig(
            "layoutRow",
            "Layout.layoutRow",
            "Layout.groovy",
            EntityKind::GroovyMethod,
            "String layoutRow(String row, int indent = 2)",
        );
        let by_list = method_with_sig(
            "layoutRow",
            "Layout.layoutRow",
            "Layout.groovy",
            EntityKind::GroovyMethod,
            "String layoutRow(List<String> rows)",
        );
        let no_sig = capable_method(
            "getTitle",
            "Layout.getTitle",
            "Layout.groovy",
            EntityKind::GroovyMethod,
        );
        let mut sub = capable_type(
            "Compact",
            "Compact",
            "Compact.groovy",
            EntityKind::GroovyClass,
        );
        sub.relationships
            .push((base.uuid, RelationshipType::Extends));
        let sub_row = method_with_sig(
            "layoutRow",
            "Compact.layoutRow",
            "Compact.groovy",
            EntityKind::GroovyMethod,
            "String layoutRow(String row)",
        );
        let sub_title = method_with_sig(
            "getTitle",
            "Compact.getTitle",
            "Compact.groovy",
            EntityKind::GroovyMethod,
            "String getTitle()",
        );

        let (default_uuid, no_sig_uuid) = (with_default.uuid, no_sig.uuid);
        let mut entities = vec![base, with_default, by_list, no_sig, sub, sub_row, sub_title];
        link_method_overrides(&mut entities);

        // `layoutRow(String)` is one of the overloads the default generates.
        assert!(has_override(&entities[5], default_uuid));
        assert_eq!(override_count(&entities[5]), 1);
        // A supertype declaration without signature falls back to the name.
        assert!(has_override(&entities[6], no_sig_uuid));
    }

    // --- Scenario H7 — Real parser signatures (Java parser + resolver) -----
    #[test]
    fn scenario_h7_java_parser_signatures_issue_30() {
        use crate::pipeline::parser::{ParseConfig, parse_files};

        let dir = std::env::temp_dir().join(format!("knot_issue30_{}", Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("SettingsService.java"),
            "package demo;\nimport java.util.List;\npublic interface SettingsService {\n    default void update(List<Setting> items) { update(items, false); }\n    void update(List<Setting> items, boolean skipValidation);\n}\n",
        )
        .unwrap();
        std::fs::write(
            dir.join("DefaultSettingsService.java"),
            "package demo;\nimport java.util.List;\npublic class DefaultSettingsService implements SettingsService {\n    @Override\n    public void update(List<Setting> items, boolean skipValidation) { }\n}\n",
        )
        .unwrap();
        let cfg = ParseConfig {
            repo_root: dir.clone(),
            custom_queries_path: None,
            repo_name: "issue30".into(),
            include_config_files: false,
            repo_path: None,
        };
        let files = vec![
            dir.join("SettingsService.java"),
            dir.join("DefaultSettingsService.java"),
        ];
        let parsed = parse_files(&files, &cfg);
        std::fs::remove_dir_all(&dir).unwrap();

        let mut entities: Vec<ResolutionEntity> =
            parsed.iter().map(ResolutionEntity::from).collect();
        super::super::resolve_reference_intents(&mut entities);

        let by_sig = |fqn: &str, sig: &str| {
            entities
                .iter()
                .find(|e| e.fqn == fqn && e.signature.as_deref() == Some(sig))
                .unwrap_or_else(|| panic!("missing {fqn}{sig}"))
        };
        let iface_one = by_sig("demo.SettingsService.update", "(List<Setting> items)").uuid;
        let iface_two = by_sig(
            "demo.SettingsService.update",
            "(List<Setting> items, boolean skipValidation)",
        )
        .uuid;
        let impl_two = by_sig(
            "demo.DefaultSettingsService.update",
            "(List<Setting> items, boolean skipValidation)",
        );
        assert!(has_override(impl_two, iface_two));
        assert!(!has_override(impl_two, iface_one));
        assert_eq!(override_count(impl_two), 1);
    }

    // --- Scenario I — No supertype method match ---------------------------
    #[test]
    fn scenario_i_no_supertype_method() {
        let iface = capable_type("I", "I", "I.java", EntityKind::Interface);
        // It declares nothing relevant.
        let mut cls = capable_type("C", "C", "C.java", EntityKind::Class);
        cls.relationships
            .push((iface.uuid, RelationshipType::Implements));
        let helper = capable_method("helper", "C.helper", "C.java", EntityKind::Method);

        let mut entities = vec![iface, cls, helper];
        link_method_overrides(&mut entities);

        assert_eq!(override_count(&entities[2]), 0);
    }

    // --- Scenario J — Constructors are excluded ---------------------------
    #[test]
    fn scenario_j_constructors_excluded() {
        let base = capable_type("Base", "Base", "Base.java", EntityKind::Class);
        // Constructor: name == type name.
        let base_ctor = capable_method("Base", "Base.Base", "Base.java", EntityKind::Method);
        let mut sub = capable_type("Sub", "Sub", "Sub.java", EntityKind::Class);
        sub.relationships
            .push((base.uuid, RelationshipType::Extends));
        // <init>-style constructor.
        let sub_ctor = capable_method("Sub", "Sub.Sub", "Sub.java", EntityKind::Method);
        let sub_init = capable_method("<init>", "Sub.<init>", "Sub.java", EntityKind::Method);

        let mut entities = vec![base, base_ctor, sub, sub_ctor, sub_init];
        link_method_overrides(&mut entities);

        assert_eq!(override_count(&entities[3]), 0);
        assert_eq!(override_count(&entities[4]), 0);
    }

    // --- Scenario K — Static/private methods (documented limitation) ------
    #[test]
    fn scenario_k_static_hiding_pinned() {
        // Modifiers are not persisted; name-only cannot distinguish hiding.
        let base = capable_type("Base", "Base", "Base.java", EntityKind::Class);
        let base_util = capable_method("util", "Base.util", "Base.java", EntityKind::Method);
        let mut sub = capable_type("Sub", "Sub", "Sub.java", EntityKind::Class);
        sub.relationships
            .push((base.uuid, RelationshipType::Extends));
        let sub_util = capable_method("util", "Sub.util", "Sub.java", EntityKind::Method);

        let base_util_uuid = base_util.uuid;
        let mut entities = vec![base, base_util, sub, sub_util];
        link_method_overrides(&mut entities);

        // Current behavior: links (static hiding indistinguishable today).
        assert!(has_override(&entities[3], base_util_uuid));
    }

    // --- Scenario M — Incremental indexing limitation ---------------------
    #[test]
    fn scenario_m_incremental_batch_missing_supertype() {
        // Only the subtype is in the batch; supertype methods absent.
        let mut cls = capable_type(
            "Session",
            "nf.Session",
            "Session.groovy",
            EntityKind::GroovyClass,
        );
        // Implements target uuid points to an entity not in this batch.
        cls.relationships
            .push((Uuid::new_v4(), RelationshipType::Implements));
        let cls_method = capable_method(
            "getUniqueId",
            "nf.Session.getUniqueId",
            "Session.groovy",
            EntityKind::GroovyMethod,
        );

        let mut entities = vec![cls, cls_method];
        link_method_overrides(&mut entities); // must not panic
        assert_eq!(override_count(&entities[1]), 0);
    }

    // --- Scenario N — Non-participating languages are unaffected ----------
    #[test]
    fn scenario_n_non_participating_unaffected() {
        // Rust trait + impl method.
        let rust_trait = capable_type("Greeter", "crate::Greeter", "lib.rs", EntityKind::RustTrait);
        let rust_trait_m = capable_method(
            "greet",
            "crate::Greeter::greet",
            "lib.rs",
            EntityKind::RustMethod,
        );
        // Python base/derived.
        let py_base = capable_type("Base", "Base", "base.py", EntityKind::PythonClass);
        let py_base_m = capable_method("run", "Base.run", "base.py", EntityKind::PythonMethod);
        let mut py_derived =
            capable_type("Derived", "Derived", "derived.py", EntityKind::PythonClass);
        py_derived
            .relationships
            .push((py_base.uuid, RelationshipType::Extends));
        let py_derived_m =
            capable_method("run", "Derived.run", "derived.py", EntityKind::PythonMethod);
        // TypeScript interface + class (shares generic Class/Interface/Method).
        let ts_iface = capable_type("Repo", "Repo", "repo.ts", EntityKind::Interface);
        let ts_iface_m = capable_method("save", "Repo.save", "repo.ts", EntityKind::Method);
        let mut ts_cls = capable_type("UserRepo", "UserRepo", "user.ts", EntityKind::Class);
        ts_cls
            .relationships
            .push((ts_iface.uuid, RelationshipType::Implements));
        let ts_cls_m = capable_method("save", "UserRepo.save", "user.ts", EntityKind::Method);

        let mut entities = vec![
            rust_trait,
            rust_trait_m,
            py_base,
            py_base_m,
            py_derived,
            py_derived_m,
            ts_iface,
            ts_iface_m,
            ts_cls,
            ts_cls_m,
        ];
        link_method_overrides(&mut entities);

        for e in &entities {
            assert_eq!(
                override_count(e),
                0,
                "non-participating entity {} gained an OVERRIDES edge",
                e.fqn
            );
        }
    }

    // --- Helper unit tests ------------------------------------------------
    #[test]
    fn enclosing_type_fqn_cases() {
        assert_eq!(
            enclosing_type_fqn("Outer.Inner.m", "m"),
            Some("Outer.Inner")
        );
        assert_eq!(
            enclosing_type_fqn("pkg.Class.method", "method"),
            Some("pkg.Class")
        );
        assert_eq!(
            enclosing_type_fqn("Foo.bar.<anonymous@30>.foo", "foo"),
            Some("Foo.bar.<anonymous@30>")
        );
        // Top-level entity with no enclosing type.
        assert_eq!(enclosing_type_fqn("topLevel", "topLevel"), None);
    }

    #[test]
    fn is_override_capable_file_guard() {
        assert!(is_override_capable_file("a/b/C.java"));
        assert!(is_override_capable_file("x.kt"));
        assert!(is_override_capable_file("x.kts"));
        assert!(is_override_capable_file("x.groovy"));
        assert!(is_override_capable_file("x.gvy"));
        assert!(is_override_capable_file("build.gradle"));
        assert!(is_override_capable_file("Services/UserService.cs"));
        assert!(!is_override_capable_file("x.ts"));
        assert!(!is_override_capable_file("x.py"));
        assert!(!is_override_capable_file("lib.rs"));
    }

    // --- Scenario O — Groovy property accessor overrides interface getter ---
    #[test]
    fn scenario_o_groovy_property_accessor_overrides_interface_getter() {
        let iface = capable_type(
            "ISession",
            "nf.ISession",
            "ISession.groovy",
            EntityKind::GroovyInterface,
        );
        let iface_method = capable_method(
            "getBaseDir",
            "nf.ISession.getBaseDir",
            "ISession.groovy",
            EntityKind::GroovyMethod,
        );
        let mut cls = capable_type(
            "Session",
            "nf.Session",
            "Session.groovy",
            EntityKind::GroovyClass,
        );
        cls.relationships
            .push((iface.uuid, RelationshipType::Implements));
        // Synthetic accessor from Session.baseDir
        let cls_getter = capable_method(
            "getBaseDir",
            "nf.Session.getBaseDir",
            "Session.groovy",
            EntityKind::GroovyMethod,
        );
        // The property itself — must NOT get an Overrides edge
        let _cls_prop = capable_method(
            "baseDir",
            "nf.Session.baseDir",
            "Session.groovy",
            EntityKind::GroovyProperty,
        );

        let iface_method_uuid = iface_method.uuid;
        let mut entities = vec![iface, iface_method, cls, cls_getter, _cls_prop];
        link_method_overrides(&mut entities);

        // Session.getBaseDir -> ISession.getBaseDir
        assert!(has_override(&entities[3], iface_method_uuid));
        // The property node itself should have ZERO Overrides edges.
        assert_eq!(override_count(&entities[4]), 0);
    }

    #[test]
    fn scenario_o2_property_node_itself_does_not_override() {
        // GIVEN ISession with getBaseDir, AND Session with baseDir property
        // (NOT the synthetic getter), WHEN link_method_overrides runs,
        // THEN the GroovyProperty entity gains ZERO Overrides edges.
        let iface = capable_type(
            "ISession",
            "nf.ISession",
            "ISession.groovy",
            EntityKind::GroovyInterface,
        );
        let iface_method = capable_method(
            "getBaseDir",
            "nf.ISession.getBaseDir",
            "ISession.groovy",
            EntityKind::GroovyMethod,
        );
        let mut cls = capable_type(
            "Session",
            "nf.Session",
            "Session.groovy",
            EntityKind::GroovyClass,
        );
        cls.relationships
            .push((iface.uuid, RelationshipType::Implements));
        // Only the property node, no synthetic getter
        let cls_prop = capable_method(
            "baseDir",
            "nf.Session.baseDir",
            "Session.groovy",
            EntityKind::GroovyProperty,
        );

        let mut entities = vec![iface, iface_method, cls, cls_prop];
        link_method_overrides(&mut entities);

        assert_eq!(override_count(&entities[3]), 0);
    }

    #[test]
    fn nextflow_isession_getbasedir_regression() {
        // End-to-end parser + overrides integration test reproducing the
        // reported bug: Session.baseDir must override ISession.getBaseDir.
        // We build the entities manually (mimicking what the Groovy parser
        // now produces after Phase 1-3).
        let iface = capable_type(
            "ISession",
            "nf.ISession",
            "ISession.groovy",
            EntityKind::GroovyInterface,
        );
        let iface_get_base_dir = capable_method(
            "getBaseDir",
            "nf.ISession.getBaseDir",
            "ISession.groovy",
            EntityKind::GroovyMethod,
        );
        let iface_get_script_name = capable_method(
            "getScriptName",
            "nf.ISession.getScriptName",
            "ISession.groovy",
            EntityKind::GroovyMethod,
        );

        let mut cls = capable_type(
            "Session",
            "nf.Session",
            "Session.groovy",
            EntityKind::GroovyClass,
        );
        cls.relationships
            .push((iface.uuid, RelationshipType::Implements));

        let cls_base_dir = capable_method(
            "baseDir",
            "nf.Session.baseDir",
            "Session.groovy",
            EntityKind::GroovyProperty,
        );
        let cls_script_name = capable_method(
            "scriptName",
            "nf.Session.scriptName",
            "Session.groovy",
            EntityKind::GroovyProperty,
        );
        // Synthetic getters emitted by the parser
        let cls_get_base_dir = capable_method(
            "getBaseDir",
            "nf.Session.getBaseDir",
            "Session.groovy",
            EntityKind::GroovyMethod,
        );
        let cls_get_script_name = capable_method(
            "getScriptName",
            "nf.Session.getScriptName",
            "Session.groovy",
            EntityKind::GroovyMethod,
        );
        // Real setter suppresses synthetic one
        let cls_set_base_dir = capable_method(
            "setBaseDir",
            "nf.Session.setBaseDir",
            "Session.groovy",
            EntityKind::GroovyMethod,
        );

        let iface_get_base_dir_uuid = iface_get_base_dir.uuid;
        let iface_get_script_name_uuid = iface_get_script_name.uuid;

        let mut entities = vec![
            iface,
            iface_get_base_dir,
            iface_get_script_name,
            cls,
            cls_base_dir,
            cls_script_name,
            cls_get_base_dir,
            cls_get_script_name,
            cls_set_base_dir,
        ];
        link_method_overrides(&mut entities);

        // Session.getBaseDir -[Overrides]-> ISession.getBaseDir
        assert!(
            has_override(&entities[6], iface_get_base_dir_uuid),
            "Session.getBaseDir must override ISession.getBaseDir"
        );
        // Session.getScriptName -[Overrides]-> ISession.getScriptName
        assert!(
            has_override(&entities[7], iface_get_script_name_uuid),
            "Session.getScriptName must override ISession.getScriptName"
        );
        // The property nodes themselves must NOT carry Overrides edges
        assert_eq!(
            override_count(&entities[4]),
            0,
            "GroovyProperty baseDir must not have Overrides"
        );
        assert_eq!(
            override_count(&entities[5]),
            0,
            "GroovyProperty scriptName must not have Overrides"
        );
        // No phantom entity named 'name' should exist in any test data
        // (verified by construction — we never create such entities here)
    }

    // --- Scenario M2 — Supertypes outside the batch, from the graph (#61) --
    /// The graph's copy of a type outside the batch: its supertypes become
    /// `Extends` relationships.
    fn context_type(name: &str, fqn: &str, file: &str, parents: &[Uuid]) -> ResolutionEntity {
        let mut t = capable_type(name, fqn, file, EntityKind::Interface);
        t.relationships = parents
            .iter()
            .map(|p| (*p, RelationshipType::Extends))
            .collect();
        t
    }

    /// Links the batch of the repository `app`, `context` being what the graph
    /// holds.
    fn link_with_context(batch: &mut [ResolutionEntity], context: &[OutsideDeclaration]) {
        let projects = Projects::default();
        link_method_overrides_with_context(batch, "app", &projects, context);
    }

    /// What the graph holds for the repository `repo_name`.
    fn outside<const N: usize>(
        repo_name: &str,
        entities: [&ResolutionEntity; N],
    ) -> [OutsideDeclaration; N] {
        entities.map(|entity| OutsideDeclaration {
            repo_name: repo_name.to_string(),
            entity: entity.clone(),
        })
    }

    #[test]
    fn scenario_m2_context_supplies_the_unchanged_interface() {
        let shape = context_type("Shape", "qa.Shape", "src/qa/Shape.java", &[]);
        let shape_area = method_with_sig(
            "area",
            "qa.Shape.area",
            "src/qa/Shape.java",
            EntityKind::Method,
            "()",
        );
        let mut square = capable_type(
            "Square",
            "qa.Square",
            "src/qa/Square.java",
            EntityKind::Class,
        );
        square
            .relationships
            .push((shape.uuid, RelationshipType::Implements));
        let square_area = method_with_sig(
            "area",
            "qa.Square.area",
            "src/qa/Square.java",
            EntityKind::Method,
            "()",
        );

        let batch = vec![square, square_area];
        assert_eq!(
            outside_supertypes(&batch, Vec::new()),
            OutsideSupertypes {
                roots: vec![shape.uuid],
                method_names: vec!["area".to_string()],
            }
        );

        // Of the same repository, or of a library it depends on (issue #224).
        for declaring_repo in ["app", "lib"] {
            let mut linked = batch.clone();
            let context = outside(declaring_repo, [&shape, &shape_area]);
            link_with_context(&mut linked, &context);

            assert!(has_override(&linked[1], shape_area.uuid));
            assert_eq!(override_count(&linked[1]), 1);
        }
    }

    /// Issue #224: a type of a dependency is another one than that of the
    /// repository with its FQN and path (a copy of the library's sources):
    /// each keeps its own methods and supertypes.
    #[test]
    fn a_type_of_a_dependency_is_not_its_local_homonym() {
        for (extension, class, method) in [
            ("java", EntityKind::Class, EntityKind::Method),
            ("cs", EntityKind::CSharpClass, EntityKind::CSharpMethod),
        ] {
            let file = |name: &str| format!("src/{name}.{extension}");
            let declare = |name: &str, parent: Option<Uuid>| {
                let mut declaring = capable_type(name, name, &file(name), class.clone());
                let extends = parent.map(|parent| (parent, RelationshipType::Extends));
                declaring.relationships.extend(extends);
                let fqn = format!("{name}.run");
                (
                    declaring,
                    capable_method("run", &fqn, &file(name), method.clone()),
                )
            };
            let (local_base, local_run) = declare("Base", None);
            let (lib_base, lib_run) = declare("Base", None);
            let (lib_middle, _) = declare("Middle", Some(lib_base.uuid));
            let (of_lib, of_lib_run) = declare("OfLib", Some(lib_middle.uuid));
            let (of_local, of_local_run) = declare("OfLocal", Some(local_base.uuid));

            let mut batch = vec![
                local_base,
                local_run.clone(),
                of_lib,
                of_lib_run,
                of_local,
                of_local_run,
            ];
            let context = outside("lib", [&lib_middle, &lib_base, &lib_run]);
            link_with_context(&mut batch, &context);

            assert!(has_override(&batch[3], lib_run.uuid), "{extension}");
            assert_eq!(override_count(&batch[3]), 1, "{extension}");
            assert!(has_override(&batch[5], local_run.uuid), "{extension}");
            assert_eq!(override_count(&batch[5]), 1, "{extension}");
        }
    }

    #[test]
    fn scenario_m3_context_walks_through_a_supertype_without_the_method() {
        let a = context_type("A", "A", "A.java", &[]);
        let a_run = capable_method("run", "A.run", "A.java", EntityKind::Method);
        // B, outside the batch too, does not declare run.
        let b = context_type("B", "B", "B.java", &[a.uuid]);
        let mut c = capable_type("C", "C", "C.java", EntityKind::Class);
        c.relationships.push((b.uuid, RelationshipType::Extends));
        let c_run = capable_method("run", "C.run", "C.java", EntityKind::Method);

        let mut batch = vec![c, c_run];
        assert_eq!(outside_supertypes(&batch, Vec::new()).roots, vec![b.uuid]);
        let context = outside("app", [&a, &a_run, &b]);
        link_with_context(&mut batch, &context);

        assert!(has_override(&batch[1], a_run.uuid));
        assert_eq!(override_count(&batch[1]), 1);
    }

    #[test]
    fn scenario_m4_context_and_batch_supertypes_share_one_nearest_level() {
        // C extends B (graph) declaring f, and implements I (batch) without
        // f whose parent J (batch) declares f: B.f is the nearest one.
        let b = context_type("B", "B", "B.java", &[]);
        let b_f = capable_method("f", "B.f", "B.java", EntityKind::Method);
        let j = capable_type("J", "J", "J.java", EntityKind::Interface);
        let j_f = capable_method("f", "J.f", "J.java", EntityKind::Method);
        let mut i = capable_type("I", "I", "I.java", EntityKind::Interface);
        i.relationships.push((j.uuid, RelationshipType::Extends));
        let mut c = capable_type("C", "C", "C.java", EntityKind::Class);
        c.relationships.push((b.uuid, RelationshipType::Extends));
        c.relationships.push((i.uuid, RelationshipType::Implements));
        let c_f = capable_method("f", "C.f", "C.java", EntityKind::Method);

        let j_f_uuid = j_f.uuid;
        let mut batch = vec![j, j_f, i, c, c_f];
        link_with_context(&mut batch, &outside("app", [&b, &b_f]));

        assert!(has_override(&batch[4], b_f.uuid));
        assert!(!has_override(&batch[4], j_f_uuid));
        assert_eq!(override_count(&batch[4]), 1);
    }

    #[test]
    fn scenario_m5_context_entities_already_in_the_batch_are_ignored() {
        let iface = capable_type("I", "I", "I.java", EntityKind::Interface);
        let iface_m = capable_method("m", "I.m", "I.java", EntityKind::Method);
        let mut cls = capable_type("C", "C", "C.java", EntityKind::Class);
        cls.relationships
            .push((iface.uuid, RelationshipType::Implements));
        let cls_m = capable_method("m", "C.m", "C.java", EntityKind::Method);

        let context = outside("app", [&iface, &iface_m]);
        let iface_m_uuid = iface_m.uuid;
        let mut batch = vec![iface, iface_m, cls, cls_m];
        assert_eq!(
            outside_supertypes(&batch, Vec::new()),
            OutsideSupertypes::default()
        );
        link_with_context(&mut batch, &context);

        assert!(has_override(&batch[3], iface_m_uuid));
        assert_eq!(override_count(&batch[3]), 1);
    }

    /// Issue #195: a C# `partial` class is one type whatever part declares
    /// its base list, its methods, or is the target of a reference to it.
    #[test]
    fn the_parts_of_a_partial_class_are_one_type() {
        let part = |file: &str, method: &str, parents: &[Uuid]| {
            let fqn = "Shop.Cart";
            let mut class = capable_type("Cart", fqn, file, EntityKind::CSharpClass);
            class.relationships = parents
                .iter()
                .map(|parent| (*parent, RelationshipType::Implements))
                .collect();
            let method_fqn = format!("{fqn}.{method}");
            [
                class,
                capable_method(method, &method_fqn, file, EntityKind::CSharpMethod),
            ]
        };
        let store = capable_type("IStore", "Shop.IStore", "I.cs", EntityKind::CSharpInterface);
        let store_get = capable_method("Get", "Shop.IStore.Get", "I.cs", EntityKind::CSharpMethod);
        let [cart_a, put] = part("CartA.cs", "Put", &[store.uuid]);
        let [cart_b, get] = part("CartB.cs", "Get", &[]);
        let mut big = capable_type("Big", "Shop.Big", "Big.cs", EntityKind::CSharpClass);
        let big_put = capable_method("Put", "Shop.Big.Put", "Big.cs", EntityKind::CSharpMethod);

        for target in [cart_a.uuid, cart_b.uuid] {
            big.relationships = vec![(target, RelationshipType::Extends)];
            let mut batch: Vec<ResolutionEntity> = [
                &cart_b, &get, &big, &big_put, &cart_a, &put, &store, &store_get,
            ]
            .map(Clone::clone)
            .into();
            for _ in 0..batch.len() {
                batch.rotate_left(1);
                let mut linked = batch.clone();
                link_method_overrides(&mut linked);
                let overridden = |uuid: Uuid| {
                    let entity = linked.iter().find(|e| e.uuid == uuid);
                    entity.map(|e| (override_count(e), e.relationships.last().map(|r| r.0)))
                };
                assert_eq!(overridden(get.uuid), Some((1, Some(store_get.uuid))));
                assert_eq!(overridden(big_put.uuid), Some((1, Some(put.uuid))));
            }
        }

        // An incremental run holds one part, the others being in the graph.
        let mut mappings = EntityMappings::default();
        for stored in [&cart_a, &put, &cart_b, &store] {
            mappings
                .target_kinds
                .insert(stored.uuid, stored.kind.clone());
            mappings.local_entities.insert(
                stored.uuid,
                crate::db::graph::StoredEntity {
                    name: stored.name.clone(),
                    fqn: stored.fqn.clone(),
                    file_path: stored.file_path.clone(),
                    ..Default::default()
                },
            );
        }
        let mut batch = vec![cart_b, get];
        let parts = parts_outside(&batch, &mappings);
        assert_eq!(parts, vec![cart_a.uuid]);
        assert_eq!(outside_supertypes(&batch, parts).roots, vec![cart_a.uuid]);
        let context = outside("app", [&cart_a, &store, &store_get]);
        link_with_context(&mut batch, &context);
        assert!(has_override(&batch[1], store_get.uuid));
    }

    /// Two modules may each declare a class of one FQN: the methods of one do
    /// not override those of the other's supertypes.
    #[test]
    fn types_of_one_fqn_keep_their_own_supertypes() {
        let mut batch = Vec::new();
        for module in ["main", "test"] {
            let (iface, file) = (format!("I{module}"), format!("{module}/C.java"));
            let interface = capable_type(&iface, &iface, &file, EntityKind::Interface);
            let declared =
                capable_method("run", &format!("{iface}.run"), &file, EntityKind::Method);
            let mut class = capable_type("C", "C", &file, EntityKind::Class);
            class
                .relationships
                .push((interface.uuid, RelationshipType::Implements));
            let method = capable_method("run", "C.run", &file, EntityKind::Method);
            batch.extend([method, declared, class, interface]);
        }
        link_method_overrides(&mut batch);
        for module in batch.chunks(4) {
            assert_eq!(override_count(&module[0]), 1);
            assert!(has_override(&module[0], module[1].uuid));
        }
    }

    #[test]
    fn outside_supertypes_needs_an_override_capable_method() {
        let mut cls = capable_type("C", "C", "C.java", EntityKind::Class);
        cls.relationships
            .push((Uuid::new_v4(), RelationshipType::Implements));
        assert_eq!(
            outside_supertypes(&[cls], Vec::new()),
            OutsideSupertypes::default()
        );
    }
}
