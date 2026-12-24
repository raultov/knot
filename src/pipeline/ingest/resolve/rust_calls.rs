//! The method a Rust call on a variable with a written type binds to (issue
//! #206): that of the type, whatever the variable is called and whatever
//! other types declare a method of that name.

use std::collections::{HashMap, HashSet};

use uuid::Uuid;

use super::calls::{
    first_callable, overloads_of, pick_deterministic_candidate, resolve_homonym_fallback,
};
use super::context::ResolutionContext;
use super::rust_paths::{Reexports, WrittenPath, simple_name};
use crate::db::graph::RustType;
use crate::models::{EntityKind, ResolutionEntity, RustFileFacts};

/// The type of the `impl` blocks for any type.
const ANY_TYPE: &str = "*";

/// The std types called with the methods of another one.
const DEREFS: &[(&str, &str)] = &[
    ("String", "str"),
    ("PathBuf", "Path"),
    ("OsString", "OsStr"),
    ("CString", "CStr"),
];

/// A method of a trait: a default one, or that of an `impl` block for
/// `self_type`, by simple names.
#[derive(Debug, Clone, PartialEq, Eq)]
struct TraitMethod {
    fqn: String,
    trait_name: String,
    self_type: Option<String>,
}

/// What the Rust files say for the calls of others.
#[derive(Debug, Default)]
pub(crate) struct RustIndex {
    /// The types and traits by simple name, each FQN once.
    types: HashMap<String, Vec<RustType>>,
    reexports: Reexports,
    /// The methods of traits, by name.
    trait_methods: HashMap<String, Vec<TraitMethod>>,
    /// The `(trait, type)` pairs implemented, by simple names.
    implemented: HashSet<(String, String)>,
    /// The names each file of the batch imports, by its path.
    files: HashMap<String, RustFileFacts>,
}

impl RustIndex {
    /// The index of `types` and of the `facts` of every file, those of the
    /// `batch` included.
    pub(crate) fn new(
        mut types: Vec<RustType>,
        facts: &[RustFileFacts],
        batch: &[ResolutionEntity],
    ) -> Self {
        // A walk of the batch and of the graph gives a type more than once.
        types.sort_by(|a, b| a.fqn.cmp(&b.fqn));
        types.dedup();
        let mut index = Self {
            reexports: Reexports::new(facts.iter().flat_map(|facts| &facts.reexports)),
            files: batch
                .iter()
                .filter(|entity| !entity.rust_file.imported.is_empty())
                .map(|entity| (entity.file_path.clone(), entity.rust_file.clone()))
                .collect(),
            ..Self::default()
        };
        for found in types {
            index
                .types
                .entry(found.name.clone())
                .or_default()
                .push(found);
        }
        for recorded in facts.iter().flat_map(|facts| &facts.trait_methods) {
            index.add_trait_method(recorded);
        }
        index
    }

    /// Add one of [`RustFileFacts::trait_methods`].
    fn add_trait_method(&mut self, recorded: &str) {
        let Some((fqn, of)) = recorded.split_once('=') else {
            return;
        };
        let (trait_name, self_type) = match of.split_once(" for ") {
            Some((trait_name, self_type)) => (trait_name, Some(self_type.to_string())),
            None => (of, None),
        };
        if fqn.is_empty() {
            self.implemented
                .extend(self_type.map(|of| (trait_name.to_string(), of)));
            return;
        }
        let method = TraitMethod {
            fqn: fqn.to_string(),
            trait_name: trait_name.to_string(),
            self_type,
        };
        let methods = self
            .trait_methods
            .entry(simple_name(fqn).to_string())
            .or_default();
        if !methods.contains(&method) {
            methods.push(method);
        }
    }

    /// The types `written` names.
    fn types_named(&self, written: WrittenPath<'_>) -> Vec<&RustType> {
        written.names(|name| {
            let named = self.types.get(name).into_iter().flatten();
            named.map(|found| (found, found.fqn.as_str())).collect()
        })
    }

    /// The type or trait the FQN `path`, which none has, leads to through the
    /// `pub use` of other modules.
    pub(super) fn reexported_type(&self, path: &str, ctx: &ResolutionContext<'_>) -> Option<Uuid> {
        let is_type = |uuid: &&Uuid| {
            let kind = ctx.uuid_to_kind.and_then(|kinds| kinds.get(uuid));
            kind.is_some_and(EntityKind::is_type_like)
        };
        self.reexports.follow(path).iter().skip(1).find_map(|fqn| {
            let uuid = ctx.fqn_to_uuid.get(fqn)?;
            overloads_of(fqn, uuid, ctx).iter().find(is_type).copied()
        })
    }

    /// Whether `simple` names a trait of the index.
    fn declares_trait(&self, simple: &str) -> bool {
        let mut named = self.types.get(simple).into_iter().flatten();
        named.any(|found| found.is_trait)
    }

    /// Whether `trait_name` is implemented for the type `name`, or for any.
    fn implements(&self, trait_name: &str, names: &[&str]) -> bool {
        names.iter().any(|name| {
            self.implemented
                .contains(&(trait_name.to_string(), name.to_string()))
        })
    }
}

/// The method a call of `method` on a variable of the types `receiver_types`
/// (see [`crate::models::ReferenceIntent::RustTypedCall`]) binds to:
///
/// 1. the one the type declares, in any of its `impl` blocks;
/// 2. for a trait (`dyn Store`, `T: Store`), whose methods without a body are
///    not entities, the only one of that name among those implementing it;
/// 3. else one its trait gives the type: a default method, or one of an
///    `impl` block for a type of another crate or for any type.
///
/// `None` for a method of a type outside the index (`Vec::len`), or of a
/// trait derived or declared outside it.
pub(super) fn resolve_typed_call(
    method: &str,
    receiver_types: &[String],
    caller_file: &str,
    ctx: &ResolutionContext<'_>,
) -> Option<Uuid> {
    let mut through_traits: Vec<&RustType> = Vec::new();
    let mut is_opaque = false;
    for path in receiver_types {
        let written = WrittenPath {
            path,
            reexports: &ctx.rust.reexports,
            crates: ctx.rust_crates,
        };
        let types = ctx.rust.types_named(written);
        if let Some(uuid) = declared_member(written, &types, method, caller_file, ctx) {
            return Some(uuid);
        }
        through_traits.extend(types.iter().filter(|found| found.is_trait));
        // `type Shared = Arc<State>;` and `impl Deref for Handler` lead to
        // the methods of a type not read here.
        is_opaque |= types.iter().any(|found| {
            found.is_alias || (!found.is_trait && ctx.rust.implements("Deref", &[&found.name]))
        });
    }
    let methods = ctx
        .rust
        .trait_methods
        .get(method)
        .map_or(&[][..], Vec::as_slice);
    if !through_traits.is_empty() {
        let of_trait = |found: &&TraitMethod| {
            through_traits
                .iter()
                .any(|bound| bound.name == found.trait_name)
        };
        let of_bounds: Vec<&TraitMethod> = methods.iter().filter(of_trait).collect();
        // One of a supertrait otherwise, never of a std one the bounds add
        // (`T: Store + Clone`).
        let of_index: Vec<&TraitMethod> = methods
            .iter()
            .filter(|found| ctx.rust.declares_trait(&found.trait_name))
            .collect();
        return only_method(&of_bounds, caller_file, ctx)
            .or_else(|| only_method(&of_index, caller_file, ctx));
    }
    if is_opaque && let Some(uuids) = ctx.name_to_uuids.get(method) {
        return resolve_homonym_fallback(uuids, None, None, caller_file, ctx);
    }

    let mut names: Vec<&str> = receiver_types
        .iter()
        .map(|path| simple_name(path))
        .collect();
    names.extend(
        DEREFS
            .iter()
            .filter(|(from, _)| names.contains(from))
            .map(|(_, to)| *to)
            .collect::<Vec<_>>(),
    );
    names.push(ANY_TYPE);
    let in_scope = ctx.rust.files.get(caller_file)?;
    let given: Vec<&TraitMethod> = methods
        .iter()
        .filter(|found| in_scope.may_import(&found.trait_name))
        .filter(|found| match &found.self_type {
            Some(self_type) => names.contains(&self_type.as_str()),
            None => ctx.rust.implements(&found.trait_name, &names),
        })
        .collect();
    only_method(&given, caller_file, ctx)
}

/// The method the type `written` names declares: by the FQN of one of
/// `types`, those the index has, or by the path itself, for a type a macro
/// declares; else in an `impl` block anchored at another path of that type,
/// which its file imports through a re-export.
fn declared_member(
    written: WrittenPath<'_>,
    types: &[&RustType],
    method: &str,
    caller_file: &str,
    ctx: &ResolutionContext<'_>,
) -> Option<Uuid> {
    let callable = |fqn: &str, uuid: &Uuid| first_callable(fqn, uuid, caller_file, ctx);
    let mut owners: Vec<String> = types.iter().map(|found| found.fqn.clone()).collect();
    if owners.is_empty() {
        owners = written.followed();
    }
    let members: Vec<(String, Uuid)> = owners
        .iter()
        .filter_map(|owner| {
            let fqn = format!("{owner}::{method}");
            let uuid = callable(&fqn, ctx.fqn_to_uuid.get(&fqn)?)?;
            Some((fqn, uuid))
        })
        .collect();
    let nearest = |found: &[(&str, Uuid)]| {
        pick_deterministic_candidate(found, Some((caller_file, ctx.uuid_to_file)))
    };
    let members: Vec<(&str, Uuid)> = members.iter().map(|(f, u)| (f.as_str(), *u)).collect();
    if let Some(uuid) = nearest(&members) {
        return Some(uuid);
    }

    let name = types
        .first()
        .map_or_else(|| simple_name(written.path), |found| found.name.as_str());
    let entries = ctx.class_member_index.get(&format!("{name}.{method}"))?;
    let elsewhere = |name: &str| -> Vec<((&str, Uuid), &str)> {
        entries
            .iter()
            .filter_map(|(fqn, uuid)| {
                let owner = fqn.strip_suffix(method)?.strip_suffix("::")?;
                (simple_name(owner) == name).then_some(((fqn.as_str(), *uuid), owner))
            })
            .filter_map(|((fqn, uuid), owner)| Some(((fqn, callable(fqn, &uuid)?), owner)))
            .collect()
    };
    let found: Vec<(&str, Uuid)> = if types.is_empty() {
        written.names(elsewhere)
    } else {
        elsewhere(name)
            .into_iter()
            .filter(|(_, owner)| {
                let owner = WrittenPath {
                    path: owner,
                    ..written
                };
                let named = ctx.rust.types_named(owner);
                named.iter().any(|found| types.contains(found))
            })
            .map(|(member, _)| member)
            .collect()
    };
    nearest(&found)
}

/// The method `methods` give the caller, when they are a single one of its
/// file or of the index.
fn only_method(
    methods: &[&TraitMethod],
    caller_file: &str,
    ctx: &ResolutionContext<'_>,
) -> Option<Uuid> {
    let uuids: Vec<Uuid> = methods
        .iter()
        .filter_map(|method| {
            let uuid = ctx.fqn_to_uuid.get(&method.fqn)?;
            Some(overloads_of(&method.fqn, uuid, ctx))
        })
        .flatten()
        .copied()
        .collect();
    resolve_homonym_fallback(&uuids, None, None, caller_file, ctx)
}

#[cfg(test)]
mod tests {
    use super::super::resolve_reference_intents;
    use super::super::test_utils::{edges_of_repo, mock_resolution_entity_with_kind};
    use crate::models::EntityKind::{
        CargoPackage, RustFunction, RustMethod, RustStruct, RustTrait, RustTypeAlias,
    };
    use crate::models::{EntityKind, ReferenceIntent, RelationshipType, ResolutionEntity};

    /// The entity `fqn` of `src/<module>.rs`.
    fn entity(fqn: &str, kind: EntityKind) -> ResolutionEntity {
        let segments: Vec<&str> = fqn.split("::").collect();
        let file = format!("src/{}.rs", segments.get(1).unwrap_or(&"lib"));
        let name = segments[segments.len() - 1];
        mock_resolution_entity_with_kind(name, fqn, None, &file, kind)
    }

    /// The crate `qa`: two types declaring `len`, a trait with a default
    /// method, and its `impl` blocks.
    fn declared() -> Vec<ResolutionEntity> {
        let mut entities = vec![
            entity("qa", CargoPackage),
            entity("qa::pcm::Pcm", RustStruct),
            entity("qa::pcm::Pcm::len", RustMethod),
            entity("qa::pcm::Pcm::load", RustMethod),
            entity("qa::ring::Ring", RustStruct),
            entity("qa::ring::Ring::len", RustMethod),
            entity("qa::ring::Ring::only", RustMethod),
            entity("qa::ring::Shared", RustTypeAlias),
            entity("qa::store::Store", RustTrait),
            entity("qa::store::describe", RustFunction),
            entity("qa::ext::Vec::shout", RustMethod),
            entity("qa::ext::Shout::cry", RustMethod),
            // A type no file declares, of a macro or of a build script.
            entity("qa::proto::Message::check", RustMethod),
            // Imported by the block through a re-export.
            entity("qa::prelude::Ring::drain", RustMethod),
        ];
        entities[0].rust_file.reexports =
            ["qa::prelude::Ring=qa::ring::Ring", "qa::prelude::*=qa::pcm"]
                .map(str::to_string)
                .into();
        entities[1].rust_file.trait_methods = [
            "=Store for Pcm",
            "qa::pcm::Pcm::load=Store for Pcm",
            "qa::store::describe=Store",
            "=Shout for Vec",
            "qa::ext::Vec::shout=Shout for Vec",
            "=Shout for str",
            "qa::ext::Shout::cry=Shout for str",
        ]
        .map(str::to_string)
        .into();
        entities
    }

    /// The FQN `src/app.rs`, importing `imported`, calls `method` of on a
    /// variable of the types `receiver_types`.
    fn called(receiver_types: &[&str], method: &str, imported: &[&str]) -> Option<String> {
        let mut entities = declared();
        let mut caller = entity("qa::app::caller", RustFunction);
        caller.rust_file.imported = imported.iter().map(|name| name.to_string()).collect();
        caller
            .reference_intents
            .push(ReferenceIntent::RustTypedCall {
                method: method.to_string(),
                receiver_types: receiver_types.iter().map(|path| path.to_string()).collect(),
                line: 1,
            });
        entities.push(caller);
        resolve_reference_intents(&mut entities);
        let relationships = &entities[entities.len() - 1].relationships;
        assert!(relationships.len() < 2);
        let target = relationships.first()?.0;
        let target = entities.iter().find(|e| e.uuid == target)?;
        Some(target.fqn.clone())
    }

    /// Issue #206: the written type decides, whatever other types declare.
    #[test]
    fn a_written_type_decides_the_method() {
        for (written, method, expected) in [
            ("qa::pcm::Pcm", "len", Some("qa::pcm::Pcm::len")),
            ("qa::ring::Ring", "len", Some("qa::ring::Ring::len")),
            // Through the re-exports of a module, or a glob import of it.
            ("qa::prelude::Ring", "len", Some("qa::ring::Ring::len")),
            ("qa::prelude::*::Pcm", "len", Some("qa::pcm::Pcm::len")),
            ("qa::*::Pcm", "len", Some("qa::pcm::Pcm::len")),
            // An `impl` block anchored at the re-export.
            ("qa::ring::Ring", "drain", Some("qa::prelude::Ring::drain")),
            (
                "qa::proto::Message",
                "check",
                Some("qa::proto::Message::check"),
            ),
            // The type declares no such method: another's is not called.
            ("qa::pcm::Pcm", "only", None),
            // Types outside the index.
            ("str", "len", None),
            ("qa::*::Vec", "only", None),
            ("std::collections::HashMap", "only", None),
            ("serde_json::Pcm", "len", None),
            // What an alias names is not read.
            ("qa::ring::Shared", "only", Some("qa::ring::Ring::only")),
            ("qa::ring::Shared", "len", None),
        ] {
            let found = called(&[written], method, &[]);
            assert_eq!(found.as_deref(), expected, "{written}.{method}()");
        }
        assert_eq!(called(&[], "only", &[]), None);
    }

    /// A trait gives its methods to the types it is implemented for, where it
    /// is in scope, and to the values known by it.
    #[test]
    fn a_trait_gives_its_methods() {
        let (pcm, store) = ("qa::pcm::Pcm", "qa::store::Store");
        let describe = Some("qa::store::describe");
        for (written, method, imported, expected) in [
            (pcm, "describe", "Store", describe),
            (pcm, "describe", "*", describe),
            (pcm, "describe", "Other", None),
            ("qa::ring::Ring", "describe", "Store", None),
            (store, "describe", "", describe),
            (store, "load", "", Some("qa::pcm::Pcm::load")),
            (store, "only", "", None),
            ("qa::*::Vec", "shout", "Shout", Some("qa::ext::Vec::shout")),
            ("qa::*::Vec", "shout", "", None),
            ("qa::*::String", "cry", "Shout", Some("qa::ext::Shout::cry")),
            ("qa::*::Vec", "cry", "Shout", None),
        ] {
            let found = called(&[written], method, &[imported]);
            assert_eq!(found.as_deref(), expected, "{written}.{method}()");
        }
        // `T: Clone + Store`.
        let bounds = ["qa::*::Clone", store];
        assert_eq!(called(&bounds, "describe", &[]).as_deref(), describe);
    }

    /// `impl Deref for Handler` leads to the methods of another type.
    #[test]
    fn a_type_with_deref_keeps_the_name_lookup() {
        let mut entities = declared();
        entities[1]
            .rust_file
            .trait_methods
            .push("=Deref for Pcm".to_string());
        let mut caller = entity("qa::app::caller", RustFunction);
        caller
            .reference_intents
            .push(ReferenceIntent::RustTypedCall {
                method: "only".to_string(),
                receiver_types: vec!["qa::pcm::Pcm".to_string()],
                line: 1,
            });
        entities.push(caller);
        resolve_reference_intents(&mut entities);
        let found = entities[entities.len() - 1].relationships[0].0;
        assert_eq!(found, entities[6].uuid);
    }

    const MANIFEST: (&str, &str) = (
        "Cargo.toml",
        "[package]\nname = \"qa\"\nversion = \"0.1.0\"\nedition = \"2024\"\n",
    );

    /// The calls of the crate `qa` with `files`.
    fn calls_of(files: &[(&str, &str)]) -> Vec<String> {
        edges_of_repo(&[&[MANIFEST], files].concat(), &RelationshipType::Calls)
    }

    /// The calls `src/app.rs` makes, `src/lib.rs` declaring what it calls.
    fn calls_of_app(lib: &str, app: &str) -> Vec<String> {
        calls_of(&[("src/lib.rs", lib), ("src/app.rs", app)])
    }

    /// Issue #206: a chain is of the type of its last call, a constructor's
    /// of the type it is called on.
    #[test]
    fn a_receiver_is_typed_by_what_it_is() {
        let types = "pub mod app;\npub struct Settings;\nimpl Settings {\n    \
                     pub fn from_env() -> Self { Settings }\n    \
                     pub fn new_builder() -> Builder { Builder }\n}\n\
                     pub struct Client;\nimpl Client {\n    pub fn send_all(&self) {}\n}\n\
                     pub struct Builder;\nimpl Builder {\n    pub fn retries(&self) {}\n}\n";
        for (body, expected) in [
            (
                "Settings::from_env().client().send_all();",
                "run -> qa::Client::send_all",
            ),
            (
                "let b = Settings::new_builder(); b.retries();",
                "run -> qa::Builder::retries",
            ),
            (
                "info!(retries = b.retries(), \"x\");",
                "run -> qa::Builder::retries",
            ),
        ] {
            let app = format!("use crate::Settings;\npub fn run() {{\n    {body}\n}}\n");
            let calls = calls_of_app(types, &app);
            assert!(calls.contains(&expected.to_string()), "{body}: {calls:?}");
        }
    }

    /// A free function or a private one never makes a std method the only one
    /// of its name.
    #[test]
    fn a_function_leaves_a_std_name_ambiguous() {
        let calls = calls_of(&[
            (
                "src/lib.rs",
                "mod app;\nmod list;\npub struct Pool;\nimpl Pool {\n    \
                 pub fn collect(self) {}\n    pub fn settle(self) {}\n}\n",
            ),
            ("src/list.rs", "fn collect() {}\nfn settle() {}\n"),
            (
                "src/app.rs",
                "pub fn run(v: &[u8]) {\n    let it = v.iter();\n    it.collect();\n}\n\
                 pub fn other() {\n    let it = make();\n    it.settle();\n}\n",
            ),
        ]);
        assert_eq!(calls, ["other -> qa::Pool::settle"]);
    }

    /// The metavariable of a macro is a receiver of an unknown type.
    #[test]
    fn a_macro_calls_methods_on_its_variables() {
        let lib = "pub mod app;\npub struct Log;\nimpl Log {\n    pub fn emit(&self) {}\n}\n";
        let app = "macro_rules! log {\n    ($log:expr) => { $log.emit() };\n}\n";
        assert_eq!(calls_of_app(lib, app), ["log -> qa::Log::emit"]);
    }

    /// What a trait gives a type, and what it does not.
    #[test]
    fn a_trait_implemented_for_a_pointer_or_a_reference() {
        let arc = "use std::sync::Arc;\npub mod app;\npub struct State;\n\
                   pub trait Service {\n    fn run(&self);\n}\n\
                   impl Service for Arc<State> {\n    fn run(&self) {}\n}\n";
        let app = "use crate::{Service, State};\nuse std::sync::Arc;\n\
                   pub fn start(s: Arc<State>) { s.run(); }\n\
                   pub fn lent(s: &State) { s.run(); }\n";
        assert_eq!(calls_of_app(arc, app), ["start -> qa::Arc::run"]);

        let sink = "pub mod app;\npub struct Sink;\npub trait Put {\n    fn put(&self);\n}\n\
                    impl Put for &Sink {\n    fn put(&self) {}\n}\n";
        let app = "use crate::{Put, Sink};\npub fn sink(s: &Sink) { s.put(); }\n\
                   pub fn bytes(v: Vec<u8>) { v.put(); }\n";
        let calls = calls_of_app(sink, app);
        assert_eq!(calls.len(), 1, "{calls:?}");
        assert!(calls[0].starts_with("sink -> "), "{calls:?}");

        // `clone` is of `Clone`, no supertrait of `Store`.
        let bounds = "pub mod app;\npub trait Base {\n    fn open(&self) {}\n}\n\
                      pub trait Store: Base {}\npub struct Tape;\n\
                      impl Clone for Tape {\n    fn clone(&self) -> Self { Tape }\n}\n";
        let app = "use crate::{Base, Store};\n\
                   pub fn dup<S: Store + Clone>(s: &S) {\n    s.clone();\n    s.open();\n}\n";
        assert_eq!(calls_of_app(bounds, app), ["dup -> qa::open"]);
    }

    /// Issue #205: declaring a C function opens it, not its homonyms.
    #[test]
    fn a_foreign_name_opens_no_homonym() {
        let lib = "pub mod door;\nunsafe extern \"C\" {\n    fn reset();\n    fn close();\n}\n\
                   pub fn rust_reset() { unsafe { reset() } }\n\
                   pub fn rust_close(f: Handle) { f.close(); }\n";
        let door = "pub struct Door;\nimpl Door {\n    fn close(&self) {}\n}\n";
        let caller = "void b_run(void) {\n    reset();\n}\n";
        let with = |storage: &str| {
            let a =
                format!("{storage}void reset(void) {{}}\nvoid a_run(void) {{\n    reset();\n}}\n");
            calls_of(&[
                ("src/lib.rs", lib),
                ("src/door.rs", door),
                ("c/a.c", &a),
                ("c/b.c", caller),
            ])
        };
        assert_eq!(with("static "), ["a_run -> reset"]);
        assert_eq!(
            with(""),
            ["a_run -> reset", "b_run -> reset", "rust_reset -> reset"]
        );
    }

    /// The functions Rust exports, by the name each language calls them by.
    #[test]
    fn other_languages_call_what_rust_exports() {
        let lib = "#[unsafe(export_name = \"rs_sym\")]\nextern \"C\" fn renamed() {}\n\
                   #[pyfunction]\nfn fast_sum() {}\npub fn hidden() {}\n\
                   #[wasm_bindgen]\npub fn draw() {}\n";
        let calls = calls_of(&[
            ("src/lib.rs", lib),
            (
                "c/a.c",
                "void c_run(void) {\n    rs_sym();\n    fast_sum();\n}\n",
            ),
            (
                "py/a.py",
                "def py_run():\n    fast_sum()\n    hidden()\n    draw()\n",
            ),
        ]);
        assert_eq!(calls, ["c_run -> qa::renamed", "py_run -> qa::fast_sum"]);
    }

    /// `#[path = "imp/mod.rs"]` compiles that file, no other `mod.rs`.
    #[test]
    fn a_path_attribute_names_one_file() {
        let calls = calls_of(&[
            (
                "src/lib.rs",
                "#[path = \"imp/mod.rs\"]\nmod sys;\nmod other;\nfn settle() {}\n",
            ),
            ("src/imp/mod.rs", "pub fn sys_run() { warm(); }\n"),
            (
                "src/other/mod.rs",
                "fn warm() {}\npub fn own() { warm(); }\n",
            ),
            ("shared/x.rs", "fn unused() {}\n"),
        ]);
        assert_eq!(calls, ["own -> qa::other::warm"]);
        let calls = calls_of(&[
            (
                "src/deep/mod.rs",
                "#[path = \"../../gen/x.rs\"]\nmod x;\nfn settle() {}\n",
            ),
            ("gen/x.rs", "pub fn x_run() { settle(); }\n"),
            ("other/x.rs", "pub fn y_run() { settle(); }\n"),
        ]);
        assert_eq!(calls, ["x_run -> qa::deep::settle"]);
    }

    /// Issue #219: a type reference follows `pub use` as a trait does.
    #[test]
    fn a_type_reference_follows_a_reexport() {
        let files = [
            MANIFEST,
            (
                "src/lib.rs",
                "pub mod a;\npub mod app;\npub mod b;\npub mod prelude;\n",
            ),
            ("src/a.rs", "pub struct Config;\n"),
            ("src/b.rs", "pub struct Config;\n"),
            ("src/prelude.rs", "pub use crate::b::Config;\n"),
            (
                "src/app.rs",
                "use crate::prelude::Config;\npub fn run(_: &Config) {}\n",
            ),
        ];
        let references = edges_of_repo(&files, &RelationshipType::References);
        let expected = "run -> qa::b::Config".to_string();
        assert!(references.contains(&expected), "{references:?}");
        assert!(
            !references
                .iter()
                .any(|edge| edge.starts_with("run") && edge.ends_with("a::Config")),
            "{references:?}"
        );
    }
}
