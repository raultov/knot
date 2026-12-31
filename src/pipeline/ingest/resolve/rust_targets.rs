//! The crates of a Rust package (issue #297).
//!
//! `src/lib.rs` is the root of one, `src/main.rs` that of another, and so is
//! each binary of `src/bin`. The FQNs of all of them start with the name of the
//! library: `demo::helper` may be a function of the library and another one of
//! the binary. Resolution gives each binary a name of its own, `demo#1`, that
//! nothing stores: its code finds what its own crate declares first, that of
//! the library finds nothing of a binary, and the name of the library written
//! in any of them means the library.
//!
//! The files of a crate are those its `mod` declarations lead to, from its
//! root. One of several crates is named after the library when that has it, and
//! each binary sees its module as one it re-exports. So is one that no root
//! leads to, whose `mod` a macro may write: it may be of any of them.

use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet, HashMap};

use super::module_paths::is_below;
use super::rust_paths::crate_of;
use crate::db::graph::{EntityMappings, RustFile};
use crate::models::{ResolutionEntity, RustFileFacts};
use crate::pipeline::parser::languages::rust::{GLOB, OR, UNTOLD, USED_AS};

/// What separates the name of a package's library from the numbers of the
/// binaries a file is compiled in, in the name of their crate, and what
/// separates these: `demo#1`, `demo#1+2`.
const BINARY: char = '#';
const AND: char = '+';

/// What separates a trait from the type it is implemented for.
const FOR: &str = " for ";

/// A Rust file of the repository, by what it says of the crates it is in.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct CompiledFile<'a> {
    /// [`RustFileFacts::targets`], empty for one that an earlier version of
    /// knot indexed.
    pub(crate) targets: &'a [String],
    /// [`crate::models::ParsedEntity::included_sources`].
    pub(crate) included: &'a [String],
}

/// The local Rust files by their paths.
pub(crate) type CompiledFiles<'a> = BTreeMap<&'a str, CompiledFile<'a>>;

/// What a file is, as [`RustFileFacts::targets`] tells it.
struct Placed<'a> {
    /// The path of its module.
    module: &'a str,
    root: Option<Root>,
    /// The files its `mod` declarations may name, and those it includes.
    others: Vec<Cow<'a, str>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Root {
    Library,
    Binary,
}

impl<'a> Placed<'a> {
    /// `None` for a file that does not tell what it is.
    fn of(file: CompiledFile<'a>) -> Option<Self> {
        let mut own = None;
        let mut others: Vec<Cow<'_, str>> = file.included.iter().map(Cow::from).collect();
        for (kind, path) in file.targets.iter().filter_map(|told| told.split_once(' ')) {
            match kind {
                "lib" => own = Some((path, Some(Root::Library))),
                "bin" => own = Some((path, Some(Root::Binary))),
                "in" => own = Some((path, None)),
                _ => others.extend([format!("{path}.rs"), format!("{path}/mod.rs")].map(Cow::from)),
            }
        }
        own.map(|(module, root)| Self {
            module,
            root,
            others,
        })
    }
}

/// Files, each with the roots leading to it.
pub(crate) type RootsOfFiles = BTreeMap<String, BTreeSet<String>>;

/// The roots leading to each of `files` that is not of a library alone, in the
/// packages with a binary beside another crate: none for one that no `mod`
/// tells the crate of.
pub(crate) fn roots_of_files(files: &CompiledFiles<'_>) -> RootsOfFiles {
    let layout = Layout::of(files);
    let mut found = RootsOfFiles::new();
    for (file, placed) in &layout.files {
        let roots = layout.roots.get(crate_of(placed.module));
        let Some(roots) = roots.filter(|roots| roots.is_told_apart()) else {
            continue;
        };
        let none = BTreeSet::new();
        let leading = layout.leading_to.get(file).unwrap_or(&none);
        let is_of_library = |root: &&str| roots.0.get(root) == Some(&Root::Library);
        if leading.is_empty() || !leading.iter().all(is_of_library) {
            let leading = leading.iter().map(|root| root.to_string());
            found.insert(file.to_string(), leading.collect());
        }
    }
    found
}

/// The roots of the crates sharing a name, by file.
#[derive(Default)]
struct Roots<'a>(BTreeMap<&'a str, Root>);

impl Roots<'_> {
    fn is_told_apart(&self) -> bool {
        self.0.len() > 1 && self.0.values().any(|root| *root == Root::Binary)
    }
}

/// How the files make crates.
#[derive(Default)]
struct Layout<'a> {
    files: BTreeMap<&'a str, Placed<'a>>,
    /// Name of a crate → its roots.
    roots: BTreeMap<&'a str, Roots<'a>>,
    /// File → the roots of its package leading to it.
    leading_to: HashMap<&'a str, BTreeSet<&'a str>>,
}

impl<'a> Layout<'a> {
    /// Nothing while a file does not tell what it is: it may be a root, or
    /// declare the modules of one.
    fn of(files: &CompiledFiles<'a>) -> Self {
        let placed = files
            .iter()
            .map(|(path, file)| Some((*path, Placed::of(*file)?)));
        let Some(files) = placed.collect::<Option<BTreeMap<_, _>>>() else {
            return Self::default();
        };
        let mut layout = Self {
            files,
            ..Self::default()
        };
        for (path, placed) in &layout.files {
            if let Some(root) = placed.root {
                let of_name = layout.roots.entry(crate_of(placed.module)).or_default();
                of_name.0.insert(path, root);
            }
        }
        let told_apart = layout.roots.iter().filter(|(_, r)| r.is_told_apart());
        for (name, roots) in told_apart {
            for root in roots.0.keys() {
                for file in layout.compiled_from(root) {
                    if crate_of(layout.files[file].module) == *name {
                        layout.leading_to.entry(file).or_default().insert(root);
                    }
                }
            }
        }
        layout
    }

    /// The files the `mod` declarations lead to from `root`, itself included.
    fn compiled_from(&self, root: &str) -> BTreeSet<&'a str> {
        let mut found = BTreeSet::new();
        let mut pending = vec![root];
        while let Some(file) = pending.pop() {
            if let Some((path, placed)) = self.files.get_key_value(file)
                && found.insert(*path)
            {
                pending.extend(placed.others.iter().map(AsRef::as_ref));
            }
        }
        found
    }
}

/// How the code of a file names what its crates declare.
#[derive(Debug)]
struct Names {
    /// What its FQNs start with: the name of its package's library.
    package: String,
    /// What those of its entities start with for the resolver.
    own: String,
    /// What a path of its crate may start with, the likeliest first.
    seen: Vec<String>,
}

impl Names {
    /// `path`, one of an entity of the file.
    fn own<'p>(&self, path: &'p str) -> Cow<'p, str> {
        renamed(path, Some((&self.package, &self.own)))
    }

    /// `text`, a path or several, in each crate of the file: a path of its crate
    /// is another one in each.
    fn in_each(&self, text: &str) -> Vec<String> {
        let seen = self.seen.iter();
        seen.map(|name| renamed(text, Some((&self.package, name))).into_owned())
            .collect()
    }

    /// `path`, one or several, in each crate of the file. In a binary, one that
    /// names nothing of it may go through an import that its file alone knows,
    /// `use demo::parse; mod tests { … super::parse() }`: it is then looked for
    /// in the library, but for a name that a glob import or nothing brings.
    fn written(&self, path: &str) -> String {
        let is_told = |path: &&str| !path.split("::").any(|name| name == GLOB || name == UNTOLD);
        let in_library = path.split(OR).filter(is_told);
        let in_library = in_library.map(|path| renamed(path, None).into_owned());
        let paths = path.split(OR).flat_map(|path| self.in_each(path));
        let mut written: Vec<String> = Vec::new();
        for path in paths.chain(in_library) {
            if !written.contains(&path) {
                written.push(path);
            }
        }
        written.join(&OR.to_string())
    }

    /// `<trait> for <type>` in each crate of the file.
    fn implemented(&self, fact: &str) -> Vec<String> {
        match (self.seen.as_slice(), fact.split_once(FOR)) {
            ([_], Some((of_trait, of_type))) => {
                let paths = [of_trait, of_type].map(|path| self.written(path));
                vec![paths.join(FOR)]
            }
            _ => self.in_each(fact),
        }
    }

    /// One of [`RustFileFacts::reexports`]. A type is used as one other,
    /// whatever its crates.
    fn reexported(&self, fact: &str) -> Vec<String> {
        match fact.split_once('=') {
            Some((of_type, target)) if of_type.ends_with(USED_AS) => {
                vec![format!("{}={}", self.own(of_type), self.written(target))]
            }
            _ => self.in_each(fact),
        }
    }

    /// One of [`RustFileFacts::ffi_names`]: `c rs_add=demo::rs_add`.
    fn exported(&self, fact: &str) -> Vec<String> {
        vec![match fact.split_once('=') {
            Some((symbol, function)) => format!("{symbol}={}", self.own(function)),
            None => fact.to_string(),
        }]
    }

    /// One of [`RustFileFacts::trait_methods`].
    fn trait_method(&self, fact: &str) -> Vec<String> {
        let (method, of) = fact.split_once('=').unwrap_or((fact, ""));
        let method = self.own(method);
        let of = self.implemented(of).into_iter();
        of.map(|of| format!("{method}={of}")).collect()
    }
}

/// The names of the crates of each Rust file.
#[derive(Debug, Default)]
pub(crate) struct Targets {
    /// The files compiled in another crate than the library of their package,
    /// or that may be.
    files: HashMap<String, Names>,
    /// What each binary sees of the files it shares.
    reexports: Vec<String>,
    /// File → the modules of binaries that it has without being of them.
    included: HashMap<String, Vec<String>>,
}

impl Targets {
    pub(crate) fn of(files: &CompiledFiles<'_>) -> Self {
        let layout = Layout::of(files);
        let mut targets = Self::default();
        for (name, roots) in layout.roots.iter().filter(|(_, r)| r.is_told_apart()) {
            let crates: BTreeMap<&str, String> = roots
                .0
                .iter()
                .enumerate()
                .map(|(place, (file, root))| match root {
                    Root::Library => (*file, name.to_string()),
                    Root::Binary => (*file, format!("{name}{BINARY}{place}")),
                })
                .collect();
            let (own, others): (Vec<_>, Vec<_>) =
                (layout.files.iter()).partition(|(_, placed)| crate_of(placed.module) == *name);
            // File → those of other crates that compile it as theirs.
            let mut elsewhere: HashMap<&str, Vec<&str>> = HashMap::new();
            for (file, placed) in others {
                for included in &placed.others {
                    elsewhere.entry(included).or_default().push(file);
                }
            }
            for (file, placed) in own {
                let names = names_of(file, name, &crates, layout.leading_to.get(file));
                let module = &placed.module[name.len()..];
                let others = names.seen.iter().filter(|seen| **seen != names.own);
                let given = others.map(|seen| format!("{seen}{module}={}{module}", names.own));
                targets.reexports.extend(given);
                // The files beside `src/tool.rs` do not tell it is their root.
                if let Some(root) = crates.get(file)
                    && !module.is_empty()
                    && !module.starts_with("::bin::")
                {
                    let given = format!("{root}::{GLOB}={}{module}", names.own);
                    targets.reexports.push(given);
                }
                // `#[path = "../src/cli.rs"] mod cli;` in a test.
                if let Some(including) = elsewhere.get(file)
                    && names.own != *name
                {
                    let path = format!("{}{module}", names.own);
                    targets.reexports.push(format!("{name}{module}={path}"));
                    for including in including {
                        let included = targets.included.entry(including.to_string());
                        included.or_default().push(path.clone());
                    }
                }
                if names.seen != [*name] {
                    targets.files.insert(file.to_string(), names);
                }
            }
        }
        targets
    }

    /// Those of the files of the graph, whose `mappings` were read from it, and
    /// of the `entities` of the batch.
    pub(super) fn of_index(entities: &[ResolutionEntity], mappings: &EntityMappings) -> Self {
        let mut files = CompiledFiles::new();
        let stored = mappings.local_entities.values().map(|e| &e.file_path);
        for path in stored.chain(entities.iter().map(|e| &e.file_path)) {
            if path.ends_with(".rs") {
                files.entry(path).or_default();
            }
        }
        let stored = mappings.rust_files.iter();
        let stored = stored.filter_map(|file| Some((file.path.as_ref()?, &file.facts)));
        let of_batch = entities.iter().map(|e| (&e.file_path, &e.rust_file));
        for (path, facts) in stored.chain(of_batch) {
            if !facts.targets.is_empty() {
                files.entry(path).or_default().targets = &facts.targets;
            }
        }
        let stored = mappings.included_sources.iter();
        let of_batch = entities.iter().map(|e| (&e.file_path, &e.included_sources));
        for (path, included) in stored.chain(of_batch) {
            if let Some(file) = files.get_mut(path.as_str())
                && !included.is_empty()
            {
                file.included = included;
            }
        }
        Self::of(&files)
    }

    /// The FQN the resolver knows `fqn`, one `file` declares, by.
    pub(crate) fn fqn<'f>(&self, file: &str, fqn: &'f str) -> Cow<'f, str> {
        match self.files.get(file) {
            Some(names) => names.own(fqn),
            None => Cow::Borrowed(fqn),
        }
    }

    /// The paths that `path`, written in `file`, may be, the likeliest first.
    pub(super) fn written<'p>(&self, file: &str, path: &'p str) -> Cow<'p, str> {
        match self.files.get(file) {
            Some(names) => Cow::Owned(names.written(path)),
            None => renamed(path, None),
        }
    }

    /// What each of `files` says for others.
    pub(crate) fn told_by(&self, files: &[RustFile]) -> Vec<RustFileFacts> {
        let told_by = |RustFile { path, facts }: &RustFile| {
            let names = path.as_ref().and_then(|path| self.files.get(path));
            let told =
                |facts: &[String], in_each: fn(&Names, &str) -> Vec<String>| -> Vec<String> {
                    let facts = facts.iter().flat_map(|fact| match names {
                        Some(names) => in_each(names, fact),
                        None => vec![renamed(fact, None).into_owned()],
                    });
                    facts.collect()
                };
            RustFileFacts {
                reexports: told(&facts.reexports, Names::reexported),
                ffi_names: told(&facts.ffi_names, Names::exported),
                trait_methods: told(&facts.trait_methods, Names::trait_method),
                ..RustFileFacts::default()
            }
        };
        files.iter().map(told_by).collect()
    }

    /// `<trait> for <type>`, one of the implementations of `file`, in each of
    /// its crates.
    pub(crate) fn implemented_in(&self, file: &str, implementation: &str) -> Vec<String> {
        match self.files.get(file) {
            Some(names) => names.implemented(implementation),
            None => vec![renamed(implementation, None).into_owned()],
        }
    }

    /// See [`Targets::reexports`].
    pub(crate) fn reexports(&self) -> &[String] {
        &self.reexports
    }

    /// Whether code of `file` may be compiled with what is declared as `fqn`:
    /// nothing uses what a binary declares but that binary.
    pub(super) fn sees(&self, file: &str, fqn: &str) -> bool {
        let declaring = binaries_of(crate_of(fqn));
        let is_seen = |names: &Names| {
            let mut seen = names.seen.iter().flat_map(|name| binaries_of(name));
            package_of(fqn) == names.package && seen.any(|binary| declaring.contains(binary))
        };
        let included = self.included.get(file).into_iter().flatten();
        declaring.is_empty()
            || self.files.get(file).is_some_and(is_seen)
            || included.into_iter().any(|module| {
                let rest = fqn.strip_prefix(module.as_str());
                rest.is_some_and(|rest| rest.is_empty() || rest.starts_with("::"))
            })
    }

    /// Whether only binaries have `file`.
    pub(crate) fn is_of_binaries(&self, file: &str) -> bool {
        let names = self.files.get(file);
        names.is_some_and(|names| names.seen.iter().all(|name| is_of_binary(name)))
    }

    /// Whether no crate has both the files `a` and `b` of a package.
    pub(crate) fn are_apart(&self, a: &str, b: &str) -> bool {
        match (self.files.get(a), self.files.get(b)) {
            (Some(a), Some(b)) => !a.seen.iter().any(|name| b.seen.contains(name)),
            _ => self.is_of_binaries(a) || self.is_of_binaries(b),
        }
    }

    /// Whether every FQN is what the files write.
    pub(super) fn is_empty(&self) -> bool {
        self.files.is_empty()
    }
}

/// How the code of `file` names what is in the `crates` of its package `name`,
/// by their roots, `leading` being those that lead to it.
fn names_of(
    file: &str,
    name: &str,
    crates: &BTreeMap<&str, String>,
    leading: Option<&BTreeSet<&str>>,
) -> Names {
    let mut seen: Vec<String> = match leading {
        Some(leading) => leading.iter().map(|root| crates[root].clone()).collect(),
        // Of the library, or of a binary whose directory it is in.
        None => {
            let may_have = |root: &str| {
                let directory = root.rsplit_once('/').map_or("", |(around, _)| around);
                is_below(directory, file)
            };
            let around = crates.iter().filter(|(root, _)| may_have(root));
            let around = around.map(|(_, name)| name.clone());
            std::iter::once(name.to_string()).chain(around).collect()
        }
    };
    // The library first.
    seen.sort_by_key(|seen| seen.as_str() != name);
    seen.dedup();
    let own = match seen.as_slice() {
        [first, _, ..] if first != name => {
            let binaries = seen
                .iter()
                .map(|seen| &seen[name.len() + BINARY.len_utf8()..]);
            let binaries: Vec<&str> = binaries.collect();
            let own = format!("{name}{BINARY}{}", binaries.join(&AND.to_string()));
            seen.insert(0, own.clone());
            own
        }
        _ => seen[0].clone(),
    };
    Names {
        package: name.to_string(),
        own,
        seen,
    }
}

/// The binaries of the crate `name`, none for a library.
fn binaries_of(name: &str) -> BTreeSet<&str> {
    let binaries = name.split_once(BINARY).map(|(_, binaries)| binaries);
    binaries.into_iter().flat_map(|b| b.split(AND)).collect()
}

/// The name of the package that the crate of `path` is of, which is that of
/// its library.
pub(crate) fn package_of(path: &str) -> &str {
    let name = crate_of(path);
    name.split_once(BINARY).map_or(name, |(package, _)| package)
}

/// The path that two crates of a package may both have, without the name of
/// either.
pub(super) fn within_package(path: &str) -> (&str, &str) {
    (package_of(path), &path[crate_of(path).len()..])
}

/// Whether the crate of `path` is a binary's.
pub(super) fn is_of_binary(path: &str) -> bool {
    crate_of(path).contains(BINARY)
}

/// `text`, a path or a fact holding some, those of the crate `from` being of
/// `to` instead: a path starting with `::` is of the crate it names, whatever
/// the file it is written in is of ([`crate::pipeline::parser::languages::rust`]).
fn renamed<'t>(text: &'t str, names: Option<(&str, &str)>) -> Cow<'t, str> {
    let is_end = [OR, '=', ' '];
    let is_marked = text.split(is_end).any(|path| path.starts_with("::"));
    if !is_marked && names.is_none_or(|(from, to)| from == to) {
        return Cow::Borrowed(text);
    }
    let paths = text.split_inclusive(is_end).map(|path| {
        if let Some(path) = path.strip_prefix("::") {
            return Cow::Borrowed(path);
        }
        let of_crate = names.and_then(|(from, to)| Some((path.strip_prefix(from)?, to)));
        match of_crate {
            Some((rest, to)) if rest.is_empty() || rest.starts_with([':', OR, '=', ' ']) => {
                Cow::Owned(format!("{to}{rest}"))
            }
            _ => Cow::Borrowed(path),
        }
    });
    Cow::Owned(paths.collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What the files of `written` tell: `<path>: <target>, <target>`.
    fn told(written: &[&str]) -> Vec<(String, Vec<String>)> {
        let files = written.iter().filter_map(|file| file.split_once(": "));
        files
            .map(|(path, targets)| {
                let targets = targets.split(", ").map(str::to_string).collect();
                (path.to_string(), targets)
            })
            .collect()
    }

    fn compiled(files: &[(String, Vec<String>)]) -> CompiledFiles<'_> {
        let files = files.iter().map(|(path, targets)| {
            let included = &[][..];
            (path.as_str(), CompiledFile { targets, included })
        });
        files.collect()
    }

    const FILES: &[&str] = &[
        "src/bin/a.rs: bin qa::bin::a, mod src/bin/common",
        "src/bin/b.rs: bin qa::bin::b, mod src/bin/common",
        "src/bin/common/mod.rs: in qa::bin::common, mod src/bin/common/deep",
        "src/bin/common/deep.rs: in qa::bin::common::deep",
        "src/lib.rs: lib qa, mod src/store, mod src/util",
        "src/main.rs: bin qa, mod src/cli, mod src/util, mod src/missing",
        "src/cli.rs: in qa::cli",
        "src/orphan.rs: in qa::orphan",
        "src/store.rs: in qa::store",
        "src/util.rs: in qa::util",
        "tests/it.rs: in __fixture::tests::it",
        // A package with one binary.
        "tool/src/main.rs: bin tool, mod tool/src/args",
        "tool/src/args.rs: in tool::args",
    ];

    /// Each binary has a name of its own, and what it shares with the library
    /// that of the library.
    #[test]
    fn what_a_file_declares_is_named_by_its_crates() {
        let files = told(FILES);
        let targets = Targets::of(&compiled(&files));
        for (file, fqn, own, written) in [
            ("src/lib.rs", "qa::X", "qa::X", "qa::X"),
            ("src/store.rs", "qa::store::X", "qa::store::X", "qa::X"),
            ("src/main.rs", "qa::X", "qa#3::X", "qa#3::X|qa::X"),
            ("src/cli.rs", "qa::cli::X", "qa#3::cli::X", "qa#3::X|qa::X"),
            ("src/util.rs", "qa::util::X", "qa::util::X", "qa::X|qa#3::X"),
            (
                "src/orphan.rs",
                "qa::orphan::X",
                "qa::orphan::X",
                "qa::X|qa#3::X",
            ),
            (
                "src/bin/a.rs",
                "qa::bin::a::X",
                "qa#0::bin::a::X",
                "qa#0::X|qa::X",
            ),
            (
                "src/bin/common/deep.rs",
                "qa::bin::common::deep::X",
                "qa#0+1::bin::common::deep::X",
                "qa#0+1::X|qa#0::X|qa#1::X|qa::X",
            ),
            (
                "tests/it.rs",
                "__fixture::tests::it::X",
                "__fixture::tests::it::X",
                "qa::X",
            ),
            (
                "tool/src/args.rs",
                "tool::args::X",
                "tool::args::X",
                "qa::X",
            ),
        ] {
            assert_eq!(targets.fqn(file, fqn), own, "{file}");
            assert_eq!(targets.written(file, "qa::X"), written, "{file}");
            // By the name of the library, whatever the file is of.
            assert_eq!(
                targets.written(file, "::qa::X|serde::X"),
                "qa::X|serde::X",
                "{file}"
            );
        }
        for shared in [
            "qa#3::util=qa::util",
            "qa#1::bin::common::deep=qa#0+1::bin::common::deep",
        ] {
            assert!(
                targets.reexports().contains(&shared.to_string()),
                "{shared}"
            );
        }
    }

    #[test]
    fn a_binary_is_seen_from_its_files_alone() {
        let files = told(FILES);
        let targets = Targets::of(&compiled(&files));
        for (file, fqn, is_seen) in [
            ("src/store.rs", "qa::util::X", true),
            ("src/store.rs", "qa#3::X", false),
            ("tests/it.rs", "qa#3::X", false),
            ("src/cli.rs", "qa::store::X", true),
            ("src/cli.rs", "qa#3::X", true),
            ("src/cli.rs", "qa#0::bin::a::X", false),
            ("src/util.rs", "qa#3::X", true),
            ("src/orphan.rs", "qa#3::X", true),
            ("src/bin/b.rs", "qa#0+1::bin::common::X", true),
            ("src/bin/b.rs", "qa#0::bin::a::X", false),
        ] {
            assert_eq!(targets.sees(file, fqn), is_seen, "{fqn} from {file}");
        }
        for (a, b, are_apart) in [
            ("src/lib.rs", "src/main.rs", true),
            ("src/cli.rs", "src/store.rs", true),
            ("src/cli.rs", "src/main.rs", false),
            ("src/util.rs", "src/main.rs", false),
            ("src/util.rs", "src/lib.rs", false),
            ("src/lib.rs", "src/store.rs", false),
            ("src/bin/a.rs", "src/bin/b.rs", true),
            ("src/bin/a.rs", "src/bin/common/mod.rs", false),
        ] {
            assert_eq!(targets.are_apart(a, b), are_apart, "{a} {b}");
            assert_eq!(targets.are_apart(b, a), are_apart, "{b} {a}");
        }
    }

    /// The files whose edges depend on the binaries: not those of the library
    /// alone, nor of a package with a single crate.
    #[test]
    fn the_roots_of_files_are_those_leading_to_them() {
        let files = told(FILES);
        let found = roots_of_files(&compiled(&files));
        let found: Vec<String> = found
            .iter()
            .map(|(file, roots)| {
                let roots: Vec<&str> = roots.iter().map(String::as_str).collect();
                format!("{file}: {}", roots.join(" "))
            })
            .collect();
        assert_eq!(
            found,
            [
                "src/bin/a.rs: src/bin/a.rs",
                "src/bin/b.rs: src/bin/b.rs",
                "src/bin/common/deep.rs: src/bin/a.rs src/bin/b.rs",
                "src/bin/common/mod.rs: src/bin/a.rs src/bin/b.rs",
                "src/cli.rs: src/main.rs",
                "src/main.rs: src/main.rs",
                "src/orphan.rs: ",
                "src/util.rs: src/lib.rs src/main.rs",
            ]
        );
        // One that an earlier version indexed may be a root.
        let mut files = files;
        files.push(("src/old.rs".to_string(), Vec::new()));
        assert!(roots_of_files(&compiled(&files)).is_empty());
        assert!(Targets::of(&compiled(&files)).is_empty());
    }
}
