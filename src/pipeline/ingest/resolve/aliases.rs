use std::collections::{HashMap, HashSet};
use tracing::warn;
use uuid::Uuid;

use super::module_paths::relative_module_files;
use crate::db::graph::StoredEntity;
use crate::models::{EntityKind, ResolutionEntity};
use crate::pipeline::parser::languages::typescript::DEFAULT_EXPORT;

/// What an alias is followed by: an entity of the batch, or one the graph
/// holds for a file outside it, so that a file re-indexed alone has its
/// aliases followed as a `--clean` run follows them (issue #204).
#[derive(Clone, Copy)]
struct Exported<'a> {
    uuid: Uuid,
    name: &'a str,
    file_path: &'a str,
    default_export: Option<&'a str>,
    alias_module_path: Option<&'a str>,
    original_export_name: Option<&'a str>,
    /// Whether it is a member of a class or of an object, which a module does
    /// not export.
    is_member: bool,
}

impl<'a> Exported<'a> {
    fn of_batch(entity: &'a ResolutionEntity) -> Self {
        Self {
            uuid: entity.uuid,
            name: &entity.name,
            file_path: &entity.file_path,
            default_export: entity.default_export.as_deref(),
            alias_module_path: entity.alias_module_path.as_deref(),
            original_export_name: entity.original_export_name.as_deref(),
            is_member: entity.enclosing_class.is_some() || entity.kind == EntityKind::Method,
        }
    }

    fn of_graph(uuid: Uuid, entity: &'a StoredEntity) -> Self {
        Self {
            uuid,
            name: &entity.name,
            file_path: &entity.file_path,
            default_export: entity.default_export.as_deref(),
            alias_module_path: entity.alias_module_path.as_deref(),
            original_export_name: entity.original_export_name.as_deref(),
            is_member: entity.is_member,
        }
    }
}

/// What each file may export, in declaration order.
type FileEntities<'a> = HashMap<&'a str, Vec<Exported<'a>>>;

fn index_file_entities<'a>(entities: &[Exported<'a>]) -> FileEntities<'a> {
    let mut file_entities = FileEntities::new();
    for entity in entities {
        let exportable = file_entities.entry(entity.file_path).or_default();
        if !entity.is_member {
            exportable.push(*entity);
        }
    }
    file_entities
}

fn build_file_defaults<'a>(
    entities: &[Exported<'a>],
    file_entities: &FileEntities<'a>,
) -> HashMap<&'a str, Uuid> {
    let mut file_defaults: HashMap<&'a str, Uuid> = HashMap::new();
    for e in entities {
        if let Some(default_name) = e.default_export
            && let Some(ents) = file_entities.get(e.file_path)
            && let Some(target) = ents.iter().find(|en| en.name == default_name)
        {
            file_defaults.insert(e.file_path, target.uuid);
        }
    }
    file_defaults
}

fn resolve_entity_aliases<'a>(
    entities: &[Exported<'a>],
    file_entities: &FileEntities<'a>,
    file_defaults: &HashMap<&'a str, Uuid>,
) -> HashMap<Uuid, Uuid> {
    let mut alias_map: HashMap<Uuid, Uuid> = HashMap::new();
    for entity in entities {
        if let Some(module_path) = entity.alias_module_path
            && !module_path.is_empty()
            && let Some(target_file) =
                resolve_module_path(entity.file_path, module_path, file_entities)
            && let Some(target_entities) = file_entities.get(target_file.as_str())
        {
            let named = |name: &str| target_entities.iter().find(|e| e.name == name);
            let by_name =
                || named(entity.name).or_else(|| entity.original_export_name.and_then(named));
            let by_default = || {
                let default_uuid = file_defaults.get(target_file.as_str())?;
                target_entities.iter().find(|e| e.uuid == *default_uuid)
            };
            // A default import names what the module exports by default,
            // whatever else it declares under the local name.
            let target = if entity.original_export_name == Some(DEFAULT_EXPORT) {
                by_default().or_else(by_name)
            } else {
                by_name().or_else(by_default)
            };
            if let Some(t) = target {
                if entity.uuid == t.uuid {
                    warn!(
                        "Skipping self-referential alias for entity {} in {}",
                        entity.name, entity.file_path
                    );
                } else {
                    alias_map.insert(entity.uuid, t.uuid);
                }
            }
        }
    }
    alias_map
}

fn chain_terminal(
    alias_map: &mut HashMap<Uuid, Uuid>,
    current: Uuid,
    visited_order: &[Uuid],
    cycle_detected: bool,
) {
    let terminal = if cycle_detected {
        let back_edge_target = alias_map.get(&current).copied().unwrap_or(current);
        let cycle_start_idx = visited_order
            .iter()
            .position(|u| *u == back_edge_target)
            .unwrap_or(0);
        let representative = visited_order[cycle_start_idx..]
            .iter()
            .min()
            .copied()
            .unwrap_or(current);
        warn!(
            "Alias cycle detected involving {} entities; collapsing to representative {}",
            visited_order.len() - cycle_start_idx,
            representative
        );
        representative
    } else {
        current
    };
    // Path-compress the whole walk — the tail that leads into a collapsed
    // cycle included — so every node points straight at its component's
    // canonical target. Rewriting only the cycle (as this used to do) left
    // tail nodes on their original edge, so the collapsed map ended up in a
    // different shape depending on which key `collapse_alias_cycles` happened
    // to visit first (`HashMap` iteration order is randomized per process).
    //
    // The terminal keeps no entry of its own: a chain end already has none,
    // and a cycle representative is removed below because it *is* the target.
    for &member in visited_order {
        if member != terminal {
            alias_map.insert(member, terminal);
        }
    }
    alias_map.remove(&terminal);
}

fn collapse_alias_cycles(alias_map: &mut HashMap<Uuid, Uuid>) {
    // Keys are deliberately iterated in `HashMap` order rather than sorted:
    // the collapsed map must be independent of iteration order, and
    // `test_alias_map_tail_into_cycle_is_order_independent` relies on
    // `RandomState` reshuffling that order to prove it.
    let keys: Vec<Uuid> = alias_map.keys().copied().collect();
    for key in keys {
        if !alias_map.contains_key(&key) {
            continue;
        }
        let mut current = key;
        let mut visited_order: Vec<Uuid> = vec![current];
        let mut visited_set: HashSet<Uuid> = HashSet::from([current]);
        let mut cycle_detected = false;
        while let Some(&next) = alias_map.get(&current) {
            if visited_set.contains(&next) {
                cycle_detected = true;
                break;
            }
            visited_set.insert(next);
            visited_order.push(next);
            current = next;
        }
        chain_terminal(alias_map, current, &visited_order, cycle_detected);
    }
}

/// What the JavaScript and TypeScript modules of a repository import and
/// export under another name than the one declared.
pub(super) struct ModuleExports {
    /// The import aliases, each with what it stands for.
    pub(super) aliases: HashMap<Uuid, Uuid>,
    /// Each file, with the declaration it exports by default if known.
    pub(super) defaults: HashMap<String, Option<Uuid>>,
}

/// The [`ModuleExports`] of the repository. `stored` are its entities outside
/// the batch, and `order` the place of each in declaration order.
pub(super) fn module_exports(
    entities: &[ResolutionEntity],
    stored: &HashMap<Uuid, StoredEntity>,
    order: &HashMap<Uuid, usize>,
) -> ModuleExports {
    let batch: HashSet<Uuid> = entities.iter().map(|e| e.uuid).collect();
    let mut exported: Vec<Exported<'_>> = stored
        .iter()
        .filter(|(uuid, _)| !batch.contains(uuid))
        .map(|(uuid, entity)| Exported::of_graph(*uuid, entity))
        .chain(entities.iter().map(Exported::of_batch))
        .collect();
    exported.sort_by_key(|e| order.get(&e.uuid).copied().unwrap_or(usize::MAX));
    let file_entities = index_file_entities(&exported);
    let file_defaults = build_file_defaults(&exported, &file_entities);
    let mut aliases = resolve_entity_aliases(&exported, &file_entities, &file_defaults);
    collapse_alias_cycles(&mut aliases);
    let defaults = file_entities
        .iter()
        .map(|(&file, entities)| {
            // TypeScript's anonymous function is indexed as `default`.
            let anonymous = || entities.iter().find(|e| e.name == DEFAULT_EXPORT);
            let default = file_defaults.get(file).copied();
            (
                file.to_string(),
                default.or_else(|| anonymous().map(|e| e.uuid)),
            )
        })
        .collect();
    ModuleExports { aliases, defaults }
}

/// The indexed file `module_spec` names from `from_file`, none for a package.
fn resolve_module_path(
    from_file: &str,
    module_spec: &str,
    file_entities: &FileEntities<'_>,
) -> Option<String> {
    relative_module_files(from_file, module_spec)
        .into_iter()
        .find(|file| file_entities.contains_key(file.as_str()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::{EntityKind, ReferenceIntent, ResolutionEntity};
    use crate::pipeline::ingest::resolve::resolve_reference_intents_with_context;

    fn mock_entity_with_alias(
        name: &str,
        file: &str,
        alias_module_path: Option<&str>,
        default_export: Option<&str>,
    ) -> ResolutionEntity {
        ResolutionEntity {
            uuid: Uuid::new_v4(),
            name: name.to_string(),
            fqn: name.to_string(),
            file_path: file.to_string(),
            start_line: 1,
            kind: EntityKind::Constant,
            enclosing_class: None,
            enclosing_class_fqn: None,
            signature: None,
            reference_intents: Vec::new(),
            relationships: Vec::new(),
            alias_module_path: alias_module_path.map(|s| s.to_string()),
            original_export_name: None,
            default_export: default_export.map(|s| s.to_string()),
            is_test_context: false,
            internal_linkage: false,
            included_sources: Vec::new(),
            rust_file: Default::default(),
            import_scope: None,
        }
    }

    fn mock_entity_with_alias_and_uuid(
        name: &str,
        file: &str,
        alias_module_path: &str,
        uuid: Uuid,
    ) -> ResolutionEntity {
        ResolutionEntity {
            uuid,
            ..mock_entity_with_alias(name, file, Some(alias_module_path), None)
        }
    }

    fn build_alias_map_for_test(entities: &[ResolutionEntity]) -> HashMap<Uuid, Uuid> {
        let order = entities.iter().enumerate().map(|(i, e)| (e.uuid, i));
        module_exports(entities, &HashMap::new(), &order.collect()).aliases
    }

    #[test]
    fn test_alias_map_skips_self_loop() {
        let a = mock_entity_with_alias("A", "file_a.js", Some("./file_a"), None);
        let entities = vec![a];
        let map = build_alias_map_for_test(&entities);
        assert!(map.is_empty(), "Self-loop should be skipped; got {:?}", map);
    }

    #[test]
    fn test_alias_map_two_node_cycle_picks_min_uuid() {
        let a = {
            let e = mock_entity_with_alias("CycleX", "file_a.js", Some("./file_b"), None);
            ResolutionEntity {
                uuid: Uuid::parse_str("00000000-0000-0000-0000-000000000002").unwrap(),
                ..e
            }
        };
        let b = {
            let e = mock_entity_with_alias("CycleX", "file_b.js", Some("./file_a"), None);
            ResolutionEntity {
                uuid: Uuid::parse_str("00000000-0000-0000-0000-000000000001").unwrap(),
                ..e
            }
        };
        let uuid_a = a.uuid;
        let uuid_b = b.uuid;

        let entities = vec![a, b];
        let map = build_alias_map_for_test(&entities);

        assert!(!map.contains_key(&uuid_b));
        assert_eq!(map.get(&uuid_a), Some(&uuid_b));
    }

    #[test]
    fn test_alias_map_three_node_cycle() {
        let a = {
            let e = mock_entity_with_alias("CycleX", "f_a.js", Some("./f_b"), None);
            ResolutionEntity {
                uuid: Uuid::parse_str("00000000-0000-0000-0000-000000000003").unwrap(),
                ..e
            }
        };
        let b = {
            let e = mock_entity_with_alias("CycleX", "f_b.js", Some("./f_c"), None);
            ResolutionEntity {
                uuid: Uuid::parse_str("00000000-0000-0000-0000-000000000001").unwrap(),
                ..e
            }
        };
        let c = {
            let e = mock_entity_with_alias("CycleX", "f_c.js", Some("./f_a"), None);
            ResolutionEntity {
                uuid: Uuid::parse_str("00000000-0000-0000-0000-000000000002").unwrap(),
                ..e
            }
        };
        let uuid_a = a.uuid;
        let uuid_b = b.uuid;
        let uuid_c = c.uuid;

        let entities = vec![a, b, c];
        let map = build_alias_map_for_test(&entities);

        assert!(!map.contains_key(&uuid_b));
        assert_eq!(map.get(&uuid_a), Some(&uuid_b));
        assert_eq!(map.get(&uuid_c), Some(&uuid_b));
    }

    #[test]
    fn test_alias_map_long_chain_collapses() {
        let a = {
            let e = mock_entity_with_alias("Fwd", "fa.js", Some("./fb"), None);
            ResolutionEntity {
                uuid: Uuid::new_v4(),
                ..e
            }
        };
        let b = {
            let e = mock_entity_with_alias("Fwd", "fb.js", Some("./fc"), None);
            ResolutionEntity {
                uuid: Uuid::new_v4(),
                ..e
            }
        };
        let c = {
            let e = mock_entity_with_alias("Fwd", "fc.js", Some("./fd"), None);
            ResolutionEntity {
                uuid: Uuid::new_v4(),
                ..e
            }
        };
        let d = {
            let e = mock_entity_with_alias("Fwd", "fd.js", None, None);
            ResolutionEntity {
                uuid: Uuid::new_v4(),
                ..e
            }
        };
        let uuid_a = a.uuid;
        let uuid_b = b.uuid;
        let uuid_c = c.uuid;
        let uuid_d = d.uuid;

        let entities = vec![a, b, c, d];
        let map = build_alias_map_for_test(&entities);

        assert_eq!(map.get(&uuid_a), Some(&uuid_d));
        assert_eq!(map.get(&uuid_b), Some(&uuid_d));
        assert_eq!(map.get(&uuid_c), Some(&uuid_d));
        assert!(!map.contains_key(&uuid_d));
    }

    #[test]
    fn test_resolve_reference_intents_terminates_with_cyclic_aliases() {
        let a = {
            let mut e = mock_entity_with_alias("CycleR", "file_a.js", Some("./file_b"), None);
            e.uuid = Uuid::parse_str("00000000-0000-0000-0000-00000000000a").unwrap();
            e.reference_intents = vec![ReferenceIntent::ValueReference {
                value_name: "CycleR".to_string(),
                line: 1,
            }];
            e
        };
        let b = {
            let mut e = mock_entity_with_alias("CycleR", "file_b.js", Some("./file_a"), None);
            e.uuid = Uuid::parse_str("00000000-0000-0000-0000-00000000000b").unwrap();
            e.reference_intents = vec![ReferenceIntent::ValueReference {
                value_name: "CycleR".to_string(),
                line: 1,
            }];
            e
        };
        let uuid_a = a.uuid;
        let uuid_b = b.uuid;

        let mut entities = vec![a, b];
        let fqn_map: HashMap<String, Uuid> =
            entities.iter().map(|e| (e.fqn.clone(), e.uuid)).collect();
        let name_map: HashMap<String, Vec<Uuid>> =
            HashMap::from([("CycleR".to_string(), vec![uuid_a, uuid_b])]);

        resolve_reference_intents_with_context(&mut entities, fqn_map, name_map);

        let rep = std::cmp::min(uuid_a, uuid_b);
        for e in &entities {
            for (target, _) in &e.relationships {
                assert_eq!(*target, rep);
            }
        }
    }

    /// A tail that hangs off a cycle must be rewritten to the cycle's
    /// representative along with the cycle itself, otherwise the collapsed
    /// map depends on which key `collapse_alias_cycles` happened to visit
    /// first — and `HashMap` iteration order is randomized per process.
    ///
    /// Component under test: `T -> C3 -> C1 -> C2 -> C3`, so the cycle is
    /// `{C1, C2, C3}` with representative `C1` (the smallest UUID) and `T`
    /// is the tail pointing at `C3`.
    #[test]
    fn test_alias_map_tail_into_cycle_is_order_independent() {
        let uuid_t = Uuid::parse_str("00000000-0000-0000-0000-00000000000a").unwrap();
        let uuid_c1 = Uuid::parse_str("00000000-0000-0000-0000-00000000000b").unwrap();
        let uuid_c2 = Uuid::parse_str("00000000-0000-0000-0000-00000000000c").unwrap();
        let uuid_c3 = Uuid::parse_str("00000000-0000-0000-0000-00000000000d").unwrap();

        let expected: HashMap<Uuid, Uuid> =
            HashMap::from([(uuid_t, uuid_c1), (uuid_c2, uuid_c1), (uuid_c3, uuid_c1)]);

        // Each iteration builds fresh `HashMap`s, so `RandomState` reshuffles
        // the key order that `collapse_alias_cycles` walks.
        for _ in 0..64 {
            let entities = vec![
                mock_entity_with_alias_and_uuid("X", "t.js", "./c3", uuid_t),
                mock_entity_with_alias_and_uuid("X", "c1.js", "./c2", uuid_c1),
                mock_entity_with_alias_and_uuid("X", "c2.js", "./c3", uuid_c2),
                mock_entity_with_alias_and_uuid("X", "c3.js", "./c1", uuid_c3),
            ];
            let map = build_alias_map_for_test(&entities);
            assert_eq!(
                map, expected,
                "alias collapse must not depend on HashMap iteration order"
            );
            assert!(
                map.values().all(|target| !map.contains_key(target)),
                "collapsed aliases must be fully path-compressed: {map:?}"
            );
        }
    }

    /// Issue #204: an alias re-indexed alone stands for what a file outside
    /// the batch exports, through a third file too.
    #[test]
    fn an_alias_is_followed_outside_the_batch() {
        let motor = mock_entity_with_alias("Motor", "app.js", Some("./engine"), None);
        let shop = ResolutionEntity {
            original_export_name: Some("Engine".to_string()),
            ..mock_entity_with_alias("Shop", "app.js", Some("./index"), None)
        };
        let stored = |name: &str, file: &str| StoredEntity {
            name: name.to_string(),
            fqn: name.to_string(),
            file_path: file.to_string(),
            ..StoredEntity::default()
        };
        let engine = Uuid::new_v4();
        let outside = HashMap::from([
            (engine, stored("Engine", "engine.js")),
            (
                Uuid::new_v4(),
                StoredEntity {
                    default_export: Some("Engine".to_string()),
                    ..stored("<module>", "engine.js")
                },
            ),
            (
                Uuid::new_v4(),
                StoredEntity {
                    alias_module_path: Some("./engine".to_string()),
                    ..stored("Engine", "index.js")
                },
            ),
        ]);
        let entities = [motor, shop];
        let map = module_exports(&entities, &outside, &HashMap::new()).aliases;
        assert_eq!(map.get(&entities[0].uuid), Some(&engine));
        assert_eq!(map.get(&entities[1].uuid), Some(&engine));
    }
}
