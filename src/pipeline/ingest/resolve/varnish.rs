//! What the names of a Varnish file stand for.

use std::cmp::Reverse;

use uuid::Uuid;

use super::context::ResolutionContext;
use crate::models::EntityKind;
use crate::pipeline::files::shared_directories;

/// The declaration of the kind `kind` that `file` means by `name`, which an ACL
/// and a subroutine may share. It may be in any file, those that `include` each
/// other being one program (issue #316). A repository may hold several, mostly
/// one in each directory: the nearest declaration is taken.
pub(super) fn declared(
    name: &str,
    kind: &EntityKind,
    file: &str,
    ctx: &ResolutionContext<'_>,
) -> Option<Uuid> {
    let named = ctx.name_to_uuids.get(name)?.iter();
    let of_kind = named.filter(|uuid| ctx.kind_of(uuid) == Some(kind));
    let nearness = |uuid: &Uuid| {
        let declaring = ctx.file_of(uuid)?;
        Some(shared_directories(declaring, file))
    };
    of_kind.copied().min_by_key(|uuid| Reverse(nearness(uuid)))
}
