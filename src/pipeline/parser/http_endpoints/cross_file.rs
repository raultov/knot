//! Route constants declared in another file (`@Path(Paths.ITEMS)` with
//! `Paths` elsewhere in the repository, a Java `import static` or a Kotlin
//! top-level `const val`), resolved after every file of the batch is parsed,
//! for the endpoints served and the calls of HTTP clients alike (issue #190).
//!
//! The owner type is found through the endpoint file's imports and package
//! ([`ImportScope`]), or for a bare Java name through its static imports
//! (issue #80), then its file among the parsed entities or, when it was not
//! re-parsed (incremental runs), by the JVM layout convention
//! `<source root>/<package path>/<Type>.java|.kt`, else among the files
//! declaring its package wherever they are (issue #90). A type nested in
//! another is in the file of that one (issue #284). A bare name is first
//! looked for in the types of other files that the one of the endpoint
//! inherits from (issue #283), and one that starts with a type last, since
//! these may have it (`Items.ALL`). A Kotlin top-level
//! constant is looked up in its package: the parsed file declaring it, else
//! the `.kt` files of the package directory (issue #79), else the other
//! files declaring the package. Java names it after the class its file is
//! compiled to, which no file declares (`RoutesKt.ITEMS`, issue #274).
//! Constants of that file are read from its
//! source; a constant that still cannot be resolved keeps its
//! `<expression>` placeholder. Only the files of the batch and those file
//! discovery returns are ever read ([`RepoFiles`], issues #85, #86).
//!
//! The constant found may be built from those of a third file, or be one its
//! type inherits from there. Their names are looked for in the same way from
//! where they are written ([`Place`]): through the imports and the package of
//! the file declaring the constant, not those of the endpoint (issue #286).
//!
//! Every file looked at, found or not, is reported as a dependency of the
//! endpoint's file, so that a change to one of them re-parses the
//! endpoint's file on the next incremental run (issue #74). So is a package
//! directory listed without finding the constant, as `<dir>/*.kt`: a file
//! added to it later may declare it (issue #81). And so is the package of a
//! constant resolved nowhere, as `jvm-package:<package>`: a file declaring
//! that package may bring it later from any directory (issue #105).

use std::collections::{BTreeSet, HashMap};
use std::path::Path;
use std::rc::Rc;
use std::sync::Arc;

use super::annotation::{JvmLanguage, properties_as_unknown};
use super::clients::{names_foreign_constants, with_foreign_constants};
use super::constants::{
    Constant, FileConstants, MAX_VALUE_BYTES, extract_string_constants, file_class, member_of,
};
use super::repo_files::RepoFiles;
use super::{normalize_path, rename_endpoint};
use crate::models::{EntityKind, ImportScope, ParsedEntity};
use crate::pipeline::files::read_source;
use crate::pipeline::parser::languages::kotlin;
use crate::pipeline::state::{FileDependencies, PACKAGE_DEPENDENCY};

/// Constants of the files read so far, by repo-relative path (`None`:
/// missing or unreadable).
type ConstantsCache = HashMap<String, Option<Rc<FileConstants>>>;

/// The value of a constant found in a file, with the names of those found
/// nowhere it is built from: `<Library.BASE>/items`. `None` when it is built
/// from what is no constant: no other one of that name stands for it.
type Found = Option<String>;

/// The dependency pattern naming the `.kt` files of a directory (see
/// [`FileDependencies`]).
const KOTLIN_FILES: &str = "*.kt";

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
    let declared = DeclaringFiles {
        types: declaring_files(entities, |e| is_jvm_type(&e.kind)),
        top_level_constants: declaring_files(entities, is_kotlin_top_level_property),
    };
    let files = RepoFiles::new(
        repo_root,
        entities.iter().map(|e| e.file_path.clone()).collect(),
    );
    let mut lookup = OwnerLookup {
        declared: &declared,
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
    mut constant: impl FnMut(&str) -> Option<String>,
) -> ParsedEntity {
    let Some((verb, path)) = endpoint.name.split_once(' ') else {
        return endpoint.clone();
    };
    let constant = |expr: &str| Some(properties_as_unknown(&constant(expr)?));
    let resolved = normalize_path(&substitute_placeholders(path, constant));
    if resolved == path {
        return endpoint.clone();
    }
    rename_endpoint(endpoint, &format!("{verb} {resolved}"))
}

/// FQN → files of the parsed entities `keep` selects, sorted.
fn declaring_files(
    entities: &[ParsedEntity],
    keep: impl Fn(&ParsedEntity) -> bool,
) -> HashMap<String, BTreeSet<String>> {
    let mut files: HashMap<String, BTreeSet<String>> = HashMap::new();
    for entity in entities.iter().filter(|e| keep(e)) {
        files
            .entry(entity.fqn.clone())
            .or_default()
            .insert(entity.file_path.clone());
    }
    files
}

fn is_jvm_type(kind: &EntityKind) -> bool {
    matches!(
        kind,
        EntityKind::Class
            | EntityKind::Interface
            | EntityKind::Enum
            | EntityKind::KotlinClass
            | EntityKind::KotlinInterface
            | EntityKind::KotlinObject
    )
}

fn is_kotlin_top_level_property(entity: &ParsedEntity) -> bool {
    entity.kind == EntityKind::KotlinProperty && entity.enclosing_class.is_none()
}

/// Rewrite every `<expr>` of `path` with `resolve(expr)` when it succeeds.
pub(super) fn substitute_placeholders(
    path: &str,
    mut resolve: impl FnMut(&str) -> Option<String>,
) -> String {
    let mut out = String::with_capacity(path.len());
    let mut rest = path;
    while let Some(open) = rest.find('<') {
        let Some(close) = rest[open..].find('>').map(|i| open + i) else {
            break;
        };
        out.push_str(&rest[..open]);
        let expr = &rest[open + 1..close];
        match resolve(expr) {
            Some(value) => out.push_str(&value),
            None => out.push_str(&rest[open..=close]),
        }
        rest = &rest[close + 1..];
    }
    out.push_str(rest);
    out
}

/// The files of the batch declaring types and Kotlin top-level properties,
/// by FQN.
struct DeclaringFiles {
    types: HashMap<String, BTreeSet<String>>,
    top_level_constants: HashMap<String, BTreeSet<String>>,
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
    declared: &'a DeclaringFiles,
    files: &'a RepoFiles<'a>,
    cache: ConstantsCache,
    /// By file, what holds the name in it, and the name.
    answers: HashMap<(String, String, String), Answer>,
    /// Where the names looked for are written.
    place: Place,
    /// How many names led to the one looked for.
    depth: usize,
    /// Repo-relative paths of the files looked at, found or not.
    consulted: BTreeSet<String>,
}

impl OwnerLookup<'_> {
    /// The value of the constant `expr` names.
    fn constant(&mut self, expr: &str) -> Option<String> {
        self.named(expr).flatten()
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
        scope
            .static_owners(name)
            .into_iter()
            .find_map(|owner| self.member_constant(owner, name))
    }

    fn scope(&self) -> Option<&ImportScope> {
        self.place.imports.as_deref()
    }

    /// The value of the constant `name` of the type `owner`: in the file
    /// declaring it when it was parsed, else at its layout paths, else in
    /// the other files declaring its package, those of the types around it
    /// included, else in the Kotlin files declaring the constant outside any
    /// type.
    fn member_constant(&mut self, owner: &str, name: &str) -> Option<Found> {
        let owner_fqns = self.owner_fqns(owner);
        let found = owner_fqns.iter().find_map(|fqn| {
            let key = member_of(fqn, name);
            with_types_around(fqn)
                .find_map(|fqn| {
                    let owner_files = self.owner_files(fqn);
                    self.member_in(&owner_files, &key)
                        .or_else(|| self.member_in(&self.package_files(fqn, &owner_files), &key))
                })
                .or_else(|| self.member_in(&self.top_level_files(fqn, name), &key))
        });
        if found.is_none() {
            for fqn in owner_fqns.iter().flat_map(|fqn| with_types_around(fqn)) {
                self.consult_package(split_package(fqn).0);
            }
        }
        found
    }

    /// The value of the constant `key` (`pkg.Owner.NAME`) in the first of
    /// `files` that has it.
    fn member_in(&mut self, files: &[String], key: &str) -> Option<Found> {
        files.iter().find_map(|file| {
            self.found_in(file, |c| c.member(key))
                .or_else(|| self.inherited_in(file, key))
        })
    }

    /// The value of the constant `key` that a type of `file` has from one of
    /// another file: `Paths.API` with `class Paths extends Base`.
    fn inherited_in(&mut self, file: &str, key: &str) -> Option<Found> {
        let constants = self.constants_of(file)?;
        self.outside_types(file, &constants, &constants.inherited_members(key))
    }

    /// Record `package` as consulted: its constant was found nowhere, and a
    /// file declaring the package may bring it later (issue #105).
    fn consult_package(&mut self, package: &str) {
        self.consulted
            .insert(format!("{PACKAGE_DEPENDENCY}{package}"));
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

    /// The file declaring `owner_fqn` when it was parsed, else its paths by
    /// the JVM layout convention relative to the source root of the place's
    /// file.
    fn owner_files(&self, owner_fqn: &str) -> Vec<String> {
        if let Some(files) = self.declared.types.get(owner_fqn) {
            return files.iter().cloned().collect();
        }
        let Some(root) = source_root(&self.place.file, self.scope()) else {
            return Vec::new();
        };
        let relative = owner_fqn.replace('.', "/");
        ["java", "kt"]
            .iter()
            .map(|ext| join_relative(&root, &format!("{relative}.{ext}")))
            .collect()
    }

    /// The files outside the batch declaring the package of `owner_fqn` and
    /// naming its type, wherever they are, `tried` aside: a source tree
    /// whose directories do not follow the packages (issue #90). None when
    /// the batch declares the type.
    fn package_files(&self, owner_fqn: &str, tried: &[String]) -> Vec<String> {
        if self.declared.types.contains_key(owner_fqn) {
            return Vec::new();
        }
        let (package, owner) = split_package(owner_fqn);
        self.files
            .declaring_package(package, &[".java", ".kt"], owner)
            .into_iter()
            .filter(|file| !tried.contains(file))
            .collect()
    }

    /// The Kotlin files of the package of `owner_fqn` that may declare the
    /// constant `name` outside any type. Java names it as a member of the class
    /// its file is compiled to ([`file_class`], issue #274).
    fn top_level_files(&self, owner_fqn: &str, name: &str) -> Vec<String> {
        if self.place.language != JvmLanguage::Java {
            return Vec::new();
        }
        let package = split_package(owner_fqn).0;
        let parsed = self
            .declared
            .top_level_constants
            .get(&member_of(package, name));
        let others = self.files.declaring_package(package, &[".kt"], name);
        parsed
            .into_iter()
            .flatten()
            .cloned()
            .chain(others)
            .collect()
    }

    /// The value of the Kotlin top-level constant the bare `name` denotes:
    /// the one imported under that name, else the one of the file's package,
    /// else one of a package imported on demand.
    fn top_level_constant(&mut self, name: &str) -> Option<Found> {
        let scope = self.place.imports.clone()?;
        if let Some(fqn) = scope.imported(name) {
            // `import com.x.NAME` (top level) or `import com.x.Routes.NAME`
            // (an object's constant); an alias renames the last segment.
            let (container, declared_name) = fqn.rsplit_once('.').unwrap_or(("", fqn));
            return self
                .top_level_in_package(container, declared_name)
                .or_else(|| self.member_constant(container, declared_name));
        }
        let own_package = scope.package.clone().unwrap_or_default();
        std::iter::once(own_package)
            .chain(scope.wildcards.iter().cloned())
            .find_map(|package| self.top_level_in_package(&package, name))
    }

    /// The value of the top-level constant `name` of `package`: in the
    /// parsed file declaring it, else in the `.kt` files of the package
    /// directory, else in the other `.kt` files declaring the package
    /// (issue #90). A directory where no file declares it is recorded as
    /// consulted too, as `<dir>/*.kt` (issue #81), and so is the package
    /// (issue #105).
    fn top_level_in_package(&mut self, package: &str, name: &str) -> Option<Found> {
        let declared = self.declared;
        if let Some(files) = declared.top_level_constants.get(&member_of(package, name)) {
            return files
                .iter()
                .find_map(|file| self.found_in(file, |c| c.top_level(name)));
        }
        let dir = self.package_dir(package);
        let in_dir = dir
            .as_deref()
            .map(|dir| self.kotlin_files_in(dir))
            .unwrap_or_default();
        let found = in_dir
            .iter()
            .find_map(|file| self.found_in(file, |c| c.top_level(name)))
            .or_else(|| {
                let elsewhere: Vec<String> = self
                    .files
                    .declaring_package(package, &[".kt"], name)
                    .into_iter()
                    .filter(|file| !in_dir.contains(file))
                    .collect();
                elsewhere
                    .iter()
                    .find_map(|file| self.found_in(file, |c| c.top_level(name)))
            });
        if found.is_none() {
            if let Some(dir) = dir {
                self.consulted.insert(join_relative(&dir, KOTLIN_FILES));
            }
            self.consult_package(package);
        }
        found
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

    /// The `.kt` files of the repo-relative `dir`, the place's own file aside
    /// (its constants are already applied).
    fn kotlin_files_in(&self, dir: &str) -> Vec<String> {
        self.files
            .files_in(dir, ".kt")
            .into_iter()
            .filter(|file| *file != self.place.file)
            .collect()
    }

    /// The value of the constant `get` finds in the repo-relative `file`,
    /// which is recorded as consulted. No other file sees a private one.
    fn found_in(
        &mut self,
        file: &str,
        get: impl Fn(&FileConstants) -> Option<&Constant>,
    ) -> Option<Found> {
        self.consulted.insert(file.to_string());
        let is_own = file == self.place.file;
        let constants = self.constants_of(file)?;
        let constant = get(&constants).filter(|c| is_own || !c.is_private)?;
        let Some(value) = &constant.value else {
            return Some(None);
        };
        let place = Place::in_type(constants.type_of(constant), file, &constants);
        let value = self.written_in(place, |lookup| {
            substitute_placeholders(value, |expr| lookup.constant(expr))
        });
        Some(Some(value).filter(|value| value.len() <= MAX_VALUE_BYTES))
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

/// The package and the simple name of a type outside any other: (`com.x`,
/// `Api`) for `com.x.Api`.
fn split_package(fqn: &str) -> (&str, &str) {
    fqn.rsplit_once('.').unwrap_or(("", fqn))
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
