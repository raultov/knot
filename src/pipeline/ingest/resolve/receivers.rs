//! The target of a call made on a value, a type or a module, in every
//! language but Rust.
//!
//! The parser gives the receiver of a call the type its file tells, or its
//! text ([`crate::pipeline::parser::declared_types`]). A type leads to its
//! methods and to those of its supertypes, and to nothing else: what it does
//! not declare is a method of a library, or one a macro or an annotation
//! generates. A module leads to what it declares.
//!
//! `conn.close()`, with a `conn` of an unknown type, says little of its
//! target: the repository may declare a `close` that has nothing to do with
//! it. What is known of the receiver rules most homonyms out: it is a value,
//! so it has methods and no functions, and it is not an instance of the class
//! around the call for having a method of the same name.

use std::borrow::Cow;
use std::collections::HashSet;
use std::sync::Arc;

use uuid::Uuid;

use super::calls::{
    CallerScope, Language, disambiguate_by_receiver_chain, disambiguate_overload,
    is_single_declaration, overloads_of, receiver_type_names, receiver_type_paths,
    resolve_implicit_this_call, resolve_in_type_hierarchy, snake_to_camel, visible_from_jvm_caller,
};
use super::context::{ResolutionContext, simple_type_name};
use super::cpp;
use super::hierarchy::{
    class_hierarchy, class_in, class_member, is_or_extends, may_have_members, nested_class,
    own_class, type_hierarchy,
};
use super::modules::{Denoted, Followed, Module, Part, Used};
use super::named_types::{NamedType, enclosing_types, imported_member, named_type, type_of_fqn};
use super::projects::SeenType;
use super::standard_methods::{is_of_foundation, is_standard};
use super::told::{ValueType, class_of, type_of_value};
use crate::models::{
    BUILTIN_RECEIVER, CallIntent, DECORATOR_RECEIVER, EntityKind, ImportScope, LanguageFamily,
    UNKNOWN_RECEIVER,
};

/// The names what a type gives of its only instance is read from: a call on it
/// is one of a method of the type.
pub(super) const INSTANCES: [&str; 9] = [
    "INSTANCE",
    "Instance",
    "instance",
    "getInstance()",
    "get_instance()",
    "instance()",
    "GetInstance()",
    "shared",
    "Companion",
];

/// How many functions returning what another does are followed.
const MAX_WRAPPERS: usize = 4;

/// How many objects made of others are followed.
const MAX_PARTS: usize = 8;

/// How many types may declare a method, in a language that writes few types,
/// for the one a file declares to be that of a value of the file.
const MAX_HOMONYMS: usize = 3;

/// `<motor_t>` → `motor_t`, `<com.x.Pool>.get()` → `com.x.Pool.get()`: a name
/// the parser tells is no variable of the file. Any other receiver as it is.
pub(super) fn unmarked(receiver: &str) -> String {
    match receiver.strip_prefix('<').and_then(|r| r.split_once('>')) {
        Some((name, rest)) => format!("{name}{rest}"),
        None => receiver.to_string(),
    }
}

/// The first and the last line of the object `{3-9}store`, with the name the
/// file or the class gives it, empty for one of a function.
fn object_written(maker: &str) -> Option<((usize, usize), &str)> {
    let (lines, name) = maker.strip_prefix('{')?.split_once('}')?;
    let (first, last) = lines.split_once('-')?;
    Some(((first.parse().ok()?, last.parse().ok()?), name))
}

/// Whether `name` is written as a type is: `Repo`, `ns::Repo`, `java.util.Map`.
pub(super) fn names_type(name: &str) -> bool {
    let last = simple_type_name(name);
    last.starts_with(char::is_uppercase)
        && last
            .chars()
            .all(|c| c.is_alphanumeric() || c == '_' || c == '$')
}

/// Whether `uuid` is a method of a value, unlike the functions, the variables
/// and the types of a module, a namespace or a file. A function extending a
/// type is.
pub(super) fn is_method(uuid: &Uuid, ctx: &ResolutionContext<'_>) -> bool {
    if ctx.extended_types.contains_key(uuid) {
        return true;
    }
    match ctx.kind_of(uuid) {
        // A C++ function has the kind of a method.
        Some(EntityKind::CppMethod) if ctx.fqn_of(uuid).is_some() => owner_of(uuid, ctx)
            .is_some_and(|owner| {
                let file = ctx.file_of(uuid).unwrap_or("");
                ctx.kind_of_fqn(owner, file) != Some(&EntityKind::CppNamespace)
            }),
        Some(kind) => matches!(
            kind,
            EntityKind::Method
                | EntityKind::KotlinMethod
                | EntityKind::GroovyMethod
                | EntityKind::CSharpMethod
                | EntityKind::PythonMethod
                | EntityKind::CppMethod
                | EntityKind::ObjcMethod
                | EntityKind::ObjcProperty
        ),
        None => true,
    }
}

/// Whether `read` from the type `owner` is an object of that type: a constant
/// of an enum, a companion object.
pub(super) fn is_instance_of(owner: SeenType<'_>, read: &str, ctx: &ResolutionContext<'_>) -> bool {
    let SeenType { fqn, from } = owner;
    let is_enum = ctx.kind_of_fqn(fqn, from).is_some_and(|kind| {
        matches!(
            kind,
            EntityKind::Enum
                | EntityKind::KotlinEnum
                | EntityKind::GroovyEnum
                | EntityKind::CSharpEnum
        )
    });
    let read = ctx.kind_of_fqn(&format!("{fqn}.{read}"), from);
    is_enum || read == Some(&EntityKind::KotlinCompanionObject)
}

/// The scope an entity is declared in: its FQN without its name.
pub(super) fn owner_of<'a>(uuid: &Uuid, ctx: &'a ResolutionContext<'_>) -> Option<&'a str> {
    let fqn = ctx.fqn_of(uuid)?;
    // `Motor::startWithSpeed:`
    if fqn.ends_with(':') {
        return fqn.split_once("::").map(|(owner, _)| owner);
    }
    let name = fqn.rsplit(['.', ':']).next()?;
    let owner = fqn[..fqn.len() - name.len()].trim_end_matches(['.', ':']);
    (!owner.is_empty()).then_some(owner)
}

/// The method `intent` calls on its receiver.
pub(super) fn resolve_receiver_call(
    intent: &CallIntent,
    caller: &CallerScope<'_>,
    ctx: &ResolutionContext<'_>,
) -> Option<Uuid> {
    Call::of(intent, false, caller, ctx)?.target()
}

/// The member `intent` reads of its receiver without calling it
/// (`this.name`). What a value of an unknown type holds is seldom worth a
/// guess: any object has a `name`.
pub(super) fn resolve_member_access(
    intent: &CallIntent,
    caller: &CallerScope<'_>,
    ctx: &ResolutionContext<'_>,
) -> Option<Uuid> {
    Call::of(intent, true, caller, ctx)?.target()
}

/// The resolution of one call, or of a member read.
struct Call<'a, 'c> {
    intent: &'a CallIntent,
    receiver: &'a str,
    /// What the receiver is read from, when its file does not tell its type,
    /// or the lines of the object it is (`{3-9}this.store`).
    maker: Option<&'a str>,
    /// A read, or a decorator: what a value of an unknown type has is seldom
    /// worth a guess.
    is_access: bool,
    caller: &'a CallerScope<'a>,
    ctx: &'a ResolutionContext<'c>,
}

impl<'a, 'c> Call<'a, 'c> {
    fn of(
        intent: &'a CallIntent,
        is_access: bool,
        caller: &'a CallerScope<'a>,
        ctx: &'a ResolutionContext<'c>,
    ) -> Option<Self> {
        let receiver = intent.receiver.as_deref()?;
        let decorator = receiver.strip_prefix(DECORATOR_RECEIVER);
        let is_access = is_access || decorator.is_some();
        let receiver = decorator.unwrap_or(receiver);
        let made = receiver.split_once('=');
        let (receiver, maker) = made.map_or((receiver, None), |(it, maker)| (it, Some(maker)));
        Some(Self {
            intent,
            receiver,
            maker,
            is_access,
            caller,
            ctx,
        })
    }

    fn target(&self) -> Option<Uuid> {
        let is_javascript = self.caller.language == Language::JavaScript;
        let maker = self.maker.filter(|_| is_javascript);
        if is_javascript && let Some(target) = self.on_field() {
            return target;
        }
        if let Some(uuid) = maker.and_then(|maker| self.of_maker(maker)) {
            return Some(uuid);
        }
        if let Some(target) = self.on_told_type() {
            return target;
        }
        // A part of what a call gives is a value of its own.
        if self.receiver.is_empty() {
            return None;
        }
        if self.caller.is_this(self.receiver) {
            return self.on_this();
        }
        if self.receiver.starts_with(BUILTIN_RECEIVER) {
            return self.extension(Some(self.caller.sees(BUILTIN_RECEIVER)));
        }
        if self.receiver.starts_with(UNKNOWN_RECEIVER) {
            return self.on_value();
        }
        let scope = self.ctx.import_scopes.get(self.caller.file_path);
        match (self.caller.language, scope) {
            (Language::JavaScript, None) => self.in_module(&Arc::default()),
            (Language::JavaScript | Language::Python, Some(scope)) => self.in_module(scope),
            _ => self.on_type(),
        }
    }

    /// A call on a value of a type some file tells: none inside when that type
    /// has no such method. `None` when no file does.
    fn on_told_type(&self) -> Option<Option<Uuid>> {
        let (caller, ctx) = (self.caller, self.ctx);
        // A name alone may be that of a type, unless a module gives a value.
        let of_module = matches!(caller.language, Language::JavaScript | Language::Python);
        let read = Some(self.receiver)
            .filter(|receiver| of_module || receiver.contains(['.', ')']))
            .filter(|receiver| !receiver.is_empty() && !caller.is_this(receiver));
        let mut expressions = self.maker.into_iter().chain(read);
        let told = expressions.find_map(|expression| type_of_value(expression, caller, ctx));
        match told? {
            ValueType::Indexed(class) => Some(self.member_or_extension(class)),
            ValueType::Class(class) if ctx.kind_of(&class) == Some(&EntityKind::Function) => {
                Some(self.on_declared(class))
            }
            ValueType::Class(class) => {
                let member = class_member(class, &self.intent.method, caller.file_path, ctx);
                let member = member.map(|uuid| self.overload(uuid));
                // The methods of an interface are no entities.
                let is_class = matches!(
                    ctx.kind_of(&class),
                    Some(EntityKind::Class | EntityKind::PythonClass)
                );
                (member.is_some() || is_class).then_some(member)
            }
            ValueType::Library(name) => Some(match caller.language {
                Language::JavaScript | Language::Python if name == BUILTIN_RECEIVER => None,
                Language::JavaScript | Language::Python => self.of_dependency(),
                Language::Groovy => {
                    let extension = self.extension(Some(caller.sees(&name)));
                    extension.or_else(|| self.extension_of_groovy())
                }
                _ => self.extension(Some(caller.sees(&name))),
            }),
        }
    }

    /// `p.store.open()`, with `store = { open() {} }` in the class of `p`:
    /// the method carries the field (`Page.store.open`). None inside when the
    /// object has no such method, `None` when the receiver is no such field.
    fn on_field(&self) -> Option<Option<Uuid>> {
        let (caller, ctx) = (self.caller, self.ctx);
        let method = &self.intent.method;
        let of_class = |expression: &'a str| {
            let mut ends = expression.rmatch_indices('.').map(|(end, _)| end);
            ends.find_map(|end| {
                let class = class_of(&expression[..end], caller, ctx)?;
                let field = expression[end + 1..].split('.').next()?;
                Some((class, field))
            })
        };
        let maker = self.maker;
        let maker = maker.map(|maker| object_written(maker).map_or(maker, |(_, name)| name));
        let expressions = maker.into_iter().chain([self.receiver]);
        expressions.filter_map(of_class).find_map(|(class, field)| {
            let path = format!("{field}.{method}");
            if let Some(member) = class_member(class, &path, caller.file_path, ctx) {
                return Some(Some(member));
            }
            class_hierarchy(class, ctx).find_map(|class| {
                let path = format!("{}.{field}", ctx.fqn_of(&class)?);
                let file = ctx.file_of(&class)?;
                let renamed = ctx.modules.renamed_in(&class, &path, file, method);
                renamed.or_else(|| self.in_parts(file, &path, MAX_PARTS))
            })
        })
    }

    /// The method called that the parts of the object, or of the prototype,
    /// `path` of `file` have. None inside when none has it, `None` when the
    /// file does not tell them all.
    fn in_parts(&self, file: &str, path: &str, steps: usize) -> Option<Option<Uuid>> {
        let steps = steps.checked_sub(1)?;
        let parts = self.ctx.modules.parts_of(file, path);
        let mut are_known = !parts.is_empty();
        for part in &parts {
            let had = match *part {
                Part::Written | Part::Platform | Part::Foreign => Some(None),
                Part::Of(uuid) => self.had_by(uuid, steps),
                Part::ResultOf(function) => self.made_by(function),
                Part::Unknown => None,
            };
            match had {
                Some(Some(uuid)) => return Some(Some(uuid)),
                had => are_known &= had.is_some(),
            }
        }
        // The name alone tells what a package may have.
        let is_of_package = parts.contains(&Part::Foreign);
        let of_package = is_of_package.then(|| self.of_dependency()).flatten();
        of_package.map(Some).or(are_known.then_some(None))
    }

    /// The method called that `uuid`, a class, a function or an object, has.
    /// None inside when it has none, `None` when its file does not tell.
    fn had_by(&self, uuid: Uuid, steps: usize) -> Option<Option<Uuid>> {
        let (caller, ctx) = (self.caller, self.ctx);
        let method = &self.intent.method;
        let kind = ctx.kind_of(&uuid);
        if kind.is_none_or(may_have_members)
            && let Some(member) = class_member(uuid, method, caller.file_path, ctx)
        {
            return Some(Some(self.overload(member)));
        }
        if matches!(kind, Some(EntityKind::Class | EntityKind::PythonClass)) {
            return Some(None);
        }
        // An object, whose methods are entities of its file.
        let (file, name) = (ctx.file_of(&uuid)?, ctx.fqn_of(&uuid)?);
        // What is written for its prototype hides what others have.
        let written = ctx.modules.written_for(file, name, method);
        if written.is_some() {
            return written;
        }
        let had = self
            .made_by(uuid)
            .or_else(|| self.in_parts(file, name, steps));
        if kind != Some(&EntityKind::Function) || had.is_some_and(|had| had.is_some()) {
            return had;
        }
        // Its file does not tell all it inherits from.
        if had.is_none() && !ctx.modules.parts_of(file, name).is_empty() {
            return None;
        }
        // Else it has no method of another function (issues #246, #253). What
        // is of none may be given to it out of sight: the methods of an object
        // a helper takes and, for the function called but not for its parents,
        // the functions of the file (`Pump.run = run`).
        let is_called_on = steps == MAX_PARTS;
        let mut beside: Vec<Uuid> = ctx.modules.members_in(file, method).collect();
        beside.retain(|member| {
            (is_called_on || is_method(member, ctx))
                && owner_of(member, ctx).is_none()
                && !ctx.modules.is_held_apart(file, member, &uuid)
        });
        Some(self.only(&beside))
    }

    /// The declarations of the name called that code of the file can call.
    fn candidates(&self) -> Vec<Uuid> {
        let named = self.ctx.name_to_uuids.get(&self.intent.method);
        let named = named.map_or(&[][..], Vec::as_slice);
        let named = self.ctx.callable_from(named, self.caller.file_path);
        if self.caller.language != Language::Cpp {
            return named.into_owned();
        }
        // `Motor::start` is defined where `eng::Motor::start` is declared.
        let is_declared = |uuid: &&Uuid| !cpp::is_defined_without_namespace(uuid, &named, self.ctx);
        named.iter().filter(is_declared).copied().collect()
    }

    /// Whether the standard library of the language has a method of the name
    /// called.
    fn is_standard(&self) -> bool {
        let file = self.caller.file_path;
        let method = &self.intent.method;
        is_standard(method, LanguageFamily::of_file(file))
            || (file.ends_with(".m") || file.ends_with(".mm")) && is_of_foundation(method)
    }

    fn overload(&self, uuid: Uuid) -> Uuid {
        disambiguate_overload(uuid, self.intent, self.ctx)
    }

    /// The method the type `class` has, its own or an inherited one.
    fn member_of(&self, class: SeenType<'_>) -> Option<Uuid> {
        if self.caller.language == Language::Cpp {
            return cpp::member_of_type(class.fqn, self.intent, self.caller, self.ctx);
        }
        resolve_in_type_hierarchy(class, self.intent, self.ctx)
    }

    /// The method the type `class` has, or a function extending it: one taking
    /// the arguments of the call where no method does.
    fn member_or_extension(&self, class: SeenType<'_>) -> Option<Uuid> {
        let member = self.member_of(class);
        if member.is_some_and(|uuid| self.has_arity(&uuid)) {
            return member;
        }
        let extension = self.extension(Some(class));
        extension
            .filter(|uuid| member.is_none() || self.has_arity(uuid))
            .or(member)
    }

    /// Whether the arity `uuid` declares, if it does, is that of the call.
    fn has_arity(&self, uuid: &Uuid) -> bool {
        let declared = self.ctx.uuid_to_arg_count.and_then(|all| all.get(uuid));
        match (self.intent.arg_count, declared) {
            (Some(call), Some(&declared)) => call == declared,
            _ => true,
        }
    }

    /// The one thing `uuids` declare, by the overload of the call's arity.
    fn only(&self, uuids: &[Uuid]) -> Option<Uuid> {
        if !is_single_declaration(uuids, self.ctx) {
            return None;
        }
        let nearest = self.nearest_first(uuids);
        nearest.iter().copied().find(|uuid| self.has_arity(uuid))
    }

    fn nearest_first<'u>(&self, uuids: &'u [Uuid]) -> Cow<'u, [Uuid]> {
        let uuids = Cow::Borrowed(uuids);
        self.ctx.nearest_first(uuids, self.caller.file_path)
    }

    /// The functions of the name called extending a type the receiver may be
    /// of, with that type: `None` for a receiver of a type the file does not
    /// tell. A value of a type no loaded repository declares is none of one
    /// that is.
    fn extensions(&self, receiver_type: Option<SeenType<'_>>) -> Vec<(Uuid, &'a str)> {
        let ctx = self.ctx;
        let is_declared = |name: &str| ctx.local_type_names.contains(simple_type_name(name));
        let is_extended = |extended: &str| {
            receiver_type.is_none_or(|receiver_type| {
                !is_declared(extended)
                    || is_declared(receiver_type.fqn) && is_or_extends(receiver_type, extended, ctx)
            })
        };
        self.candidates()
            .into_iter()
            .filter_map(|uuid| Some((uuid, ctx.extended_types.get(&uuid)?.as_str())))
            .filter(|(_, extended)| is_extended(extended))
            .collect()
    }

    /// The one of `extensions` the types around the call declare or inherit,
    /// or else the one the file imports by its name.
    fn extension_in_scope(&self, extensions: &[(Uuid, &str)]) -> Option<Uuid> {
        if extensions.is_empty() || self.caller.language != Language::Kotlin {
            return None;
        }
        let (caller, ctx) = (self.caller, self.ctx);
        let owners: HashSet<&str> = enclosing_types(caller, ctx)
            .flat_map(|class| type_hierarchy(class, ctx))
            .map(|class| class.fqn)
            .collect();
        let method = self.intent.method.as_str();
        let scope = ctx.import_scopes.get(caller.file_path);
        let imported = scope.and_then(|scope| imported_member(scope, method, ctx));
        let is_imported = |uuid: &Uuid| {
            imported.is_some_and(|(fqn, first)| overloads_of(fqn, first, ctx).contains(uuid))
        };
        let of = |is_of_scope: &dyn Fn(&Uuid) -> bool| {
            let found = extensions.iter().map(|(uuid, _)| *uuid);
            let found: Vec<Uuid> = found.filter(|uuid| is_of_scope(uuid)).collect();
            let nearest = self.nearest_first(&found);
            let fitting = nearest.iter().find(|uuid| self.has_arity(uuid));
            fitting.or_else(|| nearest.first()).copied()
        };
        of(&|uuid| owner_of(uuid, ctx).is_some_and(|owner| owners.contains(owner)))
            .or_else(|| of(&is_imported))
    }

    /// The function extending the type of the receiver, `None` when the file
    /// does not tell it: one named like a method most types have is called
    /// when it is in scope only.
    fn extension(&self, receiver_type: Option<SeenType<'_>>) -> Option<Uuid> {
        let mut extensions = self.extensions(receiver_type);
        if let Some(uuid) = self.extension_in_scope(&extensions) {
            return Some(uuid);
        }
        extensions
            .retain(|(uuid, _)| visible_from_jvm_caller(uuid, self.caller.file_path, self.ctx));
        let receiver_type = receiver_type.map(|class| simple_type_name(class.fqn));
        let of_type: Vec<Uuid> = extensions
            .iter()
            .filter(|(_, extended)| Some(*extended) == receiver_type)
            .map(|(uuid, _)| *uuid)
            .collect();
        self.only(&of_type).or_else(|| {
            let all: Vec<Uuid> = extensions.iter().map(|(uuid, _)| *uuid).collect();
            let is_told_by_name = !self.is_standard();
            self.only(&all).filter(|_| is_told_by_name)
        })
    }

    /// The function a Kotlin file has in sight under the name called, extending a
    /// type its own code does not tell: one in scope, or the only one of the
    /// packages it sees. That of a class is of its own code alone.
    fn extension_in_sight(&self) -> Option<Uuid> {
        let extensions = self.extensions(None);
        self.extension_in_scope(&extensions).or_else(|| {
            let (file, ctx) = (self.caller.file_path, self.ctx);
            let of_package = |uuid: &Uuid| {
                ctx.kind_of(uuid) == Some(&EntityKind::KotlinFunction)
                    && visible_from_jvm_caller(uuid, file, ctx)
            };
            let extensions = extensions.into_iter().map(|(uuid, _)| uuid);
            let of_packages: Vec<Uuid> = extensions.filter(of_package).collect();
            self.only(&of_packages).filter(|_| !self.is_standard())
        })
    }

    /// The only method of the name called that an extension module of Groovy
    /// may add to the type of a library: it is static and takes the receiver
    /// first (`static String indent(String self, String prefix = ' ')`).
    fn extension_of_groovy(&self) -> Option<Uuid> {
        let given = self.intent.arg_count?;
        let takes_receiver = |uuid: &Uuid| {
            let declared = self.ctx.uuid_to_arg_count.and_then(|all| all.get(uuid));
            declared.is_some_and(|declared| *declared > given)
        };
        let named = self.candidates();
        let first = named.iter().copied().find(takes_receiver)?;
        is_single_declaration(&named, self.ctx).then_some(first)
    }

    /// `this.m()`: a method of the class around the call or of one of its
    /// supertypes.
    fn on_this(&self) -> Option<Uuid> {
        let (caller, ctx) = (self.caller, self.ctx);
        if caller.language == Language::Cpp
            && let Some(member) = cpp::member_of_own_class(self.intent, caller, ctx)
        {
            return member;
        }
        // `function Pump() { this.start(); }`
        let constructor = || {
            let is_constructor = caller.enclosing_class.is_none();
            is_constructor.then(|| class_in(caller.file_path, caller.fqn, caller.line, ctx))?
        };
        let class = own_class(caller, ctx).or_else(|| {
            let is_javascript = caller.language == Language::JavaScript;
            is_javascript.then(constructor)?
        });
        let own = match class {
            Some(class) => class_member(class, &self.intent.method, caller.file_path, ctx)
                .map(|uuid| self.overload(uuid)),
            None => resolve_implicit_this_call(self.intent, caller, ctx),
        };
        if own.is_some() || self.is_access {
            return own;
        }
        let own_type = caller.enclosing_class_fqn.or(caller.enclosing_class);
        let own_type = own_type.map(|class| caller.sees(class));
        match caller.language {
            Language::Java | Language::CSharp => self.extension(own_type),
            // `this` may also be what a lambda is called on.
            Language::Kotlin => self
                .extension(own_type)
                .or_else(|| self.extension_in_scope(&self.extensions(None))),
            // One a superclass outside the index declares, or an attribute.
            Language::JavaScript | Language::Python
                if class.is_some_and(|class| ctx.open_classes.contains(&class)) =>
            {
                None
            }
            _ => {
                let methods = self.methods();
                // One of the object around the call, which has no name.
                let of_object = || self.only_of_file(&methods);
                let is_of_class = caller.enclosing_class.is_some();
                let of_object = (!is_of_class).then(of_object).flatten();
                of_object.or_else(|| self.by_name(&methods))
            }
        }
    }

    /// A call on a type or on a value of the languages whose FQNs hold the
    /// package or the namespace, or that have none.
    fn on_type(&self) -> Option<Uuid> {
        let (caller, ctx) = (self.caller, self.ctx);
        let path = unmarked(self.receiver);
        if let Some((called, _)) = path.split_once("()") {
            return self.on_result(&path, called);
        }
        // A function or a type written with its package.
        let exact = format!("{path}.{}", self.intent.method);
        if path.contains('.')
            && type_of_fqn(&path, caller.file_path, ctx).is_none()
            && let Some(uuid) = ctx.declared_as(&exact, caller.file_path).next()
            && ctx.is_callable_from(&uuid, caller.file_path)
        {
            return Some(self.overload(uuid));
        }
        let of_library = match named_type(&path, caller, ctx) {
            Some(NamedType::Indexed(class)) => return self.member_or_extension(class),
            Some(NamedType::MemberOf { owner, members }) => {
                let is_instance = matches!(members.as_slice(), [read] if
                    INSTANCES.contains(&read.as_str()) || is_instance_of(owner, read, ctx));
                let member = self.member_of(owner).filter(|_| is_instance);
                return member.or_else(|| self.on_value());
            }
            Some(NamedType::External) if names_type(&path) => {
                return self.extension(Some(caller.sees(&path)));
            }
            // `request.user`, of a `request` of a library.
            Some(NamedType::External) => {
                return match self.named_after_type() {
                    NamedAfter::Type(member) => member,
                    NamedAfter::Nothing => self.extension(None),
                };
            }
            None if path.len() == self.receiver.len() && !names_type(&path) => {
                return self.on_value();
            }
            None => {
                if let Some(uuid) = self.member_of(caller.sees(&path)) {
                    return Some(uuid);
                }
                !self.is_declared(&path)
            }
        };
        if of_library {
            self.extension(None)
        } else {
            self.on_value()
        }
    }

    /// A call on what `path`, starting with a call to `called`, gives.
    fn on_result(&self, path: &str, called: &str) -> Option<Uuid> {
        let (caller, ctx) = (self.caller, self.ctx);
        let (owner, function) = match called.rfind(['.', ':']) {
            Some(end) => (called[..end].trim_end_matches(':'), &called[end + 1..]),
            None => ("", called),
        };
        let is_only_call = path.len() == called.len() + 2;
        let is_instance = is_only_call && INSTANCES.contains(&format!("{function}()").as_str());
        if caller.language == Language::Cpp && is_only_call {
            // `Repo().save()`, `Repo::instance().save()`
            let class = if is_instance { owner } else { called };
            return match named_type(class, caller, ctx) {
                Some(NamedType::Indexed(class)) => self.member_of(class),
                _ => self.on_value(),
            };
        }
        match named_type(owner, caller, ctx) {
            Some(NamedType::Indexed(class)) if is_instance => {
                self.member_of(class).or_else(|| self.on_value())
            }
            // What a value of the platform gives is another one, as far as
            // the name it is read from tells.
            Some(NamedType::External) => self.extension(None),
            _ => self.on_value(),
        }
    }

    /// Whether some name of `path` is one a loaded repository declares: a type
    /// of the platform has none (issue #32).
    fn is_declared(&self, path: &str) -> bool {
        let path = path.split('<').next().unwrap_or(path);
        path.split(['.', ':'])
            .any(|name| self.ctx.name_to_uuids.contains_key(name.trim()))
    }

    /// A call in a JavaScript, TypeScript or Python file: its imports tell
    /// what the receiver starts with.
    fn in_module(&self, scope: &ImportScope) -> Option<Uuid> {
        let (caller, ctx) = (self.caller, self.ctx);
        let is_global = self.receiver.starts_with('<');
        let path = unmarked(self.receiver);
        let (read, is_result) = match path.split_once("()") {
            Some((called, _)) => (called, true),
            None => (path.as_str(), false),
        };
        let Followed { denoted, rest } = ctx.modules.denoted(read, caller, scope, Used::AsType);
        match denoted {
            Denoted::Foreign => self.of_dependency(),
            // What the platform or a script loaded beside this one declares.
            Denoted::Undeclared if is_global || names_type(read.split('.').next()?) => {
                if !scope.module_sources.is_empty() {
                    return None;
                }
                match ctx.modules.global(read.split('.').next()?) {
                    Some(uuid) if rest.is_empty() && !is_result => self.on_declared(uuid),
                    Some(_) => self.on_value(),
                    None if is_result => None,
                    // A function of a namespace.
                    None => ctx
                        .modules
                        .global(&format!("{read}.{}", self.intent.method))
                        .map(|uuid| self.overload(uuid)),
                }
            }
            Denoted::Declared(uuid) if is_result && rest.is_empty() && path.ends_with(')') => {
                self.made_by(uuid).unwrap_or_else(|| self.on_value())
            }
            _ if is_result => self.on_value(),
            Denoted::Declared(uuid) if rest.is_empty() => self.on_declared(uuid),
            Denoted::Declared(uuid) => {
                let nested = nested_class(uuid, &rest, ctx);
                let is_instance = matches!(rest.as_slice(), [name] if INSTANCES.contains(name));
                match nested.or_else(|| is_instance.then_some(uuid)) {
                    Some(class) => self.on_declared(class),
                    // `api.net.open()`, of `const api = { net: { open() {} } }`
                    None => self.made_by(uuid).unwrap_or_else(|| self.on_value()),
                }
            }
            Denoted::Module(modules) => self.in_modules(&modules),
            // A variable of a module: those of Python are no entities.
            Denoted::Missing(modules) => self
                .only(&self.declared_in(&modules))
                .or_else(|| self.on_value()),
            Denoted::Unknown | Denoted::Undeclared => self.on_value(),
        }
    }

    /// What the function `maker` calls, `open()`, returns under the name
    /// called, or the object on the lines `{3-9}` of the file has.
    fn of_maker(&self, maker: &str) -> Option<Uuid> {
        let (caller, ctx) = (self.caller, self.ctx);
        let scope = ctx.import_scopes.get(caller.file_path);
        let none = Arc::default();
        let scope = scope.unwrap_or(&none);
        if let Some((lines, name)) = object_written(maker) {
            let method = &self.intent.method;
            let written = ctx.modules.declared_on(caller.file_path, lines, method);
            return self.only(&written).or_else(|| {
                let named = ctx.modules.denoted(name, caller, scope, Used::AsType);
                match named.denoted {
                    Denoted::Declared(uuid) if named.rest.is_empty() => {
                        self.had_by(uuid, MAX_PARTS).flatten()
                    }
                    _ => None,
                }
            });
        }
        let function = maker.strip_suffix("()")?;
        let Followed { denoted, rest } = ctx.modules.denoted(function, caller, scope, Used::Called);
        match denoted {
            Denoted::Declared(uuid) if rest.is_empty() => self.made_by(uuid).flatten(),
            _ => None,
        }
    }

    /// The method, or the function, of the object `maker` returns or is, if
    /// that object has one: none for one of a library.
    fn made_by(&self, maker: Uuid) -> Option<Option<Uuid>> {
        let (modules, method) = (self.ctx.modules, &self.intent.method);
        let file = self.ctx.file_of(&maker)?;
        let returned = |maker: &Uuid| modules.wrapped_by(file, self.ctx.fqn_of(maker)?);
        std::iter::successors(Some(maker), returned)
            .take(MAX_WRAPPERS)
            .find_map(|maker| {
                // Of an object with a function by its name, and of another with
                // one written there, the first is worth telling.
                let renamed = self.ctx.fqn_of(&maker);
                let renamed = renamed.and_then(|fqn| modules.renamed_in(&maker, fqn, file, method));
                let declared = || self.only(&modules.declared_by(&maker, file, method));
                match renamed {
                    Some(Some(uuid)) => Some(Some(uuid)),
                    renamed => declared().map(Some).or(renamed),
                }
            })
    }

    /// The function or the method called that the files of `modules` declare.
    fn declared_in(&self, modules: &[Module]) -> Vec<Uuid> {
        self.ctx
            .modules
            .members_in_modules(modules, &self.intent.method)
    }

    /// `db.open()`, with `db` one of `modules`: a function of the module, or
    /// a method of what it exports by default.
    fn in_modules(&self, modules: &[Module]) -> Option<Uuid> {
        let index = self.ctx.modules;
        let method = &self.intent.method;
        let used = if self.is_access {
            Used::Read
        } else {
            Used::Called
        };
        if let Some(uuid) = index.exported(modules, method, used) {
            return Some(self.overload(uuid));
        }
        index
            .default_export(modules, method, Used::AsType)
            .and_then(|class| class_member(class, method, self.caller.file_path, self.ctx))
            .map(|uuid| self.overload(uuid))
            .or_else(|| self.only(&self.declared_in(modules)))
    }

    /// A call on what a file declares as `uuid`: a class, or a value.
    fn on_declared(&self, uuid: Uuid) -> Option<Uuid> {
        if let Some(own) = self.had_by(uuid, MAX_PARTS) {
            return own.or_else(|| self.described_apart(uuid));
        }
        // A function of Python has what it is decorated with gives it, seldom
        // what is declared beside it: `@render.register`. One with the name of
        // a class stands for what it gives: `Grid(rows).rank`.
        let is_function = matches!(
            self.ctx.kind_of(&uuid),
            Some(EntityKind::PythonFunction | EntityKind::PythonMethod)
        );
        if is_function && self.is_access && !names_type(self.receiver) {
            return None;
        }
        let modules = self.ctx.modules;
        let file = self.ctx.file_of(&uuid)?;
        let beside: Vec<Uuid> = modules.members_in(file, &self.intent.method).collect();
        // An instance of a class beside it.
        self.only(&beside)
            .filter(|target| !self.is_caller(target))
            .or_else(|| self.on_value())
    }

    /// The member that the declaration file (`index.d.ts`) describing the
    /// function `uuid` of a JavaScript one gives it, its static ones included.
    fn described_apart(&self, uuid: Uuid) -> Option<Uuid> {
        let (caller, ctx) = (self.caller, self.ctx);
        let is_function = ctx.kind_of(&uuid) == Some(&EntityKind::Function);
        let name = ctx.fqn_of(&uuid).filter(|_| is_function)?;
        let class = ctx.modules.ambient(name)?;
        class_member(class, &self.intent.method, caller.file_path, ctx)
            .map(|uuid| self.overload(uuid))
    }

    /// The method or the function of a library, which a loaded repository may
    /// declare.
    fn of_dependency(&self) -> Option<Uuid> {
        let mut candidates = self.candidates();
        candidates.retain(|uuid| self.ctx.is_of_library(uuid, self.caller.file_path));
        self.only(&candidates)
    }

    /// The candidates a value may have as methods.
    fn methods(&self) -> Vec<Uuid> {
        let mut methods = self.candidates();
        methods.retain(|uuid| is_method(uuid, self.ctx) && self.may_hold(uuid));
        methods
    }

    /// Whether a value of the file may be the object `method` is a function
    /// of. That of a class goes from file to file, but the object written for
    /// one place, a mock or the options of a call, is seldom that of another:
    /// it is when the file imports the one writing it.
    fn may_hold(&self, method: &Uuid) -> bool {
        let (caller, ctx) = (self.caller, self.ctx);
        if caller.language != Language::JavaScript {
            return true;
        }
        let file = ctx.file_of(method).unwrap_or(caller.file_path);
        let is_of_class = || {
            let owner = owner_of(method, ctx).and_then(|fqn| class_in(file, fqn, 0, ctx));
            owner.is_some_and(|owner| ctx.kind_of(&owner).is_some_and(EntityKind::is_type_like))
        };
        let is_imported = || {
            let scope = ctx.import_scopes.get(caller.file_path);
            scope.is_some_and(|scope| ctx.modules.imports(caller.file_path, scope, file))
        };
        file == caller.file_path || is_of_class() || is_imported()
    }

    /// A call on a value whose type its file does not tell.
    fn on_value(&self) -> Option<Uuid> {
        let imports_extensions = self.caller.language == Language::Kotlin && !self.is_access;
        if !self.receiver.ends_with("()") {
            match self.named_after_type() {
                // The name of a value is a hint, and what a file imports more.
                NamedAfter::Type(None) if imports_extensions => return self.extension_in_sight(),
                NamedAfter::Type(member) => return member,
                NamedAfter::Nothing => {}
            }
        }
        if self.is_access {
            return None;
        }
        self.extension_in_scope(&self.extensions(None)).or_else(|| {
            let methods = self.methods();
            self.beside(&methods).or_else(|| self.by_name(&methods))
        })
    }

    /// The receiver by the names it is made of, for what these alone tell.
    fn receiver_as_declared(&self) -> String {
        self.caller
            .as_declared(&unmarked(self.receiver))
            .to_string()
    }

    /// The method of the type a value is named after: `userService` of
    /// `UserService`.
    fn named_after_type(&self) -> NamedAfter {
        let (caller, ctx) = (self.caller, self.ctx);
        let receiver = self.receiver_as_declared();
        let (name, capitalized) = receiver_type_names(&receiver);
        if caller.language == Language::Cpp {
            return NamedAfter::of(cpp::member_named_after(name, self.intent, caller, ctx));
        }
        // `_client`, `user_repo`
        let capitalized = match name.trim_start_matches('_') {
            "" => return NamedAfter::Nothing,
            words if words.contains('_') || words != name => snake_to_camel(words),
            _ => capitalized,
        };
        if matches!(caller.language, Language::JavaScript | Language::Python) {
            let scope = ctx.import_scopes.get(caller.file_path);
            let none = Arc::default();
            let scope = scope.unwrap_or(&none);
            let named = ctx
                .modules
                .denoted(&capitalized, caller, scope, Used::AsType);
            if let Denoted::Declared(class) = named.denoted
                && ctx.kind_of(&class).is_some_and(EntityKind::is_type_like)
            {
                let member = class_member(class, &self.intent.method, caller.file_path, ctx);
                return NamedAfter::of(member.map(|uuid| self.overload(uuid)));
            }
            return NamedAfter::of(self.member_of_only(&capitalized));
        }
        // One the file imports, or of its package: the scan by name below
        // would mix in same-named types of other packages.
        let scope = ctx.import_scopes.get(caller.file_path);
        let is_imported = scope.is_some_and(|scope| scope.imported(&capitalized).is_some());
        match named_type(&capitalized, caller, ctx) {
            Some(NamedType::Indexed(class)) => {
                let member = self.member_or_extension(class);
                return NamedAfter::Type(member);
            }
            Some(NamedType::External) if is_imported => return NamedAfter::Type(None),
            _ => {}
        }
        // A dotted receiver names its type by more than its last segment
        // (`models.Outer.Mid`): the longest suffix declaring the method wins,
        // where the last segment alone (`Mid`) also matches a homonym nested
        // in another type (`Other.Mid`, issue #132).
        let member = receiver_type_paths(&receiver)
            .chain([name, capitalized.as_str()])
            .find_map(|path| self.member_of(caller.sees(path)));
        NamedAfter::of(member)
    }

    /// The method the only class named `name` of the repository has.
    fn member_of_only(&self, name: &str) -> Option<Uuid> {
        let ctx = self.ctx;
        let named = ctx.name_to_uuids.get(name)?.iter();
        let mut types =
            named.filter(|uuid| ctx.kind_of(uuid).is_some_and(EntityKind::is_type_like));
        let class = types.next().filter(|_| types.next().is_none())?;
        if ctx.file_of(class).is_none() {
            return self.member_of(self.caller.sees(name));
        }
        class_member(*class, &self.intent.method, self.caller.file_path, ctx)
            .map(|uuid| self.overload(uuid))
    }

    /// Whether `uuid` is the caller itself: a method often calls the one of
    /// its name on what it wraps.
    fn is_caller(&self, uuid: &Uuid) -> bool {
        self.ctx.fqn_of(uuid) == Some(self.caller.fqn)
            && self.ctx.file_of(uuid) == Some(self.caller.file_path)
    }

    /// Whether `uuid` belongs to the class around the call.
    fn is_of_caller_class(&self, uuid: &Uuid) -> bool {
        let class = self.caller.enclosing_class_fqn;
        let class = class.or(self.caller.enclosing_class);
        class.is_some() && owner_of(uuid, self.ctx) == class
    }

    /// The one method, of `methods`, that the types of the file other than the
    /// one around the call declare.
    fn only_of_file(&self, methods: &[Uuid]) -> Option<Uuid> {
        let is_of_file = |uuid: &Uuid| self.ctx.file_of(uuid) == Some(self.caller.file_path);
        let mut others = self.fitting(methods);
        others.retain(is_of_file);
        self.only(&others)
    }

    /// That method, when a value of the file is likely of the type declaring
    /// it. It tells little where most values have no type written and many
    /// types have a method of that name, and nothing of what a call gives.
    fn beside(&self, methods: &[Uuid]) -> Option<Uuid> {
        let (caller, ctx) = (self.caller, self.ctx);
        if self.is_standard() {
            return None;
        }
        let found = self.only_of_file(methods)?;
        let is_result = self.receiver != UNKNOWN_RECEIVER && self.receiver.ends_with("()");
        let writes_types = !matches!(caller.language, Language::JavaScript | Language::Python);
        let of = |uuid| (ctx.file_of(uuid), owner_of(uuid, ctx));
        let is_told = if is_result {
            ctx.extended_types.contains_key(&found)
        } else {
            writes_types || methods.iter().map(of).collect::<HashSet<_>>().len() <= MAX_HOMONYMS
        };
        is_told.then_some(found)
    }

    /// Those of `methods` another type than the one around the call declares,
    /// taking its arguments.
    fn fitting(&self, methods: &[Uuid]) -> Vec<Uuid> {
        let methods = methods.iter().copied();
        methods
            .filter(|uuid| !self.is_of_caller_class(uuid) && !self.is_shadowed(uuid))
            .filter(|uuid| self.has_arity(uuid))
            .collect()
    }

    /// Whether `uuid` is a method of a dependency whose type the repository
    /// declares too, under the name the receiver has.
    fn is_shadowed(&self, uuid: &Uuid) -> bool {
        let receiver = self.receiver_as_declared();
        let (class, capitalized) = receiver_type_names(&receiver);
        self.ctx.is_shadowed_dependency(uuid, class)
            || self.ctx.is_shadowed_dependency(uuid, &capitalized)
    }

    /// The one of `methods` a value of an unknown type has: the one whose scope
    /// the receiver names, or the only one of its name.
    fn by_name(&self, methods: &[Uuid]) -> Option<Uuid> {
        let ctx = self.ctx;
        let receiver = self.receiver_as_declared();
        let others = self.fitting(methods);
        let is_result = receiver.contains("()");
        if !is_result && let Some(uuid) = disambiguate_by_receiver_chain(&others, &receiver, ctx) {
            return Some(uuid);
        }
        // Declared once: a dependency's method a type of the repository hides
        // tells that the one left is of another type.
        let is_shadowed = methods.iter().any(|uuid| self.is_shadowed(uuid));
        if is_shadowed || self.is_standard() {
            return None;
        }
        // The types of most members are in a header.
        let overridden = || {
            let is_cpp = self.caller.language == Language::Cpp;
            is_cpp
                .then(|| self.only(&cpp::overridden_by_all(methods, ctx)))
                .flatten()
        };
        self.only(methods).or_else(overridden).filter(|uuid| {
            !self.is_caller(uuid)
                && (is_result || visible_from_jvm_caller(uuid, self.caller.file_path, ctx))
        })
    }
}

/// What the name of a value tells of its type.
enum NamedAfter {
    /// It is that of a type, which has this method or none.
    Type(Option<Uuid>),
    Nothing,
}

impl NamedAfter {
    fn of(member: Option<Uuid>) -> Self {
        match member {
            Some(uuid) => Self::Type(Some(uuid)),
            None => Self::Nothing,
        }
    }
}
