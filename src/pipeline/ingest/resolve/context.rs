use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use uuid::Uuid;

use super::calls::overloads_of;
use super::modules::ModuleIndex;
use super::projects::Projects;
use super::rust_calls::RustIndex;
use super::told::ValueTypes;
use crate::db::graph::DeclaredSupertypes;
use crate::models::{EntityKind, ImportScope, LanguageFamily, RustFileFacts};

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
    /// The interfaces each type implements, as `extends_map` holds what it
    /// extends. Not for Rust.
    pub implements_map: &'a HashMap<String, Vec<String>>,
    /// The projects of the repository, for the types several of them declare,
    /// and what each declaration of such a type extends and implements.
    pub(crate) projects: &'a Projects,
    pub supertypes: &'a HashMap<Uuid, DeclaredSupertypes>,
    pub uuid_to_arg_count: Option<&'a HashMap<Uuid, usize>>,
    pub uuid_to_fqn: Option<&'a HashMap<Uuid, String>>,
    pub uuid_to_kind: Option<&'a HashMap<Uuid, EntityKind>>,
    pub uuid_to_name: Option<&'a HashMap<Uuid, String>>,
    /// `"Class.member"` (last two FQN segments) → every `(fqn, uuid)` whose
    /// FQN ends that way. Turns the "method of a type named `Class`" lookup
    /// into a hash probe instead of a scan over every FQN.
    pub class_member_index: &'a HashMap<String, Vec<(String, Uuid)>>,
    /// The Rust functions of an `impl` block without `self` (`Pcm::load`),
    /// which no value is a receiver of.
    pub associated_functions: &'a HashSet<Uuid>,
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
    /// File path → package and imports of that file.
    pub import_scopes: &'a HashMap<String, Arc<ImportScope>>,
    /// The modules of the JavaScript, TypeScript and Python files, and what
    /// they declare for each other.
    pub(crate) modules: &'a ModuleIndex,
    /// The classes each class of those files extends, with their FQNs: they
    /// hold no module, and several classes may share one.
    pub class_parents: &'a HashMap<Uuid, Vec<(Uuid, String)>>,
    /// The classes of the batch among them that extend one no loaded
    /// repository declares.
    pub open_classes: &'a HashSet<Uuid>,
    /// The type each function extending one is called on, by its simple name.
    pub extended_types: &'a HashMap<Uuid, String>,
    /// Repo-relative path → the first entity of that file, for the files
    /// the batch's HTML files import scripts and stylesheets from.
    pub file_representatives: &'a HashMap<String, Uuid>,
    /// The C and C++ functions with internal linkage of source files, and the
    /// Rust functions and methods without `pub`.
    pub internal_functions: &'a HashSet<Uuid>,
    /// Repo-relative path → the names of the source files compiled with this
    /// file, those they include in turn among them ([`compiled_sources`]).
    pub included_sources: &'a HashMap<String, HashSet<String>>,
    /// The languages of the entities, dependencies' included.
    pub families: &'a HashMap<Uuid, LanguageFamily>,
    /// The languages calling a function besides its own: see
    /// [`foreign_callers`].
    pub foreign_callers: &'a HashMap<Uuid, Vec<LanguageFamily>>,
    pub(crate) rust: &'a RustIndex,
    /// FQN of the other name a C++ file gives a namespace → the path of the
    /// namespace, as the file writes it.
    pub namespace_aliases: &'a HashMap<String, String>,
    /// The types the files write of the values they declare.
    pub(crate) value_types: &'a ValueTypes,
}

/// What each file compiles with it: the names of the source files `included`
/// says it includes, those included by them, and so on (issue #212), each
/// named as [`included_as`] does.
pub(crate) fn compiled_sources(
    included: &HashMap<String, Vec<String>>,
) -> HashMap<String, HashSet<String>> {
    let mut by_name: HashMap<&str, Vec<&String>> = HashMap::new();
    for (file, sources) in included {
        by_name
            .entry(included_as(file))
            .or_default()
            .extend(sources);
    }
    included
        .iter()
        .map(|(file, sources)| {
            let mut compiled: HashSet<String> = HashSet::new();
            let mut pending: Vec<&String> = sources.iter().collect();
            while let Some(source) = pending.pop() {
                if compiled.insert(source.clone()) {
                    pending.extend(by_name.get(source.as_str()).into_iter().flatten().copied());
                }
            }
            (file.clone(), compiled)
        })
        .collect()
}

/// How the files including `path` name it: by its file name alone for a C or
/// C++ one, whose directory depends on the include paths of the compiler, and
/// by its path for a Rust one, many of which are called `mod.rs`.
fn included_as(path: &str) -> &str {
    if path.ends_with(".rs") {
        path
    } else {
        file_name(path)
    }
}

/// The functions other languages call, with those languages, by what the Rust
/// files record ([`RustFileFacts::ffi_names`]): the C ones an `extern` block
/// declares, but for those with internal linkage, and the Rust ones a file
/// exports. One exported under another name (`#[export_name = "x"]`) is added
/// to `name_to_uuids` by that name.
pub(crate) fn foreign_callers(
    rust_files: &[RustFileFacts],
    fqn_to_uuid: &HashMap<String, Uuid>,
    name_to_uuids: &mut HashMap<String, Vec<Uuid>>,
    families: &HashMap<Uuid, LanguageFamily>,
    internal_functions: &HashSet<Uuid>,
) -> HashMap<Uuid, Vec<LanguageFamily>> {
    let mut callers: HashMap<Uuid, Vec<LanguageFamily>> = HashMap::new();
    for fact in rust_files.iter().flat_map(|facts| &facts.ffi_names) {
        let Some((exported, fqn)) = fact.split_once('=') else {
            let declared = name_to_uuids.get(fact).into_iter().flatten();
            for uuid in declared {
                let is_c = families.get(uuid) == Some(&LanguageFamily::C);
                if is_c && !internal_functions.contains(uuid) {
                    callers.entry(*uuid).or_default().push(LanguageFamily::Rust);
                }
            }
            continue;
        };
        let exported = exported.split_once(' ').and_then(|(language, symbol)| {
            let language = LanguageFamily::of_export(language)?;
            Some((language, symbol, *fqn_to_uuid.get(fqn)?))
        });
        if let Some((language, symbol, uuid)) = exported {
            callers.entry(uuid).or_default().push(language);
            let named = name_to_uuids.entry(symbol.to_string()).or_default();
            if !named.contains(&uuid) {
                named.push(uuid);
            }
        }
    }
    callers
}

fn file_name(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

/// Whether the module of the Rust file `caller` is that of `declaring`, or
/// one below it, by the layout of the files: those below `foo.rs` and
/// `foo/mod.rs` are in `foo/`, those below the root of a crate beside it.
fn is_module_below(declaring: &str, caller: &str) -> bool {
    let (directory, name) = declaring.rsplit_once('/').unwrap_or(("", declaring));
    let is_root = matches!(name, "mod.rs" | "lib.rs" | "main.rs" | "build.rs")
        || matches!(
            file_name(directory),
            "bin" | "tests" | "examples" | "benches"
        );
    let modules = if is_root {
        directory
    } else {
        declaring.strip_suffix(".rs").unwrap_or(declaring)
    };
    modules.is_empty()
        || caller
            .strip_prefix(modules)
            .is_some_and(|rest| rest.starts_with('/'))
}

impl ResolutionContext<'_> {
    pub(crate) fn kind_of(&self, uuid: &Uuid) -> Option<&EntityKind> {
        self.uuid_to_kind.and_then(|kinds| kinds.get(uuid))
    }

    /// The entities code of `file` means by `fqn`, the nearest ones first
    /// ([`Projects`]). The FQN of one in no package, namespace or module is
    /// its name, which other languages may declare too (issue #245).
    pub(crate) fn declared_as(&self, fqn: &str, file: &str) -> impl Iterator<Item = Uuid> {
        let first = self.fqn_to_uuid.get(fqn);
        let declared = first.map_or(&[][..], |first| overloads_of(fqn, first, self));
        let declared = self.projects.seen_from(Cow::Borrowed(declared), file);
        let declared = self.nearest_first(declared, file);
        let declared = (0..declared.len()).map(move |place| declared[place]);
        declared.filter(move |uuid| self.is_of_callable_language(uuid, file))
    }

    /// Those of `uuids` that code of `file` means when it names them, the
    /// nearest first.
    pub(crate) fn seen_from(&self, uuids: Vec<Uuid>, file: &str) -> Vec<Uuid> {
        let seen = self.projects.seen_from(Cow::Owned(uuids), file);
        self.nearest_first(seen, file).into_owned()
    }

    /// `uuids`, those declared the nearest to `file` first.
    pub(crate) fn nearest_first<'u>(&self, uuids: Cow<'u, [Uuid]>, file: &str) -> Cow<'u, [Uuid]> {
        let file_of = |uuid: &Uuid| self.file_of(uuid);
        self.projects.nearest_first(uuids, file, file_of)
    }

    /// The kind of the first of them.
    pub(crate) fn kind_of_fqn(&self, fqn: &str, file: &str) -> Option<&EntityKind> {
        self.kind_of(&self.declared_as(fqn, file).next()?)
    }

    /// The FQN of a local entity.
    pub(crate) fn fqn_of(&self, uuid: &Uuid) -> Option<&str> {
        let fqn = self.uuid_to_fqn.and_then(|fqns| fqns.get(uuid));
        fqn.map(String::as_str)
    }

    /// The file of a local entity.
    pub(crate) fn file_of(&self, uuid: &Uuid) -> Option<&str> {
        self.uuid_to_file.get(uuid).map(String::as_str)
    }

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

    /// Whether code of `caller_file` can call `uuid`: one its language can
    /// call, except for a function only its own file and those compiled with
    /// it can: a C or C++ one with internal linkage (issue #200), or a Rust
    /// one without `pub`, callable from the modules below its own too (issue
    /// #206).
    pub(crate) fn is_callable_from(&self, uuid: &Uuid, caller_file: &str) -> bool {
        self.is_of_callable_language(uuid, caller_file)
            && (!self.internal_functions.contains(uuid)
                // `#[no_mangle] extern "C" fn` needs no `pub`.
                || self.is_exported_to(uuid, LanguageFamily::of_file(caller_file))
                || self.uuid_to_file.get(uuid).is_some_and(|file| {
                    self.are_compiled_together(file, caller_file)
                        || (file.ends_with(".rs") && is_module_below(file, caller_file))
                }))
    }

    /// Whether `uuid` is a function code in another language, `caller`, calls.
    fn is_exported_to(&self, uuid: &Uuid, caller: Option<LanguageFamily>) -> bool {
        caller.is_some_and(|caller| {
            let callers = self.foreign_callers.get(uuid);
            callers.is_some_and(|callers| callers.contains(&caller))
        })
    }

    /// Whether `uuid` is for the code of `caller_file` something of a library:
    /// a declaration of a dependency repository, or of another language.
    pub(crate) fn is_of_library(&self, uuid: &Uuid, caller_file: &str) -> bool {
        self.dependency_uuids.contains(uuid)
            || self.families.get(uuid).copied() != LanguageFamily::of_file(caller_file)
    }

    /// Whether the language of `caller_file` calls that of `uuid` by name
    /// (issue #205): one of its own family, or a function exported to it. A
    /// file or an entity of an unknown language rules nothing out. No call
    /// names a Rust module, nor a task or a plugin of a build (issue #309).
    pub(crate) fn is_of_callable_language(&self, uuid: &Uuid, caller_file: &str) -> bool {
        use EntityKind::{BuildPlugin, BuildTask, RustModule};
        let kind = self.uuid_to_kind.and_then(|kinds| kinds.get(uuid));
        if matches!(kind, Some(RustModule | BuildTask | BuildPlugin)) {
            return false;
        }
        let (Some(caller), Some(target)) = (
            LanguageFamily::of_file(caller_file),
            self.families.get(uuid).copied(),
        ) else {
            return true;
        };
        caller == target
            || caller == LanguageFamily::Data
            || self.is_exported_to(uuid, Some(caller))
    }

    /// Whether `a` and `b` are one file, or one of them includes the other,
    /// or a third file includes both (`#include "rt.c"`).
    pub(crate) fn are_compiled_together(&self, a: &str, b: &str) -> bool {
        let compiles = |file: &str, sources: &HashSet<String>, compiled: &str| {
            file == compiled || sources.contains(included_as(compiled))
        };
        a == b
            || self
                .included_sources
                .iter()
                .any(|(file, sources)| compiles(file, sources, a) && compiles(file, sources, b))
    }

    /// Those of `uuids` that code of `caller_file` can call, and means when it
    /// names them ([`Projects`]).
    pub(crate) fn callable_from<'u>(
        &self,
        uuids: &'u [Uuid],
        caller_file: &str,
    ) -> Cow<'u, [Uuid]> {
        let is_callable = |uuid: &Uuid| self.is_callable_from(uuid, caller_file);
        let callable = if uuids.iter().all(is_callable) {
            Cow::Borrowed(uuids)
        } else {
            uuids.iter().copied().filter(is_callable).collect()
        };
        self.projects.seen_from(callable, caller_file)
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

    /// Issue #212: what an included source file includes is compiled too.
    #[test]
    fn included_sources_are_followed() {
        let included = HashMap::from([
            ("src/unity.c".to_string(), vec!["mid.c".to_string()]),
            ("src/mid.c".to_string(), vec!["leaf.c".to_string()]),
            // Two files including each other.
            ("a.c".to_string(), vec!["b.c".to_string()]),
            ("b.c".to_string(), vec!["a.c".to_string()]),
        ]);
        let compiled = compiled_sources(&included);
        let names = |file: &str| {
            let mut names: Vec<&str> = compiled[file].iter().map(String::as_str).collect();
            names.sort_unstable();
            names
        };
        assert_eq!(names("src/unity.c"), ["leaf.c", "mid.c"]);
        assert_eq!(names("src/mid.c"), ["leaf.c"]);
        assert_eq!(names("a.c"), ["a.c", "b.c"]);
    }

    /// Issue #206: a private Rust function is visible in the modules below
    /// its own.
    #[test]
    fn rust_modules_are_below_their_file() {
        for (declaring, caller, below) in [
            (
                "src/pipeline/rebind.rs",
                "src/pipeline/rebind/tests.rs",
                true,
            ),
            ("src/pipeline/rebind.rs", "src/pipeline/rebinding.rs", false),
            ("src/pipeline/rebind.rs", "src/pipeline/runner.rs", false),
            ("src/pipeline/mod.rs", "src/pipeline/runner.rs", true),
            ("src/pipeline/mod.rs", "src/db/mod.rs", false),
            ("src/lib.rs", "src/db/mod.rs", true),
            ("src/lib.rs", "tests/api.rs", false),
            ("tests/api.rs", "tests/common/mod.rs", true),
            ("lib.rs", "pcm.rs", true),
            ("pcm.rs", "lib.rs", false),
        ] {
            assert_eq!(
                is_module_below(declaring, caller),
                below,
                "{declaring} {caller}"
            );
        }
    }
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
