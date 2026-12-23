use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use uuid::Uuid;

use crate::models::{EntityKind, ImportScope};

pub struct RunMetrics {
    pub entities_indexed: AtomicU64,
    pub references_resolved: AtomicU64,
    pub references_ambiguous_skipped: AtomicU64,
    pub references_unresolved: AtomicU64,
}

impl RunMetrics {
    pub fn new(entities_indexed: u64) -> Self {
        Self {
            entities_indexed: AtomicU64::new(entities_indexed),
            references_resolved: AtomicU64::new(0),
            references_ambiguous_skipped: AtomicU64::new(0),
            references_unresolved: AtomicU64::new(0),
        }
    }

    pub fn accumulate(&self, other: &RunMetrics) {
        self.entities_indexed.fetch_add(
            other.entities_indexed.load(Ordering::Relaxed),
            Ordering::Relaxed,
        );
        self.references_resolved.fetch_add(
            other.references_resolved.load(Ordering::Relaxed),
            Ordering::Relaxed,
        );
        self.references_ambiguous_skipped.fetch_add(
            other.references_ambiguous_skipped.load(Ordering::Relaxed),
            Ordering::Relaxed,
        );
        self.references_unresolved.fetch_add(
            other.references_unresolved.load(Ordering::Relaxed),
            Ordering::Relaxed,
        );
    }
}

pub struct ResolutionContext<'a> {
    pub fqn_to_uuid: &'a HashMap<String, Uuid>,
    pub name_to_uuids: &'a HashMap<String, Vec<Uuid>>,
    pub uuid_to_file: &'a HashMap<Uuid, String>,
    pub extends_map: &'a HashMap<String, Vec<String>>,
    pub uuid_to_arg_count: Option<&'a HashMap<Uuid, usize>>,
    pub uuid_to_fqn: Option<&'a HashMap<Uuid, String>>,
    pub uuid_to_kind: Option<&'a HashMap<Uuid, EntityKind>>,
    pub uuid_to_name: Option<&'a HashMap<Uuid, String>>,
    /// `"Class.member"` (last two FQN segments) → every `(fqn, uuid)` whose
    /// FQN ends that way. Turns the "method of a type named `Class`" lookup
    /// into a hash probe instead of a scan over every FQN.
    pub class_member_index: &'a HashMap<String, Vec<(String, Uuid)>>,
    /// Every FQN by each of its segments, to search them for a path.
    pub fqn_segments: &'a FqnSegments,
    /// FQN → every entity declaring it, for FQNs shared by several overloads
    /// (`com.x.Foo.bar` for both `bar(int)` and `bar(int, int)`). By file,
    /// then line, as those of `name_to_uuids`: `fqn_to_uuid` holds the first.
    pub fqn_overloads: &'a HashMap<String, Vec<Uuid>>,
    /// Entities of the dependency repositories loaded for cross-repo
    /// resolution. Empty when a single repository is resolved.
    pub dependency_uuids: &'a HashSet<Uuid>,
    /// Simple names of the types the local repository declares.
    pub local_type_names: &'a HashSet<String>,
    /// The Rust crates the loaded repositories declare, named as paths
    /// name them (`my_crate`).
    pub rust_crates: &'a HashSet<String>,
    /// File path → package and imports of that file.
    pub import_scopes: &'a HashMap<String, Arc<ImportScope>>,
    /// JavaScript/TypeScript import alias → resolved target. Alias entities
    /// remain eligible receiverless-call targets in their declaring file.
    pub alias_map: &'a HashMap<Uuid, Uuid>,
    /// Repo-relative path → the first entity of that file, for the files
    /// the batch's HTML files import scripts and stylesheets from.
    pub file_representatives: &'a HashMap<String, Uuid>,
    /// The C and C++ functions with internal linkage of source files.
    pub internal_functions: &'a HashSet<Uuid>,
    /// Repo-relative path → the names of the C and C++ source files this
    /// file includes.
    pub included_sources: &'a HashMap<String, Vec<String>>,
}

impl ResolutionContext<'_> {
    /// `true` when `uuid` belongs to a dependency repository while the local
    /// repository declares its own type named like `type_name`. The receiver
    /// is then the local type, so a dependency member is never the target,
    /// even when the local type does not declare (or the index does not
    /// hold) the member: macro-generated, derived, annotation-processed
    /// (issue #34). Dependency candidates stay eligible for a receiver type
    /// the local repository does not declare.
    pub(crate) fn is_shadowed_dependency(&self, uuid: &Uuid, type_name: &str) -> bool {
        self.dependency_uuids.contains(uuid)
            && self.local_type_names.contains(simple_type_name(type_name))
    }

    /// Whether code of `caller_file` can call `uuid`: always, except for a C
    /// or C++ function with internal linkage, which only its own file and
    /// those compiled with it can (issue #200).
    pub(crate) fn is_callable_from(&self, uuid: &Uuid, caller_file: &str) -> bool {
        !self.internal_functions.contains(uuid)
            || self
                .uuid_to_file
                .get(uuid)
                .is_some_and(|file| self.are_compiled_together(file, caller_file))
    }

    /// Whether `a` and `b` are one file, or one of them includes the other,
    /// or a third file includes both (`#include "rt.c"`). An included file is
    /// known by its name.
    fn are_compiled_together(&self, a: &str, b: &str) -> bool {
        let includes = |sources: &[String], file: &str| {
            let name = file.rsplit('/').next();
            sources.iter().any(|source| Some(source.as_str()) == name)
        };
        a == b
            || self.included_sources.iter().any(|(file, sources)| {
                (file == a || includes(sources, a)) && (file == b || includes(sources, b))
            })
    }

    /// Those of `uuids` that code of `caller_file` can call.
    pub(crate) fn callable_from<'u>(
        &self,
        uuids: &'u [Uuid],
        caller_file: &str,
    ) -> Cow<'u, [Uuid]> {
        let is_callable = |uuid: &Uuid| self.is_callable_from(uuid, caller_file);
        if uuids.iter().all(is_callable) {
            Cow::Borrowed(uuids)
        } else {
            uuids.iter().copied().filter(is_callable).collect()
        }
    }
}

/// `com.x.Base<T>` → `Base`, `crate::Base` → `Base`.
pub(crate) fn simple_type_name(type_ref: &str) -> &str {
    let without_generics = type_ref.split('<').next().unwrap_or(type_ref).trim();
    without_generics
        .rsplit(['.', ':'])
        .next()
        .unwrap_or(without_generics)
}

/// Index key for an FQN: its last two segments joined by `.`, whatever the
/// separator (`pkg.Class.member`, `crate::Type::member`). `None` for FQNs
/// with fewer than two segments.
pub(crate) fn class_member_key(fqn: &str) -> Option<String> {
    let mut segments = fqn.rsplit(['.', ':']).filter(|s| !s.is_empty());
    let member = segments.next()?;
    let class = segments.next()?;
    Some(format!("{class}.{member}"))
}

/// Build the `"Class.member"` index over a FQN map.
pub(crate) fn build_class_member_index(
    fqn_to_uuid: &HashMap<String, Uuid>,
) -> HashMap<String, Vec<(String, Uuid)>> {
    let mut index: HashMap<String, Vec<(String, Uuid)>> = HashMap::new();
    for (fqn, uuid) in fqn_to_uuid {
        if let Some(key) = class_member_key(fqn) {
            index.entry(key).or_default().push((fqn.clone(), *uuid));
        }
    }
    index
}

/// The FQNs by each of their segments (`com`, `Widget` and `render` for
/// `com.Widget.render`): those a path of segments occurs in are among those
/// of its last one, so a search reads these only instead of every FQN.
#[derive(Debug, Default)]
pub(crate) struct FqnSegments {
    fqns: Vec<(String, Uuid)>,
    by_segment: HashMap<String, Vec<usize>>,
}

impl FqnSegments {
    pub(crate) fn build(fqn_to_uuid: &HashMap<String, Uuid>) -> Self {
        let mut index = Self::default();
        for (position, (fqn, uuid)) in fqn_to_uuid.iter().enumerate() {
            for segment in fqn.split(['.', ':']) {
                match index.by_segment.get_mut(segment) {
                    Some(positions) if positions.last() == Some(&position) => {}
                    Some(positions) => positions.push(position),
                    None => {
                        index.by_segment.insert(segment.to_string(), vec![position]);
                    }
                }
            }
            index.fqns.push((fqn.clone(), *uuid));
        }
        index
    }

    /// The FQNs holding the last segment of `path`, in no given order.
    pub(crate) fn sharing_last_segment(&self, path: &str) -> impl Iterator<Item = (&str, Uuid)> {
        let segment = path.rsplit(['.', ':']).next().unwrap_or(path);
        self.by_segment
            .get(segment)
            .into_iter()
            .flatten()
            .map(|&position| {
                let (fqn, uuid) = &self.fqns[position];
                (fqn.as_str(), *uuid)
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pipeline::ingest::resolve::calls::contains_on_segment_boundary;

    /// The search through the segments finds what a scan of every FQN finds.
    #[test]
    fn fqn_segments_hold_every_fqn_a_path_occurs_in() {
        let fqns: HashMap<String, Uuid> = [
            "com.x.Widget.render",
            "com.x.Widget.render.inner",
            "com.x.HttpWidget.render",
            "com.x.Widget.renderAll",
            "knot::ui::Widget::render",
            "render.render",
            "render",
        ]
        .into_iter()
        .map(|fqn| (fqn.to_string(), Uuid::new_v4()))
        .collect();
        let index = FqnSegments::build(&fqns);
        for path in [
            "Widget.render",
            "Widget::render",
            "render.render",
            "x.Widget",
            "render",
            "Widget.missing",
            "Widget.",
        ] {
            let mut found: Vec<(&str, Uuid)> = index
                .sharing_last_segment(path)
                .filter(|(fqn, _)| contains_on_segment_boundary(fqn, path))
                .collect();
            found.sort();
            let mut scanned: Vec<(&str, Uuid)> = fqns
                .iter()
                .filter(|(fqn, _)| contains_on_segment_boundary(fqn, path))
                .map(|(fqn, uuid)| (fqn.as_str(), *uuid))
                .collect();
            scanned.sort();
            assert_eq!(found, scanned, "{path}");
        }
        assert_eq!(index.sharing_last_segment("Widget.renderAll").count(), 1);
    }

    #[test]
    fn test_class_member_key_handles_both_separators() {
        assert_eq!(
            class_member_key("com.x.CatalogProvider.fetchItems").as_deref(),
            Some("CatalogProvider.fetchItems")
        );
        assert_eq!(
            class_member_key("knot::db::Graph::connect").as_deref(),
            Some("Graph.connect")
        );
        assert_eq!(class_member_key("main"), None);
    }

    #[test]
    fn test_build_class_member_index_groups_homonyms() {
        let a = Uuid::new_v4();
        let b = Uuid::new_v4();
        let c = Uuid::new_v4();
        let fqns: HashMap<String, Uuid> = [
            ("pkg.alpha.Widget.render".to_string(), a),
            ("pkg.beta.Widget.render".to_string(), b),
            ("pkg.HttpWidget.render".to_string(), c),
        ]
        .into_iter()
        .collect();
        let index = build_class_member_index(&fqns);
        let mut widget: Vec<Uuid> = index["Widget.render"].iter().map(|(_, u)| *u).collect();
        widget.sort();
        let mut expected = vec![a, b];
        expected.sort();
        assert_eq!(widget, expected);
        assert_eq!(index["HttpWidget.render"].len(), 1);
    }

    #[test]
    fn test_ambiguity_metric_increments() {
        let metrics = RunMetrics::new(3);
        metrics
            .references_ambiguous_skipped
            .fetch_add(1, Ordering::Relaxed);
        assert_eq!(
            metrics.references_ambiguous_skipped.load(Ordering::Relaxed),
            1
        );
    }
}
