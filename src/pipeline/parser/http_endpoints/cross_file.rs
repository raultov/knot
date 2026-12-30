//! Route constants declared in another file (`@Path(Paths.ITEMS)` with
//! `Paths` elsewhere in the repository, a Java `import static` or a Kotlin
//! top-level `const val`), resolved after every file of the batch is parsed,
//! for the endpoints served and the calls of HTTP clients alike (issue #190).
//!
//! The owner type is found through the endpoint file's imports and package
//! ([`ImportScope`]), or for a bare Java name through its static imports
//! (issue #80), then in the file declaring it ([`RepoFiles`]), whatever its
//! directory (issue #90). Each module of the repository may declare a type of
//! that name: the file taken is that of the endpoint's own, else the nearest
//! one (issue #287). A type nested in another is in the file of that one
//! (issue #284). A bare name is first looked for in the types of other files
//! that the one of the endpoint inherits from (issue #283), and one that
//! starts with a type last, since these may have it (`Items.ALL`). A Kotlin
//! top-level constant is looked up in its package in the same way (issue
//! #79). Java names it after the class its file is compiled to, which no file
//! declares (`RoutesKt.ITEMS`, issue #274). Constants of that file are read
//! from its source; a constant that still cannot be resolved keeps its
//! `<expression>` placeholder. Only the files of the batch and those file
//! discovery returns are ever read (issues #85, #86).
//!
//! The constant found may be built from those of a third file, or be one its
//! type inherits from there. Their names are looked for in the same way from
//! where they are written ([`Place`]): through the imports and the package of
//! the file declaring the constant, not those of the endpoint (issue #286).
//!
//! Every file looked at is reported as a dependency of the endpoint's file, so
//! that a change to one of them re-parses the endpoint's file on the next
//! incremental run (issue #74). So is what is not in the directory of its
//! package, a type or a Kotlin constant, as `jvm-package:<package>#<name>`: a
//! file may declare it later there (issue #81) or in another directory
//! (issue #105), even when one farther away has it.

use std::cmp::Reverse;
use std::collections::{BTreeSet, HashMap};
use std::path::Path;
use std::rc::Rc;
use std::sync::Arc;

use super::annotation::JvmLanguage;
use super::clients::{names_foreign_constants, with_foreign_constants};
use super::constants::{
    FileConstants, MAX_VALUE_BYTES, extract_string_constants, file_class, member_of, split_package,
};
use super::repo_files::RepoFiles;
use super::value::{Piece, joined, properties_as_unknown, substitute_placeholders, written};
use super::{normalize_path, rename_endpoint};
use crate::models::{EntityKind, ImportScope, ParsedEntity};
use crate::pipeline::files::read_source;
use crate::pipeline::parser::languages::kotlin;
use crate::pipeline::state::{FileDependencies, PACKAGE_DEPENDENCY};

/// Constants of the files read so far, by repo-relative path (`None`:
/// missing or unreadable).
type ConstantsCache = HashMap<String, Option<Rc<FileConstants>>>;

/// The value of a constant found in a file, with the names of those found
/// nowhere it is built from: `Library.BASE` and `/items`. `None` when it is
/// built from what is no constant: no other one of that name stands for it.
type Found = Option<Vec<Piece>>;

/// How many constants, each built from the next one, and types, each
/// inheriting from the next one, are followed from file to file: a quarter of
/// what the stack of a thread holds in a debug build.
const MAX_DEPTH: usize = 100;

/// Replace the constants declared in other files of the repository rooted at
/// `repo_root` that endpoints and client calls name, and return the files
/// each of their files looked them up in. A client call left without a
/// literal path segment is removed.
pub(crate) fn resolve_cross_file_constants(
    entities: &mut Vec<ParsedEntity>,
    repo_root: &Path,
) -> FileDependencies {
    let files = RepoFiles::new(repo_root, entities);
    let mut lookup = OwnerLookup {
        files: &files,
        cache: ConstantsCache::new(),
        answers: HashMap::new(),
        place: Place::default(),
        depth: 0,
        consulted: BTreeSet::new(),
    };
    let mut dependencies = FileDependencies::new();
    entities.retain_mut(|entity| {
        let is_endpoint = entity.kind == EntityKind::HttpEndpoint && entity.name.contains('<');
        if !is_endpoint && !names_foreign_constants(entity) {
            return true;
        }
        lookup.place = Place::of(entity);
        let resolved = if is_endpoint {
            Some(resolved_endpoint(entity, |expr| lookup.constant(expr)))
        } else {
            with_foreign_constants(entity, &mut |expr| lookup.constant(expr))
        };
        let consulted = std::mem::take(&mut lookup.consulted);
        if !consulted.is_empty() {
            dependencies
                .entry(entity.file_path.clone())
                .or_default()
                .extend(consulted);
        }
        match resolved {
            Some(resolved) => {
                *entity = resolved;
                true
            }
            None => false,
        }
    });
    dependencies
}

/// `endpoint` with the placeholders of its path that `constant` resolves
/// replaced.
fn resolved_endpoint(
    endpoint: &ParsedEntity,
    mut constant: impl FnMut(&str) -> Option<Vec<Piece>>,
) -> ParsedEntity {
    let Some((verb, path)) = endpoint.name.split_once(' ') else {
        return endpoint.clone();
    };
    let constant = |expr: &str| Some(properties_as_unknown(&written(&constant(expr)?)));
    let resolved = normalize_path(&substitute_placeholders(path, constant));
    if resolved == path {
        return endpoint.clone();
    }
    rename_endpoint(endpoint, &format!("{verb} {resolved}"))
}

/// Where a name is written, which tells what it stands for.
#[derive(Default)]
struct Place {
    /// The repo-relative path of its file.
    file: String,
    language: JvmLanguage,
    imports: Option<Arc<ImportScope>>,
    /// The FQN of what holds it: a type, or a member of one.
    within: String,
}

impl Place {
    /// Where `entity`, an endpoint or a client call, names constants.
    fn of(entity: &ParsedEntity) -> Self {
        let owner = entity.enclosing_class_fqn.as_ref();
        Self {
            file: entity.file_path.clone(),
            language: JvmLanguage::of(&entity.language),
            imports: entity.import_scope.clone(),
            within: owner.unwrap_or(&entity.fqn).clone(),
        }
    }

    /// The type `within` of `file`, whose constants are `constants`.
    fn in_type(within: &str, file: &str, constants: &FileConstants) -> Self {
        let language = if file.ends_with(".kt") {
            "kotlin"
        } else {
            "java"
        };
        Self {
            file: file.to_string(),
            language: JvmLanguage::of(language),
            imports: Some(Arc::clone(&constants.imports)),
            within: within.to_string(),
        }
    }
}

/// A constant that a name may stand for.
struct Candidate {
    /// Its FQN: `com.x.Api.Items.ALL`.
    fqn: String,
    /// The FQNs of what a file having it declares: one of the types it is in, or
    /// itself for a Kotlin one outside any type.
    declared: Vec<String>,
}

impl Candidate {
    /// The constant `name` of the type `owner`.
    fn member(owner: &str, name: &str) -> Self {
        Self {
            fqn: member_of(owner, name),
            declared: with_types_around(owner).map(str::to_string).collect(),
        }
    }

    /// The constant `name` of the type `owner` where Java names it: that type
    /// may be the class a Kotlin file is compiled to, whose constants are
    /// declared outside any type ([`file_class`], issue #274).
    fn java_member(owner: &str, name: &str) -> Self {
        let mut candidate = Self::member(owner, name);
        if candidate.declared.len() == 1 {
            let package = split_package(owner).0;
            candidate.declared.push(member_of(package, name));
        }
        candidate
    }

    /// The constant `name` that a Kotlin file of `package` declares outside any
    /// type.
    fn top_level(package: &str, name: &str) -> Self {
        let fqn = member_of(package, name);
        Self {
            declared: vec![fqn.clone()],
            fqn,
        }
    }
}

/// What a file tells of a [`Candidate`].
enum Told {
    /// It declares neither the constant nor a type around it.
    Nothing,
    /// It declares a type around it, without the one it would be in.
    NoType,
    /// It declares the constant or the type it is in, which may not have it.
    Constant(Option<Found>),
}

/// What a name stands for in a place, `None` when no constant has it, and the
/// files looked at to tell.
#[derive(Default)]
struct Answer {
    found: Option<Found>,
    consulted: BTreeSet<String>,
}

/// Where the constants named by endpoints, by client calls and by the
/// constants of other files can be found.
struct OwnerLookup<'a> {
    files: &'a RepoFiles<'a>,
    cache: ConstantsCache,
    /// By file, what holds the name in it, and the name.
    answers: HashMap<(String, String, String), Answer>,
    /// Where the names looked for are written.
    place: Place,
    /// How many names led to the one looked for.
    depth: usize,
    /// What was looked at: repo-relative paths, and names as
    /// [`PACKAGE_DEPENDENCY`]s.
    consulted: BTreeSet<String>,
}

impl OwnerLookup<'_> {
    /// The value of the constant `expr` names.
    fn constant(&mut self, expr: &str) -> Option<Vec<Piece>> {
        self.named(expr).flatten()
    }

    /// `value` with that of each constant it names. `None` when it is too
    /// long, which is told before it is whole.
    fn completed(&mut self, value: &[Piece]) -> Option<Vec<Piece>> {
        let mut pieces = Vec::new();
        let mut length = 0;
        for piece in value {
            let found = match piece {
                Piece::Constant(name) => self.constant(name),
                Piece::Text(_) | Piece::Hole(_) => None,
            };
            let found = found.unwrap_or_else(|| vec![piece.clone()]);
            length += found.iter().map(Piece::length).sum::<usize>();
            if length > MAX_VALUE_BYTES {
                return None;
            }
            pieces.extend(found);
        }
        Some(joined(pieces))
    }

    /// The constant `expr` names, looked for once in each place. It is none
    /// while it is looked for: a constant built from itself has no value, and a
    /// type has nothing from itself.
    fn named(&mut self, expr: &str) -> Option<Found> {
        let key = (
            self.place.file.clone(),
            self.place.within.clone(),
            expr.to_string(),
        );
        if let Some(answer) = self.answers.get(&key) {
            self.consulted.extend(answer.consulted.iter().cloned());
            return answer.found.clone();
        }
        if self.depth == MAX_DEPTH {
            return None;
        }
        self.answers.insert(key.clone(), Answer::default());
        let consulted_before = std::mem::take(&mut self.consulted);
        self.depth += 1;
        let found = match expr.rsplit_once('.') {
            Some((owner, name)) => self
                .member_constant(owner, name)
                .or_else(|| self.inherited(expr)),
            None => self.inherited(expr).or_else(|| match self.place.language {
                JvmLanguage::Kotlin => self.top_level_constant(expr),
                JvmLanguage::Java => self.statically_imported_constant(expr),
            }),
        };
        self.depth -= 1;
        let consulted = std::mem::replace(&mut self.consulted, consulted_before);
        self.consulted.extend(consulted.iter().cloned());
        let answer = Answer {
            found: found.clone(),
            consulted,
        };
        self.answers.insert(key, answer);
        found
    }

    /// What `look` finds for the names written in `place`.
    fn written_in<T>(&mut self, place: Place, look: impl FnOnce(&mut Self) -> T) -> T {
        let back = std::mem::replace(&mut self.place, place);
        let found = look(self);
        self.place = back;
        found
    }

    /// The constant that `path` names in what the type of the place, or one
    /// around it, has from a type of another file, unless the file imports its
    /// first name (issue #283).
    fn inherited(&mut self, path: &str) -> Option<Found> {
        let first = path.split('.').next().unwrap_or(path);
        if self.scope()?.imported_member(first).is_some() {
            return None;
        }
        let file = self.place.file.clone();
        let constants = self.constants_of(&file)?;
        let names = constants.inherited_names(&self.place.within, path);
        self.outside_types(&file, &constants, &names)
    }

    /// The first constant that one of `names` leads to, written in `file` as
    /// the supertypes of a type are.
    fn outside_types(
        &mut self,
        file: &str,
        constants: &FileConstants,
        names: &[String],
    ) -> Option<Found> {
        self.written_in(Place::in_type("", file, constants), |lookup| {
            names.iter().find_map(|name| lookup.named(name))
        })
    }

    /// The value of the Java constant the bare `name` denotes through a
    /// static import: its single static import, else each type imported on
    /// demand (issue #80).
    fn statically_imported_constant(&mut self, name: &str) -> Option<Found> {
        let scope = self.place.imports.clone()?;
        let owners = scope.static_owners(name).into_iter();
        let mut candidates = owners.map(|owner| Candidate::java_member(owner, name));
        candidates.find_map(|candidate| self.first_declared(&[candidate]))
    }

    fn scope(&self) -> Option<&ImportScope> {
        self.place.imports.as_deref()
    }

    /// The value of the constant `name` of the type `owner`.
    fn member_constant(&mut self, owner: &str, name: &str) -> Option<Found> {
        let candidate = match self.place.language {
            JvmLanguage::Java => Candidate::java_member,
            JvmLanguage::Kotlin => Candidate::member,
        };
        let owners = self.owner_fqns(owner).into_iter();
        let candidates: Vec<Candidate> = owners.map(|owner| candidate(&owner, name)).collect();
        self.first_declared(&candidates)
    }

    /// The value of the first of `candidates` that a file declares, `None` when
    /// the type it is in does not have it.
    ///
    /// Each module of a repository may declare a type of the same FQN: the one
    /// meant is in the file nearest to the place. What the module of the place
    /// declares comes before what only others do, whatever the order of the
    /// candidates.
    fn first_declared(&mut self, candidates: &[Candidate]) -> Option<Found> {
        // No file is nearer for the first one than those in the directory of
        // its package under the same source root: the others are not read.
        let first = candidates.first()?;
        for declared in &first.declared {
            if let Some(dir) = self.package_dir(split_package(declared).0) {
                for file in self.files.declaring_in(&dir, declared) {
                    if let Told::Constant(found) = self.told_by(&file, &first.fqn) {
                        return found;
                    }
                }
            }
        }
        let module = module_depth(&self.place.file);
        let mut files = BTreeSet::new();
        for (order, candidate) in candidates.iter().enumerate() {
            for declared in &candidate.declared {
                for file in self.declaring(declared) {
                    let shared = shared_directories(&file, &self.place.file);
                    files.insert((Reverse(shared.min(module)), order, Reverse(shared), file));
                }
            }
        }
        let mut told = BTreeSet::new();
        let mut type_at = None;
        for (nearness, order, _, file) in files {
            // Once a type is found, those farther away are not the one meant.
            if type_at.is_some_and(|nearer| nearer != nearness) {
                break;
            }
            if told.contains(&order) {
                continue;
            }
            match self.told_by(&file, &candidates[order].fqn) {
                Told::Nothing => continue,
                Told::NoType => {}
                Told::Constant(None) => type_at = Some(nearness),
                Told::Constant(found) => return found,
            }
            told.insert(order);
        }
        None
    }

    /// All the files declaring `fqn`, a type or a Kotlin constant outside any,
    /// which is recorded as consulted: another one may declare it later.
    fn declaring(&mut self, fqn: &str) -> BTreeSet<String> {
        let (package, name) = split_package(fqn);
        self.consulted
            .insert(format!("{PACKAGE_DEPENDENCY}{package}#{name}"));
        self.files.declaring(fqn)
    }

    /// What the repo-relative `file`, which is recorded as consulted, tells of
    /// the constant `fqn`. A type may have it, or the type it is in, from one of
    /// another file: `Paths.API` with `class Paths extends Base`.
    fn told_by(&mut self, file: &str, fqn: &str) -> Told {
        self.consulted.insert(file.to_string());
        let is_own = file == self.place.file;
        let Some(constants) = self.constants_of(file) else {
            return Told::Nothing;
        };
        let Some(constant) = constants.member(fqn, is_own) else {
            let Some((is_in_type, names)) = constants.inherited_members(fqn) else {
                return Told::Nothing;
            };
            return match self.outside_types(file, &constants, &names) {
                None if !is_in_type => Told::NoType,
                found => Told::Constant(found),
            };
        };
        let place = Place::in_type(constants.type_of(constant), file, &constants);
        let value = constant.value.as_deref();
        let found = value.and_then(|v| self.written_in(place, |lookup| lookup.completed(v)));
        Told::Constant(Some(found))
    }

    /// Candidate FQNs of `owner` in Java/Kotlin precedence order: `Api` and
    /// `Api.Items` start with a type to look for, `com.x.Api` with a package.
    fn owner_fqns(&self, owner: &str) -> Vec<String> {
        let (first, nested) = owner.split_at(owner.find('.').unwrap_or(owner.len()));
        let Some(scope) = self.scope() else {
            return Vec::new();
        };
        let candidates = match scope.imported_member(first) {
            Some(fqn) => vec![fqn.to_string()],
            None if !nested.is_empty() && !is_type_name(first) => vec![first.to_string()],
            None => {
                let members = scope.static_wildcards.iter();
                let members = members.map(|owner| member_of(owner, first));
                scope.implicit_candidates(first).chain(members).collect()
            }
        };
        candidates.into_iter().map(|fqn| fqn + nested).collect()
    }

    /// The value of the Kotlin top-level constant the bare `name` denotes:
    /// the one imported under that name, else the one of the file's package,
    /// else one of a package imported on demand.
    fn top_level_constant(&mut self, name: &str) -> Option<Found> {
        let scope = self.scope()?;
        let candidates = match scope.imported(name) {
            // `import com.x.NAME` (top level) or `import com.x.Routes.NAME`
            // (an object's constant); an alias renames the last segment.
            Some(fqn) => {
                let (container, name) = split_package(fqn);
                let mut candidate = Candidate::member(container, name);
                candidate.declared.push(fqn.to_string());
                vec![candidate]
            }
            None => std::iter::once(scope.package.as_deref().unwrap_or_default())
                .chain(scope.wildcards.iter().map(String::as_str))
                .map(|package| Candidate::top_level(package, name))
                .collect(),
        };
        self.first_declared(&candidates)
    }

    /// The repo-relative directory of `package`: that of the place's file for
    /// its package, else the package path under its source root.
    fn package_dir(&self, package: &str) -> Option<String> {
        let scope = self.scope();
        if scope.and_then(|s| s.package.as_deref()).unwrap_or("") == package {
            Path::new(&self.place.file)
                .parent()
                .and_then(Path::to_str)
                .map(str::to_string)
        } else {
            source_root(&self.place.file, scope)
                .map(|root| join_relative(&root, &package.replace('.', "/")))
        }
    }

    /// The constants of the repo-relative `file`. One [`RepoFiles`] does not
    /// list is never read (issues #85, #86).
    fn constants_of(&mut self, file: &str) -> Option<Rc<FileConstants>> {
        let files = self.files;
        let constants = self.cache.entry(file.to_string()).or_insert_with(|| {
            files
                .readable(file)
                .then(|| read_constants(&files.path(file)).map(Rc::new))
                .flatten()
        });
        constants.clone()
    }
}

/// How many directories hold the sources of the module that the repo-relative
/// `file` is in: 2 for `orders/src`, 0 when none is a `src`.
fn module_depth(file: &str) -> usize {
    let directories: Vec<&str> = file.split('/').collect();
    let sources = directories.iter().rposition(|name| *name == "src");
    sources.map_or(0, |at| at + 1)
}

/// How many directories the repo-relative `a` and `b` are both in.
fn shared_directories(a: &str, b: &str) -> usize {
    let both = a.split('/').zip(b.split('/'));
    both.take_while(|(a, b)| a == b).count()
}

/// The FQN `fqn` of a type, then those of the types it is nested in, the
/// innermost first: `com.x.Api.Items`, `com.x.Api`.
fn with_types_around(fqn: &str) -> impl Iterator<Item = &str> {
    std::iter::successors(Some(fqn), |fqn| {
        let around = split_package(fqn).0;
        is_type_name(split_package(around).1).then_some(around)
    })
}

/// Whether `name` is written as those of types are, not as those of packages.
fn is_type_name(name: &str) -> bool {
    name.starts_with(char::is_uppercase)
}

/// `src/main/java` for `src/main/java/com/x/Api.java` in package `com.x`.
fn source_root(file_path: &str, scope: Option<&ImportScope>) -> Option<String> {
    let package_dir = scope?.package.as_deref()?.replace('.', "/");
    let dir = Path::new(file_path).parent()?;
    let dir = dir.to_str()?.replace('\\', "/");
    let root = dir.strip_suffix(&package_dir)?.trim_end_matches('/');
    Some(root.to_string())
}

/// `dir/name` with POSIX separators, `name` alone when `dir` is the
/// repository root.
fn join_relative(dir: &str, name: &str) -> String {
    if dir.is_empty() {
        name.to_string()
    } else {
        format!("{dir}/{name}")
    }
}

/// String constants of a Java/Kotlin source file, those of Kotlin outside any
/// type also as members of the class of the file.
fn read_constants(path: &Path) -> Option<FileConstants> {
    let mut source = read_source(path).ok()?;
    let (language, lang_name): (tree_sitter::Language, &str) =
        match path.extension().and_then(|e| e.to_str()) {
            Some("java") => (tree_sitter_java::LANGUAGE.into(), "java"),
            Some("kt") => {
                source = kotlin::file_text(source);
                (tree_sitter_kotlin_ng::LANGUAGE.into(), "kotlin")
            }
            _ => return None,
        };
    let mut parser = tree_sitter::Parser::new();
    parser.set_language(&language).ok()?;
    let tree = match lang_name {
        "kotlin" => kotlin::parse(&mut parser, &source).ok()?.tree,
        _ => crate::pipeline::parser::utils::parse_source(&mut parser, &source).ok()?,
    };
    // This runs on the caller's thread, not on a parse thread (issue #109).
    if crate::pipeline::parser::utils::exceeds_depth(
        tree.root_node(),
        crate::pipeline::parser::utils::MAX_AST_DEPTH_SMALL_STACK,
    ) {
        return None;
    }
    let mut constants = extract_string_constants(tree.root_node(), source.as_bytes(), lang_name);
    if lang_name == "kotlin" {
        constants.name_file(file_class(tree.root_node(), source.as_bytes(), path));
    }
    Some(constants)
}
