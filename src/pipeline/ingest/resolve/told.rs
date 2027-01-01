//! The type of a value read from another, as far as the files declaring them
//! tell: `r.getUsage()` is a `Usage` when the file of the type of `r` says so
//! (issue #235).
//!
//! The parser gives a call what its receiver is read from, by the type of that
//! when the file tells it (`Reply.getUsage()`), and records on each entity the
//! types its file writes ([`crate::models::value_types`]). An expression is
//! followed name by name from there: each is a member of the type of the ones
//! before it, whose own type is named where its file declares it.

use std::cell::Cell;
use std::collections::{HashMap, HashSet};

use uuid::Uuid;

use super::calls::{CallerScope, Language, resolve_single_call_intent};
use super::chains;
use super::context::ResolutionContext;
use super::cpp;
use super::hierarchy::{class_hierarchy, nested_class, own_class, type_hierarchy};
use super::modules::{Denoted, Followed, Module, Used};
use super::named_types::{NamedType, enclosing_types, named_type, named_value, type_of_fqn};
use super::projects::SeenType;
use super::receivers::{INSTANCES, names_type, owner_of, unmarked};
use crate::db::graph::StoredEntity;
use crate::models::value_types::{OF_FILE, is_import, jvm_names_of, scope_of};
use crate::models::{
    BUILTIN_RECEIVER, CallIntent, EntityKind, GLOBAL_RECEIVER, ImportScope, ResolutionEntity,
};
use crate::pipeline::parser::{Gives, ITEMS, POINTS_TO, given_by};

/// How many types are read to find that of one value: a file may tell the type
/// of a value by that of another, which may be told by the first.
const MAX_STEPS: usize = 12;

/// How many expressions are read to find that of one value, whatever the
/// number of ways that lead back to one of them.
const MAX_READS: usize = 200;

/// The types some entity, or some file, tells, by name.
type Types = HashMap<String, String>;

/// Those an entity tells, with where it is.
#[derive(Debug)]
struct OfEntity {
    types: Types,
    name: String,
    line: usize,
}

/// What the files of the repository tell of the types of their values.
#[derive(Debug, Default)]
pub(crate) struct ValueTypes {
    of_entities: HashMap<Uuid, OfEntity>,
    of_files: HashMap<String, Types>,
    /// The types that are no entities, by file.
    unindexed: HashSet<(String, String)>,
    /// C++: the other names of the types, by path, with the file giving each.
    aliases: HashMap<String, (String, String)>,
    /// What the names of the files outside the batch stand for.
    pub(super) scopes: HashMap<String, ImportScope>,
}

impl ValueTypes {
    pub(super) fn of(entities: &[ResolutionEntity], stored: &HashMap<Uuid, StoredEntity>) -> Self {
        let batch: HashSet<Uuid> = entities.iter().map(|e| e.uuid).collect();
        let mut index = Self::default();
        // The first of several files giving an alias is kept.
        let mut outside: Vec<(&Uuid, &StoredEntity)> = stored
            .iter()
            .filter(|(uuid, e)| !e.value_types.is_empty() && !batch.contains(uuid))
            .collect();
        outside.sort_by_key(|(uuid, e)| (&e.file_path, e.start_line, **uuid));
        for (uuid, e) in outside {
            index.add(
                (*uuid, &e.name),
                (&e.file_path, e.start_line),
                &e.value_types,
            );
            if e.value_types.iter().any(|fact| is_import(fact)) {
                let scope = scope_of(&e.value_types);
                index.scopes.insert(e.file_path.clone(), scope);
            }
        }
        for e in entities.iter().filter(|e| !e.value_types.is_empty()) {
            index.add(
                (e.uuid, &e.name),
                (&e.file_path, e.start_line),
                &e.value_types,
            );
        }
        index
    }

    /// The type of the value that the entity `uuid` is, as its file tells it.
    pub(super) fn of_value(&self, uuid: &Uuid) -> Option<&str> {
        let types = &self.of_entities.get(uuid)?.types;
        types.get("").map(String::as_str)
    }

    /// Adds what the entity `uuid`, named `name`, of `file` tells by `facts`.
    fn add(&mut self, (uuid, name): (Uuid, &str), (file, line): (&str, usize), facts: &[String]) {
        let mut types = Types::new();
        for (name, told) in facts.iter().filter_map(|fact| fact.split_once('=')) {
            if is_import(name) {
                continue;
            }
            let Some(of_file) = name.strip_prefix(OF_FILE) else {
                types.insert(name.to_string(), told.to_string());
                continue;
            };
            if Language::of_file(file) == Language::Cpp {
                let alias = (file.to_string(), told.to_string());
                self.aliases.entry(of_file.to_string()).or_insert(alias);
                continue;
            }
            if let Some((name, _)) = of_file.split_once('.') {
                self.unindexed.insert((file.to_string(), name.to_string()));
            }
            let types = self.of_files.entry(file.to_string()).or_default();
            types.insert(of_file.to_string(), told.to_string());
        }
        if !types.is_empty() {
            let name = name.to_string();
            self.of_entities
                .insert(uuid, OfEntity { types, name, line });
        }
    }

    /// The type of C++ another name, the path `alias`, stands for, with the
    /// file saying so.
    pub(super) fn aliased(&self, alias: &str) -> Option<(&str, &str)> {
        let (file, told) = self.aliases.get(alias)?;
        Some((file, told.strip_prefix(POINTS_TO).unwrap_or(told)))
    }
}

/// The type of a value.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum ValueType<'a> {
    /// An indexed type of the languages whose FQNs hold the package or the
    /// namespace.
    Indexed(SeenType<'a>),
    /// A class of JavaScript, TypeScript or Python, or a function creating
    /// objects.
    Class(Uuid),
    /// One no loaded repository declares, by the name a file gives it.
    Library(String),
}

/// What an expression is, as far as it was read.
#[derive(Debug, Clone)]
enum Value<'a> {
    Typed(ValueType<'a>),
    /// A type that is no entity, `Options` in its file.
    Unindexed {
        file: &'a str,
        name: String,
    },
    /// What `types` tell of `name`, written in `scope`.
    Told {
        types: &'a Types,
        name: String,
        scope: CallerScope<'a>,
    },
}

/// The type of `expression`, as the file of `caller` writes it. `None` when
/// nothing tells, and for the name of a type, which is no value.
pub(super) fn type_of_value<'a>(
    expression: &str,
    caller: &CallerScope<'a>,
    ctx: &'a ResolutionContext<'a>,
) -> Option<ValueType<'a>> {
    let reader = Reader::of(ctx);
    let value = reader.value(expression, caller, MAX_STEPS)?;
    let is_name = !expression.contains(['.', ')']);
    if is_name && !matches!(value, Value::Told { .. }) {
        return None;
    }
    match reader.typed(value, MAX_STEPS)? {
        Value::Typed(told) => Some(told),
        Value::Unindexed { .. } | Value::Told { .. } => None,
    }
}

/// The class of JavaScript, TypeScript or Python that `expression` names, or
/// that the value it is is one of.
pub(super) fn class_of<'a>(
    expression: &str,
    caller: &CallerScope<'a>,
    ctx: &'a ResolutionContext<'a>,
) -> Option<Uuid> {
    if caller.is_this(expression) {
        return own_class(caller, ctx);
    }
    let reader = Reader::of(ctx);
    let value = reader.value(expression, caller, MAX_STEPS)?;
    match reader.typed(value, MAX_STEPS)? {
        Value::Typed(ValueType::Class(class)) => Some(class),
        _ => None,
    }
}

struct Reader<'a> {
    ctx: &'a ResolutionContext<'a>,
    /// How many expressions may still be read.
    left: Cell<usize>,
}

impl<'a> Reader<'a> {
    fn of(ctx: &'a ResolutionContext<'a>) -> Self {
        Self {
            ctx,
            left: Cell::new(MAX_READS),
        }
    }

    fn value(&self, expression: &str, scope: &CallerScope<'a>, steps: usize) -> Option<Value<'a>> {
        let steps = steps.checked_sub(1)?;
        self.left.set(self.left.get().checked_sub(1)?);
        let expression = expression.strip_prefix(POINTS_TO).unwrap_or(expression);
        if expression == BUILTIN_RECEIVER {
            let name = expression.to_string();
            return Some(Value::Typed(ValueType::Library(name)));
        }
        // An item of `list[Self]`.
        if scope.is_this(expression) {
            let class = own_class(scope, self.ctx)?;
            return Some(Value::Typed(ValueType::Class(class)));
        }
        if expression.starts_with([')', '(', '{', '='])
            || expression.starts_with(BUILTIN_RECEIVER)
            || expression.starts_with("super")
        {
            return None;
        }
        let expression = unmarked(expression);
        let names: Vec<&str> = expression.split('.').collect();
        let is_call = |name: &&str| name.ends_with(')') || *name == ITEMS;
        let first_call = names.iter().position(is_call).unwrap_or(names.len());
        let (mut value, read) = self.start(&names, first_call, scope, steps)?;
        for name in &names[read..] {
            value = self.member(value, name, steps)?;
        }
        Some(value)
    }

    /// The value the first of `names` are, and how many: `first_call` is the
    /// place of the first one that is called.
    fn start(
        &self,
        names: &[&str],
        first_call: usize,
        scope: &CallerScope<'a>,
        steps: usize,
    ) -> Option<(Value<'a>, usize)> {
        if scope.is_this(names[0]) {
            return self
                .own_member(names.get(1)?, scope, steps)
                .map(|it| (it, 2));
        }
        let of_module = matches!(scope.language, Language::JavaScript | Language::Python);
        let called = names
            .get(first_call)
            .and_then(|name| name.strip_suffix("()"));
        if let Some(called) = called.filter(|_| first_call == 0 || of_module) {
            let mut path = names[..first_call].to_vec();
            path.push(called);
            let given = self.given_by_call(&path.join("."), scope, steps);
            if given.is_some() || first_call == 0 {
                return given.map(|given| (given, first_call + 1));
            }
        }
        let path = names[..first_call].join(".");
        if of_module {
            return self.in_module(&path, first_call, scope);
        }
        let indexed = |class| Value::Typed(ValueType::Indexed(class));
        match named_type(&path, scope, self.ctx)? {
            NamedType::Indexed(class) => Some((indexed(class), first_call)),
            NamedType::MemberOf { owner, members } => {
                let read = first_call.checked_sub(members.len())?;
                Some((indexed(owner), read))
            }
            NamedType::External => {
                names_type(&path).then_some((Value::Typed(ValueType::Library(path)), first_call))
            }
        }
    }

    /// What `path` stands for in a file of JavaScript, TypeScript or Python.
    fn in_module(
        &self,
        path: &str,
        count: usize,
        scope: &CallerScope<'a>,
    ) -> Option<(Value<'a>, usize)> {
        let none = ImportScope::default();
        let imports = self.ctx.import_scopes.get(scope.file_path);
        let imports = imports.map_or(&none, AsRef::as_ref);
        let index = self.ctx.modules;
        let Followed { denoted, rest } = index.denoted(path, scope, imports, Used::AsType);
        let read = count.checked_sub(rest.len())?;
        let name = path.split('.').next()?;
        match denoted {
            Denoted::Declared(uuid) => {
                let kind = self.ctx.kind_of(&uuid);
                // `new Pump()`, of a function too in JavaScript.
                let is_type = |kind: &EntityKind| {
                    kind.is_type_like() || *kind == EntityKind::Function && rest.is_empty()
                };
                if kind.is_some_and(is_type) {
                    let nested = nested_class(uuid, &rest, self.ctx).filter(|_| !rest.is_empty());
                    let class = |uuid| Value::Typed(ValueType::Class(uuid));
                    return Some(match nested {
                        Some(nested) => (class(nested), count),
                        None => (class(uuid), read),
                    });
                }
                Some((self.of_entity(uuid, "")?, read))
            }
            Denoted::Missing(modules) => {
                let last = path.rsplit('.').next().filter(|last| *last != name);
                let original = || {
                    let mut paths = imports.module_sources_of(name);
                    let of_python = || paths.next().and_then(|path| path.rsplit('.').next());
                    imports.imported_name_of(name).or_else(|| {
                        (scope.language == Language::Python)
                            .then(of_python)
                            .flatten()
                    })
                };
                let find = |name: &str| {
                    let files = modules.iter().filter_map(Module::whole_file);
                    let mut found = files.filter_map(|file| self.in_file(file, name));
                    found.next()
                };
                // `Options.log`, or `types.Options` of a whole module.
                let first = find(original().unwrap_or(name)).map(|value| (value, 1));
                first.or_else(|| Some((find(last?)?, count)))
            }
            Denoted::Undeclared => {
                if let Some(value) = self.in_file(scope.file_path, name) {
                    return Some((value, 1));
                }
                let is_library = imports.is_module() && names_type(path);
                is_library.then(|| {
                    let library = ValueType::Library(path.to_string());
                    (Value::Typed(library), count)
                })
            }
            Denoted::Foreign if names_type(path) => {
                Some((Value::Typed(ValueType::Library(path.to_string())), count))
            }
            Denoted::Module(_) | Denoted::Foreign | Denoted::Unknown => None,
        }
    }

    /// The variable, or the type that is no entity, `name` of `file`.
    fn in_file(&self, file: &str, name: &str) -> Option<Value<'a>> {
        let index = self.ctx.value_types;
        let (file, types) = index.of_files.get_key_value(file)?;
        if index.unindexed.contains(&(file.clone(), name.to_string())) {
            let name = name.to_string();
            return Some(Value::Unindexed { file, name });
        }
        let is_told = types.contains_key(name) || types.contains_key(&format!("{name}{ITEMS}"));
        is_told.then(|| Value::Told {
            types,
            name: name.to_string(),
            scope: CallerScope::of_file(file, ""),
        })
    }

    /// What the entity `uuid` tells of `name`.
    fn of_entity(&self, uuid: Uuid, name: &str) -> Option<Value<'a>> {
        let ctx = self.ctx;
        let entity = ctx.value_types.of_entities.get(&uuid)?;
        let types = &entity.types;
        if !types.contains_key(name) && !types.contains_key(&format!("{name}{ITEMS}")) {
            return None;
        }
        let fqn = ctx.fqn_of(&uuid)?;
        let is_type = ctx.kind_of(&uuid).is_some_and(EntityKind::is_type_like);
        let class = if is_type {
            Some(fqn)
        } else {
            owner_of(&uuid, ctx)
        };
        let class_name = class.map(|class| class.rsplit(['.', ':']).next().unwrap_or(class));
        Some(Value::Told {
            types,
            name: name.to_string(),
            scope: CallerScope {
                line: entity.line,
                enclosing_class: if is_type {
                    Some(&entity.name)
                } else {
                    class_name
                },
                enclosing_class_fqn: class,
                ..CallerScope::of_file(ctx.file_of(&uuid)?, fqn)
            },
        })
    }

    /// The member `name` of the object around `scope`: its own, or the one of
    /// a type around its class.
    fn own_member(&self, name: &str, scope: &CallerScope<'a>, steps: usize) -> Option<Value<'a>> {
        let member = |class: ValueType<'a>| self.member(Value::Typed(class), name, steps);
        match scope.language {
            Language::JavaScript | Language::Python => {
                member(ValueType::Class(own_class(scope, self.ctx)?))
            }
            Language::Cpp => member(ValueType::Indexed(cpp::own_class(scope, self.ctx)?)),
            _ => {
                let mut around = enclosing_types(scope, self.ctx);
                let own = around.find_map(|class| member(ValueType::Indexed(class)));
                // A property of a Kotlin file is seen as those of a class are.
                own.or_else(|| self.of_entity(named_value(name, scope, self.ctx)?, ""))
            }
        }
    }

    /// What the function `path` names gives when it is called.
    fn given_by_call(
        &self,
        path: &str,
        scope: &CallerScope<'a>,
        steps: usize,
    ) -> Option<Value<'a>> {
        let ctx = self.ctx;
        let uuid = if matches!(scope.language, Language::JavaScript | Language::Python) {
            let none = ImportScope::default();
            let imports = ctx.import_scopes.get(scope.file_path);
            let imports = imports.map_or(&none, AsRef::as_ref);
            match ctx.modules.denoted(path, scope, imports, Used::Called) {
                Followed {
                    denoted: Denoted::Declared(uuid),
                    rest,
                } if rest.is_empty() => uuid,
                _ => return None,
            }
        } else {
            let (qualifier, name) = match path.rfind(GLOBAL_RECEIVER) {
                Some(at) => path.split_at(at + GLOBAL_RECEIVER.len()),
                None => ("", path),
            };
            let call = CallIntent {
                method: name.to_string(),
                receiver: (!qualifier.is_empty()).then(|| qualifier.to_string()),
                line: scope.line,
                arg_count: None,
            };
            resolve_single_call_intent(&call, scope, ctx)?
        };
        let kind = ctx.kind_of(&uuid)?;
        if kind.is_type_like() {
            return Some(Value::Typed(self.type_at(uuid)?));
        }
        if let Some(given) = self.of_entity(uuid, "()") {
            return Some(given);
        }
        let owner = type_of_fqn(owner_of(&uuid, ctx)?, ctx.file_of(&uuid)?, ctx)?;
        let name = path.rsplit(['.', ':']).next()?;
        let class = self.type_at(owner)?;
        // Its name is that of its class for a constructor.
        let class_name = owner_of(&uuid, ctx)?.rsplit(['.', ':']).next()?;
        if class_name == name {
            return Some(Value::Typed(class));
        }
        self.member(Value::Typed(class), &format!("{name}()"), steps)
    }

    fn type_at(&self, uuid: Uuid) -> Option<ValueType<'a>> {
        let from = self.ctx.file_of(&uuid)?;
        Some(if super::modules::is_of_modules(from) {
            ValueType::Class(uuid)
        } else {
            let fqn = self.ctx.fqn_of(&uuid)?;
            ValueType::Indexed(SeenType { fqn, from })
        })
    }

    /// The type of `value`, that of a type its file writes included.
    fn typed(&self, value: Value<'a>, steps: usize) -> Option<Value<'a>> {
        let mut value = value;
        let mut steps = steps;
        while let Value::Told { types, name, scope } = &value {
            steps = steps.checked_sub(1)?;
            value = self.value(types.get(name)?, scope, steps)?;
        }
        Some(value)
    }

    /// What `read` (`log`, `getUsage()`, `[]`) is of `value`.
    fn member(&self, value: Value<'a>, read: &str, steps: usize) -> Option<Value<'a>> {
        let steps = steps.checked_sub(1)?;
        if let Value::Told { types, name, scope } = &value
            && let Some(gives) = given_by(read)
        {
            let items = format!("{name}{ITEMS}");
            if types.contains_key(&items) {
                return Some(match gives {
                    Gives::Same => value,
                    Gives::One => Value::Told {
                        types,
                        name: items,
                        scope: *scope,
                    },
                });
            }
        }
        match self.typed(value, steps)? {
            Value::Typed(ValueType::Indexed(class)) => self.member_of_type(class, read, steps),
            Value::Typed(ValueType::Class(class)) => {
                let member = self.member_of_class(class, read);
                let is_instance = || {
                    INSTANCES
                        .contains(&read)
                        .then_some(Value::Typed(ValueType::Class(class)))
                };
                member.or_else(is_instance)
            }
            Value::Unindexed { file, name } => {
                let types = self.ctx.value_types.of_files.get(file)?;
                let name = format!("{name}.{read}");
                let is_told =
                    types.contains_key(&name) || types.contains_key(&format!("{name}{ITEMS}"));
                is_told.then(|| Value::Told {
                    types,
                    name,
                    scope: CallerScope::of_file(file, ""),
                })
            }
            Value::Typed(ValueType::Library(_)) | Value::Told { .. } => None,
        }
    }

    /// What `read` is of a value of the type `class`: what the type, or one of
    /// its supertypes, tells, or else what a name says by convention.
    fn member_of_type(&self, class: SeenType<'a>, read: &str, steps: usize) -> Option<Value<'a>> {
        let ctx = self.ctx;
        let declaring = ctx.declared_as(class.fqn, class.from).next()?;
        let language = Language::of_file(ctx.file_of(&declaring)?);
        // A method the type declares is what is read, whatever it tells.
        let is_method = |class: SeenType<'_>| {
            let method = read.strip_suffix("()").unwrap_or(read);
            let kind = ctx.kind_of_fqn(&format!("{}.{method}", class.fqn), class.from);
            kind.is_some_and(EntityKind::is_function_like)
        };
        let names = if read.ends_with(')') && type_hierarchy(class, ctx).any(is_method) {
            vec![read.to_string()]
        } else {
            match language {
                Language::Java | Language::Kotlin | Language::Groovy => jvm_names_of(read),
                _ => vec![read.to_string()],
            }
        };
        let told = type_hierarchy(class, ctx).find_map(|class| {
            // A C# class may be declared in parts, a C++ one defined after it
            // is named.
            let parts: Vec<Uuid> = ctx.declared_as(class.fqn, class.from).collect();
            names.iter().find_map(|name| {
                let mut parts = parts.iter();
                parts.find_map(|part| self.of_entity(*part, name))
            })
        });
        let same = || Some(Value::Typed(ValueType::Indexed(class)));
        if let Some(told) = told {
            if self.gives_itself(&told, class, language, steps) {
                return same();
            }
            if self.typed(told.clone(), steps).is_some() || holds_items(&told) {
                return Some(told);
            }
        }
        if INSTANCES.contains(&read) || super::receivers::is_instance_of(class, read, ctx) {
            return same();
        }
        let method = read.strip_suffix("()")?;
        if let Some(given) = self.given_by_extension(class, method) {
            return Some(given);
        }
        let given = chains::given_by(class, method, language, ctx)?;
        Some(Value::Typed(ValueType::Indexed(given)))
    }

    /// Whether `told`, what a member of a value of the type `class` gives, is
    /// that value: `return this`, `apply { … }` in Kotlin, or the builder a
    /// method of its supertype says to be one of any subtype.
    fn gives_itself(
        &self,
        told: &Value<'a>,
        class: SeenType<'a>,
        language: Language,
        steps: usize,
    ) -> bool {
        let Value::Told { types, name, .. } = told else {
            return false;
        };
        let written = types.get(name).map(String::as_str);
        let is_scope_function = language == Language::Kotlin
            && written
                .and_then(|written| written.strip_suffix("()"))
                .is_some_and(|name| chains::SCOPE_FUNCTIONS.contains(&name));
        if written == Some("this") || is_scope_function {
            return true;
        }
        if !chains::is_builder(class.fqn) {
            return false;
        }
        match self.typed(told.clone(), steps) {
            Some(Value::Typed(ValueType::Indexed(given))) => {
                type_hierarchy(class, self.ctx).any(|class| class.fqn == given.fqn)
            }
            _ => false,
        }
    }

    /// What the only function named `method` extending the type `class` gives.
    fn given_by_extension(&self, class: SeenType<'_>, method: &str) -> Option<Value<'a>> {
        let ctx = self.ctx;
        if ctx.extended_types.is_empty() {
            return None;
        }
        let extends = |uuid: &&Uuid| {
            let extended = ctx.extended_types.get(uuid);
            extended.is_some_and(|it| super::hierarchy::is_or_extends(class, it, ctx))
        };
        let mut named = ctx.name_to_uuids.get(method)?.iter().filter(extends);
        let only = named.next().filter(|_| named.next().is_none())?;
        self.of_entity(*only, "()")
    }

    /// The same for a class of JavaScript, TypeScript or Python.
    fn member_of_class(&self, class: Uuid, read: &str) -> Option<Value<'a>> {
        let ctx = self.ctx;
        let itself = Value::Typed(ValueType::Class(class));
        let told = class_hierarchy(class, ctx).find_map(|class| self.of_entity(class, read))?;
        let is_itself = matches!(&told, Value::Told { types, name, .. }
            if types.get(name).is_some_and(|written| written == "this"));
        Some(if is_itself { itself } else { told })
    }
}

/// Whether the items of `value`, a container, are told.
fn holds_items(value: &Value<'_>) -> bool {
    match value {
        Value::Told { types, name, .. } => types.contains_key(&format!("{name}{ITEMS}")),
        _ => false,
    }
}
