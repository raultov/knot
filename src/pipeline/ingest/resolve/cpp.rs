//! What the names of a C or C++ file stand for.
//!
//! A name is looked up in the scopes around it, the innermost first: among the
//! members of a class and of its supertypes, among the declarations of a
//! namespace, then in the global scope and in the namespaces the file uses. A
//! header it includes may use others, and the arguments of a call bring those
//! of their types: a name no scope declares is the one declared once in the
//! repository.
//!
//! A member is often declared in a header and defined in a source file, both
//! under one FQN. The definition of a file that uses the namespace of the
//! class (`using namespace eng; void Motor::start() {}`) lacks that namespace
//! in its own: its class is found as any other name is.

use std::cmp::Reverse;

use uuid::Uuid;

use super::calls::{CallerScope, overloads_of, snake_to_camel};
use super::context::ResolutionContext;
use super::hierarchy::type_hierarchy;
use super::named_types::NamedType;
use super::receivers::owner_of;
use crate::models::{
    CREATION_RECEIVER, CallIntent, EntityKind, GLOBAL_RECEIVER, ImportScope, MACRO_RECEIVER,
};
use crate::pipeline::parser::languages::cpp::objc::property_set_by;

/// What the name of a type pointing to another ends with: `RepoPtr`.
const POINTER_SUFFIXES: [&str; 7] = [
    "SharedPtr",
    "UniquePtr",
    "WeakPtr",
    "Ptr",
    "Ref",
    "_ptr",
    "_ref",
];

/// Extensions of the files whose types and macros no other file sees.
const SOURCE_EXTENSIONS: [&str; 6] = [".c", ".cc", ".cpp", ".cxx", ".m", ".mm"];

/// The names a file sees from where `caller` is.
struct Names<'a, 'c> {
    caller: &'a CallerScope<'a>,
    ctx: &'a ResolutionContext<'c>,
    used: Option<&'a ImportScope>,
}

/// What is declared as an FQN.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Declares {
    Type,
    Namespace,
    Function,
    /// A method or a property of Objective-C, which is only called by a
    /// message.
    Member,
    Macro,
}

/// What `intent` calls, creates or uses, when its receiver is no value.
pub(super) fn resolve_cpp_call(
    intent: &CallIntent,
    caller: &CallerScope<'_>,
    ctx: &ResolutionContext<'_>,
) -> Option<Uuid> {
    let names = Names::of(caller, ctx);
    let Some(receiver) = intent.receiver.as_deref() else {
        return names.function(intent);
    };
    if receiver == MACRO_RECEIVER {
        return names.macro_named(&intent.method);
    }
    if let Some(qualifier) = receiver.strip_prefix(CREATION_RECEIVER) {
        let path = match qualifier.trim_start() {
            "" => intent.method.clone(),
            scope => format!("{scope}::{}", intent.method),
        };
        return names.created(&names.type_named(&path)?, intent);
    }
    names.function_in(receiver.strip_suffix(GLOBAL_RECEIVER)?, intent)
}

/// Whether `receiver` names a scope, a type to create or a macro, and no
/// value.
pub(super) fn is_named(receiver: Option<&str>) -> bool {
    receiver.is_none_or(|receiver| {
        receiver == MACRO_RECEIVER
            || receiver.ends_with(GLOBAL_RECEIVER)
            || receiver == CREATION_RECEIVER
            || receiver.starts_with(&format!("{CREATION_RECEIVER} "))
    })
}

/// The type `path` starts with, and what is read from it: `eng::Motor`,
/// `Motor.pump`. `None` for the name of a value. `MotorPtr`, which no scope
/// declares, is an alias of a header: a pointer to a `Motor`.
pub(super) fn cpp_type(
    path: &str,
    caller: &CallerScope<'_>,
    ctx: &ResolutionContext<'_>,
) -> Option<NamedType> {
    let names = Names::of(caller, ctx);
    let mut read = path.split('.');
    let name = read.next()?;
    let pointed = |suffix: &&str| names.type_named(name.strip_suffix(suffix)?);
    let named = names.type_named(name);
    let Some(owner) = named.or_else(|| POINTER_SUFFIXES.iter().find_map(pointed)) else {
        let last = name.rsplit("::").next().unwrap_or(name);
        let is_type = last.starts_with(char::is_uppercase) && !ctx.name_to_uuids.contains_key(last);
        return (is_type || name.starts_with("std::")).then_some(NamedType::External);
    };
    let members: Vec<String> = read.map(str::to_string).collect();
    Some(if members.is_empty() {
        NamedType::Indexed(owner)
    } else {
        NamedType::MemberOf { owner, members }
    })
}

/// The type a reference to `path` leads to: that of what it declares for a
/// value (`Mode::On`) or for a type of its own that is no entity.
pub(super) fn referenced_cpp_type(
    path: &str,
    caller: &CallerScope<'_>,
    ctx: &ResolutionContext<'_>,
) -> Option<Uuid> {
    let names = Names::of(caller, ctx);
    let around = || {
        path.rsplit_once("::")
            .and_then(|(scope, _)| names.type_named(scope))
    };
    names.nearest_type(&names.type_named(path).or_else(around)?)
}

/// The class around `caller`, by its FQN.
pub(super) fn own_class(caller: &CallerScope<'_>, ctx: &ResolutionContext<'_>) -> Option<String> {
    let names = Names::of(caller, ctx);
    let class = names.scopes().into_iter().next()?;
    names.has(&class, Declares::Type).then_some(class)
}

/// The method `intent` calls on a value of the type `fqn`, its own or an
/// inherited one.
pub(super) fn member_of_type(
    fqn: &str,
    intent: &CallIntent,
    caller: &CallerScope<'_>,
    ctx: &ResolutionContext<'_>,
) -> Option<Uuid> {
    Names::of(caller, ctx).member(fqn, intent, true)
}

/// The method `intent` calls on `super`, in Objective-C.
pub(super) fn member_of_supertypes(
    intent: &CallIntent,
    caller: &CallerScope<'_>,
    ctx: &ResolutionContext<'_>,
) -> Option<Uuid> {
    let names = Names::of(caller, ctx);
    let class = names.scopes().into_iter().next()?;
    let mut supertypes = type_hierarchy(&class, ctx).skip(1);
    supertypes.find_map(|class| names.message_to(class, &intent.method))
}

/// The method of the type a value is named after. No import tells that it is
/// the one meant, since `client` may be of any library: it is when it has the
/// method called, unless that is the caller.
pub(super) fn member_named_after(
    value: &str,
    intent: &CallIntent,
    caller: &CallerScope<'_>,
    ctx: &ResolutionContext<'_>,
) -> Option<Uuid> {
    let names = Names::of(caller, ctx);
    let methods = ctx.name_to_uuids.get(&intent.method)?;
    // `state_callback` may be a `CallbackManager` as well as a `Callback`.
    let is_only = |name: &str| {
        let owners = methods.iter().filter_map(|uuid| owner_of(uuid, ctx));
        let mut owners = owners.map(|owner| owner.rsplit("::").next().unwrap_or(owner));
        !owners.any(|owner| owner.len() > name.len() && owner.starts_with(name))
    };
    // Once a name is that of a type, a shorter one tells nothing.
    let mut types = types_named_as(value).into_iter().enumerate();
    let (at, name, class) = types.find_map(|(at, name)| {
        let class = names.type_named(&name)?;
        Some((at, name, class))
    })?;
    let is_whole = at < 2;
    names
        .member(&class, intent, is_whole)
        .filter(|_| is_whole || is_only(&name))
        .filter(|uuid| ctx.fqn_of(uuid) != Some(caller.fqn))
}

/// The names the type of the value `name` may have: `Client` and `client` for
/// `m_client`, then, for a name of several words, the last ones: `Signal` for
/// `mWaitSignal`.
fn types_named_as(name: &str) -> Vec<String> {
    let name = name.rsplit("::").next().unwrap_or(name).trim_matches('_');
    let prefixes = ["m_", "s_", "g_"];
    let bare = prefixes.iter().find_map(|prefix| name.strip_prefix(prefix));
    let of_member = || {
        name.strip_prefix('m')
            .filter(|rest| rest.starts_with(char::is_uppercase))
    };
    let bare = bare.or_else(of_member).unwrap_or(name);
    let camel = snake_to_camel(bare);
    let is_word = |&(at, c): &(usize, char)| {
        at > 0 && c.is_uppercase() && !camel[..at].ends_with(char::is_uppercase)
    };
    let words = camel.char_indices().filter(is_word);
    let last = words
        .map(|(at, _)| camel[at..].to_string())
        .collect::<Vec<_>>();
    [vec![camel, bare.to_string()], last].concat()
}

/// Those of `methods` that all of them are, or override.
pub(super) fn overridden_by_all(methods: &[Uuid], ctx: &ResolutionContext<'_>) -> Vec<Uuid> {
    let extends = |class: &str, base: &str| type_hierarchy(class, ctx).any(|class| class == base);
    let is_base = |uuid: &&Uuid| {
        owner_of(uuid, ctx).is_some_and(|base| {
            let mut owners = methods.iter().map(|other| owner_of(other, ctx));
            owners.all(|class| class.is_some_and(|class| extends(class, base)))
        })
    };
    methods.iter().filter(is_base).copied().collect()
}

/// The method of the class around `caller` that `intent` calls on `this`.
/// `None` inside when the class is known, and has none.
pub(super) fn member_of_own_class(
    intent: &CallIntent,
    caller: &CallerScope<'_>,
    ctx: &ResolutionContext<'_>,
) -> Option<Option<Uuid>> {
    let names = Names::of(caller, ctx);
    let class = names.scopes().into_iter().next()?;
    let member = names.member(&class, intent, true);
    (member.is_some() || names.has(&class, Declares::Type)).then_some(member)
}

/// Whether `uuid` is the definition of a method whose class is declared under
/// a longer FQN, the one of a method among `others`.
pub(super) fn is_defined_without_namespace(
    uuid: &Uuid,
    others: &[Uuid],
    ctx: &ResolutionContext<'_>,
) -> bool {
    let (Some(fqn), Some(owner)) = (ctx.fqn_of(uuid), owner_of(uuid, ctx)) else {
        return false;
    };
    !ctx.fqn_to_uuid.contains_key(owner)
        && others.iter().any(|other| {
            ctx.fqn_of(other)
                .and_then(|other| other.strip_suffix(fqn))
                .is_some_and(|scope| scope.ends_with("::"))
        })
}

/// How many names given to a type are followed to it: two may stand for each
/// other.
const MAX_ALIASES: usize = 4;

impl<'a, 'c> Names<'a, 'c> {
    fn of(caller: &'a CallerScope<'a>, ctx: &'a ResolutionContext<'c>) -> Self {
        let used = ctx.import_scopes.get(caller.file_path).map(AsRef::as_ref);
        Self { caller, ctx, used }
    }

    /// The scopes around the caller, the innermost first and the global one,
    /// which has no name, last.
    fn scopes(&self) -> Vec<String> {
        let own = self.caller.enclosing_class_fqn;
        let Some(own) = own.or(self.caller.enclosing_class) else {
            return vec![String::new()];
        };
        let own = self.home(own);
        let around =
            std::iter::successors(Some(own.as_str()), |scope| Some(scope.rsplit_once("::")?.0));
        around.map(str::to_string).chain([String::new()]).collect()
    }

    /// The FQN of the scope a definition writes as `own`: `eng::Motor` for the
    /// `Motor` of `void Motor::start() {}` in a file using `eng`.
    fn home(&self, own: &str) -> String {
        if self.ctx.fqn_to_uuid.contains_key(own) {
            return own.to_string();
        }
        let used = self.used.into_iter().flat_map(|used| &used.wildcards);
        let is_type = |fqn: &String| self.has(fqn, Declares::Type);
        used.map(|namespace| format!("{namespace}::{own}"))
            .find(is_type)
            .or_else(|| self.only_ending_with(own, Declares::Type))
            .unwrap_or_else(|| own.to_string())
    }

    /// The FQNs `path` may be declared under, in the order they are looked up.
    fn places(&self, path: &str) -> Vec<String> {
        if let Some(path) = path.strip_prefix(GLOBAL_RECEIVER) {
            return vec![path.to_string()];
        }
        let scopes = self.scopes();
        let mut places = Vec::new();
        for scope in &scopes {
            let classes = type_hierarchy(scope, self.ctx);
            places.extend(classes.map(|class| within(class, path)));
        }
        // What the file uses is named from any scope around it.
        if let Some(used) = self.used {
            let (first, rest) = path.split_at(path.find("::").unwrap_or(path.len()));
            let imports = used.imports.iter().filter(|(name, _)| name == first);
            let imported = imports.map(|(_, imported)| format!("{imported}{rest}"));
            let namespaces = used.wildcards.iter();
            let imported = imported.chain(namespaces.map(|used| format!("{used}::{path}")));
            for path in imported {
                places.extend(scopes.iter().map(|scope| within(scope, &path)));
            }
        }
        if !self.ctx.namespace_aliases.is_empty() {
            places = places
                .into_iter()
                .map(|path| self.unaliased(path))
                .collect();
        }
        places
    }

    /// The FQN `path` with the namespace it starts with under its own name:
    /// `eng::motors::start` for `m::start`, where `namespace m = eng::motors;`.
    fn unaliased(&self, path: String) -> String {
        let ends = path
            .match_indices("::")
            .map(|(end, _)| end)
            .chain([path.len()]);
        let aliases = self.ctx.namespace_aliases;
        let alias = ends
            .map(|end| path.split_at(end))
            .find_map(|(alias, rest)| Some((alias, aliases.get(alias)?, rest)));
        let Some((alias, named, rest)) = alias else {
            return path;
        };
        // The namespace is named from where the alias is declared.
        let around = std::iter::successors(Some(alias), |scope| {
            (!scope.is_empty()).then(|| scope.rsplit_once("::").map_or("", |(around, _)| around))
        });
        let named = named.trim_start_matches(GLOBAL_RECEIVER);
        let declared = around
            .skip(1)
            .map(|scope| within(scope, named))
            .find(|fqn| self.has(fqn, Declares::Namespace) && !aliases.contains_key(fqn));
        declared.unwrap_or_else(|| named.to_string()) + rest
    }

    fn declares(&self, uuid: &Uuid) -> Option<Declares> {
        match self.ctx.kind_of(uuid)? {
            EntityKind::CppNamespace => Some(Declares::Namespace),
            EntityKind::MacroDefinition => Some(Declares::Macro),
            EntityKind::CppMethod | EntityKind::CFunction | EntityKind::RustFunction => {
                Some(Declares::Function)
            }
            EntityKind::ObjcMethod | EntityKind::ObjcProperty => Some(Declares::Member),
            kind => kind.is_type_like().then_some(Declares::Type),
        }
    }

    /// The declarations of `fqn` that are a `sort`, in a language the caller's
    /// can use.
    fn declared(&self, fqn: &str, sort: Declares) -> Vec<Uuid> {
        let Some(first) = self.ctx.fqn_to_uuid.get(fqn) else {
            return Vec::new();
        };
        let declared = overloads_of(fqn, first, self.ctx).iter().copied();
        declared
            .filter(|uuid| self.declares(uuid) == Some(sort))
            .filter(|uuid| self.ctx.is_callable_from(uuid, self.caller.file_path))
            .collect()
    }

    fn has(&self, fqn: &str, sort: Declares) -> bool {
        !self.declared(fqn, sort).is_empty()
    }

    /// The one of `uuids`, declarations of one thing, to link to: that of the
    /// caller's file, else the nearest by its directory.
    fn nearest(&self, uuids: &[Uuid]) -> Option<Uuid> {
        let caller = self.caller.file_path;
        let distance = |uuid: &&Uuid| {
            let file = self.ctx.file_of(uuid).unwrap_or("");
            (file != caller, Reverse(shared_directories(file, caller)))
        };
        // The first of several is taken.
        uuids.iter().min_by_key(distance).copied()
    }

    /// The type of the FQN `fqn`. One a source file defines is another file's
    /// only when no header defines it.
    fn nearest_type(&self, fqn: &str) -> Option<Uuid> {
        let types = self.declared(fqn, Declares::Type);
        let visible: Vec<Uuid> = types
            .iter()
            .copied()
            .filter(|uuid| self.sees(uuid))
            .collect();
        let seen = if visible.is_empty() { types } else { visible };
        // A class stands for its categories, unless it is of a library.
        let is_part = |uuid: &Uuid| self.ctx.kind_of(uuid) == Some(&EntityKind::ObjcCategory);
        let whole: Vec<Uuid> = seen.iter().copied().filter(|it| !is_part(it)).collect();
        self.nearest(if whole.is_empty() { &seen } else { &whole })
    }

    /// Whether the caller's file sees the type or the macro `uuid`: a source
    /// file is included by none, but for those compiled as one.
    fn sees(&self, uuid: &Uuid) -> bool {
        self.ctx.file_of(uuid).is_none_or(|file| {
            let is_source = SOURCE_EXTENSIONS
                .iter()
                .any(|extension| file.ends_with(extension));
            !is_source || self.ctx.are_compiled_together(file, self.caller.file_path)
        })
    }

    /// The FQN of what is declared under a path ending with `path`, when that
    /// is one thing.
    fn only_ending_with(&self, path: &str, sort: Declares) -> Option<String> {
        let path = path.trim_start_matches(GLOBAL_RECEIVER);
        let last = path.rsplit("::").next()?;
        let named = self.ctx.name_to_uuids.get(last)?.iter();
        let mut fqns = named
            .filter(|uuid| self.declares(uuid) == Some(sort))
            .filter(|uuid| self.ctx.is_callable_from(uuid, self.caller.file_path))
            .filter_map(|uuid| self.ctx.fqn_of(uuid))
            .filter(|fqn| {
                let scope = fqn.strip_suffix(path);
                scope.is_some_and(|scope| scope.is_empty() || scope.ends_with("::"))
            });
        let first = fqns.next()?;
        fqns.all(|fqn| fqn == first).then(|| first.to_string())
    }

    /// The FQN of the type `path` names.
    fn type_named(&self, path: &str) -> Option<String> {
        self.type_at(path, MAX_ALIASES)
    }

    /// The same, `steps` being how many other names of a type are followed: a
    /// header may give one (`typedef struct Motor motor_t;`), which an entity
    /// of a type of the same name hides.
    fn type_at(&self, path: &str, steps: usize) -> Option<String> {
        let found = self.places(path).into_iter().find_map(|fqn| {
            if self.has(&fqn, Declares::Type) {
                return Some(fqn);
            }
            let (file, stands_for) = self.ctx.value_types.aliased(&fqn)?;
            let scope = fqn.rsplit_once("::").map(|(scope, _)| scope);
            let declaring = CallerScope {
                enclosing_class: scope,
                enclosing_class_fqn: scope,
                ..CallerScope::of_file(file, "")
            };
            let stands_for = stands_for.trim_matches(['<', '>']);
            Names::of(&declaring, self.ctx).type_at(stands_for, steps.checked_sub(1)?)
        });
        found.or_else(|| self.only_ending_with(path, Declares::Type))
    }

    fn takes_arguments_of(&self, uuid: &Uuid, intent: &CallIntent) -> bool {
        let arities = self.ctx.uuid_to_arg_count;
        let declared = arities.and_then(|arities| arities.get(uuid));
        match (intent.arg_count, declared) {
            (Some(call), Some(declared)) => call == *declared,
            _ => true,
        }
    }

    /// The function `fqn` taking the arguments of `intent`.
    fn function_at(&self, fqn: &str, intent: &CallIntent) -> Option<Uuid> {
        let mut functions = self.declared(fqn, Declares::Function);
        functions.retain(|uuid| self.takes_arguments_of(uuid, intent));
        self.nearest(&functions)
    }

    /// The method `intent` calls of the type `class` or of the nearest of its
    /// supertypes having one. One taking other arguments does when no other is
    /// found, if it `may_differ`.
    fn member(&self, class: &str, intent: &CallIntent, may_differ: bool) -> Option<Uuid> {
        let declared = || {
            let classes = type_hierarchy(class, self.ctx);
            classes.map(|class| format!("{class}::{}", intent.method))
        };
        let fitting = declared().find_map(|fqn| self.function_at(&fqn, intent));
        let sent = || {
            let mut classes = type_hierarchy(class, self.ctx);
            classes.find_map(|class| self.message_to(class, &intent.method))
        };
        fitting.or_else(sent).or_else(|| {
            let mut any = declared().filter(|_| may_differ);
            any.find_map(|fqn| self.nearest(&self.declared(&fqn, Declares::Function)))
        })
    }

    /// The method of the selector `selector` the class `class` of Objective-C
    /// declares, or the property it reads or gives a value.
    fn message_to(&self, class: &str, selector: &str) -> Option<Uuid> {
        let member = |name: &str| {
            let declared = self.declared(&within(class, name), Declares::Member);
            self.nearest(&declared)
        };
        member(selector).or_else(|| member(&property_set_by(selector)?))
    }

    /// The constructor of the type `fqn` taking the arguments of `intent`, or
    /// that type.
    fn created(&self, fqn: &str, intent: &CallIntent) -> Option<Uuid> {
        let class = self.nearest_type(fqn)?;
        if matches!(
            self.ctx.kind_of(&class),
            Some(EntityKind::Enum | EntityKind::ObjcProtocol)
        ) {
            return None;
        }
        let name = fqn.rsplit("::").next()?;
        let constructor = format!("{fqn}::{name}");
        Some(self.function_at(&constructor, intent).unwrap_or(class))
    }

    /// The function, or the type an object is created of, that `fqn` is.
    fn called(&self, fqn: &str, intent: &CallIntent) -> Option<Uuid> {
        self.function_at(fqn, intent).or_else(|| {
            let is_type = self.has(fqn, Declares::Type);
            is_type.then(|| self.created(fqn, intent)).flatten()
        })
    }

    /// `start()`: what the scopes around the call declare as that name, or
    /// else a macro, or the only function of that name.
    fn function(&self, intent: &CallIntent) -> Option<Uuid> {
        let name = intent.method.as_str();
        let of_scopes = || {
            let mut places = self.places(name).into_iter();
            places.find_map(|fqn| self.called(&fqn, intent))
        };
        of_scopes()
            .or_else(|| self.macro_named(name))
            .or_else(|| self.only_function(name, "", intent))
            .or_else(|| {
                let class = self.only_ending_with(name, Declares::Type)?;
                self.created(&class, intent)
            })
            .or_else(|| {
                // One taking other arguments, as far as its signature tells.
                let class = self.scopes().into_iter().next()?;
                let member = self.member(&class, intent, true);
                member.filter(|uuid| self.declares(uuid) == Some(Declares::Function))
            })
    }

    /// `eng::start()`, `Motor::create()`, `::open()`.
    fn function_in(&self, scope: &str, intent: &CallIntent) -> Option<Uuid> {
        if scope.is_empty() {
            return self.called(&intent.method, intent);
        }
        let is_type = |fqn: &String| self.has(fqn, Declares::Type);
        let is_scope = |fqn: &String| is_type(fqn) || self.has(fqn, Declares::Namespace);
        let places = self.places(scope).into_iter().find(is_scope);
        let scope = places
            .or_else(|| self.only_ending_with(scope, Declares::Type))
            .or_else(|| self.only_ending_with(scope, Declares::Namespace))?;
        let scope = self.unaliased(scope);
        let named = format!("{scope}::{}", intent.method);
        if is_type(&scope) {
            let member = self.member(&scope, intent, true);
            return member.or_else(|| self.called(&named, intent));
        }
        // One of an inline namespace, or a namespace of the same name used by
        // the one named.
        self.called(&named, intent)
            .or_else(|| self.only_function(&intent.method, &format!("{scope}::"), intent))
    }

    /// The only function of the repository named `name`, in a namespace
    /// starting with `within`, that is a member of no type and takes the
    /// arguments of `intent`.
    fn only_function(&self, name: &str, within: &str, intent: &CallIntent) -> Option<Uuid> {
        let ctx = self.ctx;
        let is_free = |uuid: &Uuid| {
            // One Rust exports, whose crate is no namespace.
            ctx.kind_of(uuid) == Some(&EntityKind::RustFunction)
                || owner_of(uuid, ctx).is_none_or(|owner| {
                    self.has(owner, Declares::Namespace) && !self.has(owner, Declares::Type)
                })
        };
        let mut functions: Vec<Uuid> = ctx.name_to_uuids.get(name)?.clone();
        functions.retain(|uuid| {
            self.declares(uuid) == Some(Declares::Function)
                && ctx.is_callable_from(uuid, self.caller.file_path)
                && ctx.fqn_of(uuid).is_some_and(|fqn| fqn.starts_with(within))
                && is_free(uuid)
        });
        let first = ctx.fqn_of(functions.first()?);
        if functions.iter().any(|uuid| self.ctx.fqn_of(uuid) != first) {
            return None;
        }
        functions.retain(|uuid| self.takes_arguments_of(uuid, intent));
        self.nearest(&functions)
    }

    /// The macro `name`: that of the file, or of a header. The value of a
    /// macro uses no macro of its name.
    fn macro_named(&self, name: &str) -> Option<Uuid> {
        let mut macros: Vec<Uuid> = self.ctx.name_to_uuids.get(name)?.clone();
        macros.retain(|uuid| {
            self.declares(uuid) == Some(Declares::Macro)
                && self.ctx.fqn_of(uuid) != Some(self.caller.fqn)
                && self.ctx.is_callable_from(uuid, self.caller.file_path)
                && self.sees(uuid)
        });
        self.nearest(&macros)
    }
}

/// The FQN of what the scope `scope`, the global one if empty, declares as
/// `path`.
fn within(scope: &str, path: &str) -> String {
    if scope.is_empty() {
        path.to_string()
    } else {
        format!("{scope}::{path}")
    }
}

/// How many directories the paths `a` and `b` share, from the root.
fn shared_directories(a: &str, b: &str) -> usize {
    fn directories(path: &str) -> impl Iterator<Item = &str> {
        let directories = path.rsplit_once('/').map(|(directories, _)| directories);
        directories.into_iter().flat_map(|path| path.split('/'))
    }
    let shared = directories(a).zip(directories(b));
    shared.take_while(|(a, b)| a == b).count()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn directories_are_shared_from_the_root() {
        for (a, b, shared) in [
            ("src/a.c", "src/b.c", 1),
            ("src/a/a.c", "src/a/b.c", 2),
            ("src/a/a.c", "src/b/b.c", 1),
            ("a.c", "b.c", 0),
            ("a.c", "src/b.c", 0),
            ("srcs/a.c", "src/b.c", 0),
        ] {
            assert_eq!(shared_directories(a, b), shared, "{a} {b}");
        }
    }

    #[test]
    fn a_value_is_named_after_its_type() {
        for (value, types) in [
            ("client", vec!["Client", "client"]),
            ("m_client", vec!["Client", "client"]),
            ("mClient", vec!["Client", "Client"]),
            ("uart_bus_", vec!["UartBus", "uart_bus", "Bus"]),
            (
                "g_lastEventList",
                vec!["LastEventList", "lastEventList", "EventList", "List"],
            ),
            ("eng::TPC", vec!["TPC", "TPC"]),
            ("motor", vec!["Motor", "motor"]),
        ] {
            assert_eq!(types_named_as(value), types, "{value}");
        }
    }

    #[test]
    fn a_receiver_names_a_scope_or_a_value() {
        for receiver in [
            None,
            Some("::"),
            Some("eng::"),
            Some("new"),
            Some("new eng"),
            Some("#define"),
        ] {
            assert!(is_named(receiver), "{receiver:?}");
        }
        for receiver in ["repo", "Repo", "eng::Repo", "news", "this", "()"] {
            assert!(!is_named(Some(receiver)), "{receiver}");
        }
    }
}
