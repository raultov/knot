//! What the names of a Varnish file stand for, and what it calls.

use std::borrow::Cow;
use std::cmp::Reverse;

use uuid::Uuid;

use super::calls::overloads_of;
use super::context::ResolutionContext;
use crate::models::{CallIntent, EntityKind, VMOD_RECEIVER};
use crate::pipeline::files::shared_directories;

/// The declaration of the kind `kind` that `file` means by `name`, which an ACL
/// and a subroutine may share. It may be in any file, those that `include` each
/// other being one program (issue #316).
pub(super) fn declared(
    name: &str,
    kind: &EntityKind,
    file: &str,
    ctx: &ResolutionContext<'_>,
) -> Option<Uuid> {
    let named = ctx.name_to_uuids.get(name)?.iter();
    nearest(
        named.filter(|uuid| ctx.kind_of(uuid) == Some(kind)),
        file,
        ctx,
    )
}

/// The one of `uuids` declared the nearest to `file`: a repository may hold
/// several programs, mostly one in each directory.
fn nearest<'u>(
    uuids: impl Iterator<Item = &'u Uuid>,
    file: &str,
    ctx: &ResolutionContext<'_>,
) -> Option<Uuid> {
    let nearness = |uuid: &&Uuid| {
        let declaring = ctx.file_of(uuid)?;
        Some(shared_directories(declaring, file))
    };
    uuids.min_by_key(|uuid| Reverse(nearness(uuid))).copied()
}

/// What `call`, one of `file`, is of: a subroutine (`call purge;`), or a
/// function or a method of a VMOD (`std.log("x")`), which the VMOD of its
/// receiver alone declares (issue #318).
pub(super) fn resolve_call(
    call: &CallIntent,
    file: &str,
    ctx: &ResolutionContext<'_>,
) -> Option<Uuid> {
    let called = &call.method;
    let Some(receiver) = call.receiver.as_deref() else {
        let kind = if called.starts_with("vcl_") {
            EntityKind::VclBuiltinSub
        } else {
            EntityKind::VclSubroutine
        };
        return declared(called, &kind, file, ctx);
    };
    let receiver = if receiver.starts_with(VMOD_RECEIVER) {
        Cow::Borrowed(receiver)
    } else {
        vmod_of_another_file(receiver, file, ctx)
    };
    let fqn = format!("{receiver}::{called}");
    let first = ctx.fqn_to_uuid.get(&fqn)?;
    nearest(overloads_of(&fqn, first, ctx).iter(), file, ctx)
}

/// The FQN of what `file` calls `name` without importing or making it: another
/// file of the program does, else it is the VMOD of that name.
fn vmod_of_another_file<'a>(name: &str, file: &str, ctx: &ResolutionContext<'a>) -> Cow<'a, str> {
    let told = [EntityKind::VclObjectInstance, EntityKind::VclImport]
        .iter()
        .find_map(|kind| ctx.value_types.of_value(&declared(name, kind, file, ctx)?));
    told.map_or_else(|| format!("{VMOD_RECEIVER}{name}").into(), Cow::Borrowed)
}
