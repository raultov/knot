//! What a function declares in its body: another function, a class or a
//! constant, whose name is seen in the block declaring it alone.

use std::collections::{HashMap, HashSet};

use uuid::Uuid;

use super::calls::CallerScope;
use crate::models::ResolutionEntity;

/// The first and the last line of a block.
type Lines = (usize, usize);

/// What a block declares, by name.
type Declared = HashMap<String, Vec<(Lines, Uuid)>>;

/// A type of a file of the batch.
#[derive(Debug)]
struct Type {
    lines: Lines,
    name: String,
    fqn: String,
}

/// Those of the files of a repository.
#[derive(Debug, Default)]
pub(crate) struct LocalDeclarations {
    /// Those of each file by name, with the block of each, in declaration
    /// order.
    by_file: HashMap<String, Declared>,
    all: HashSet<Uuid>,
    /// The types of each file of the batch, by their first line.
    types: HashMap<String, Vec<Type>>,
}

impl LocalDeclarations {
    pub(super) fn add(&mut self, uuid: Uuid, name: &str, file: &str, block: Lines) {
        let of_file = self.by_file.entry(file.to_string()).or_default();
        let named = of_file.entry(name.to_string()).or_default();
        named.push((block, uuid));
        self.all.insert(uuid);
    }

    pub(super) fn add_types(&mut self, batch: &[ResolutionEntity]) {
        for entity in batch.iter().filter(|entity| entity.kind.is_type_like()) {
            let of_file = self.types.entry(entity.file_path.clone()).or_default();
            of_file.push(Type {
                lines: (entity.start_line, entity.end_line),
                name: entity.name.clone(),
                fqn: entity.fqn.clone(),
            });
        }
        for of_file in self.types.values_mut() {
            of_file.sort_by_key(|declared| declared.lines);
        }
    }

    /// The name and the FQN of the innermost type that `entity`, a function or a
    /// type, declares and the line `line` is in.
    pub(super) fn type_in(&self, entity: &ResolutionEntity, line: usize) -> Option<(&str, &str)> {
        let types = self.types.get(&entity.file_path)?;
        // One on the first line of `entity` may be around it.
        let first = types.partition_point(|declared| declared.lines.0 <= entity.start_line);
        let started = types[first..].iter();
        started
            .take_while(|declared| declared.lines.0 <= line)
            .filter(|declared| line <= declared.lines.1)
            .last()
            .map(|declared| (declared.name.as_str(), declared.fqn.as_str()))
    }

    /// Whether a function declares `uuid`.
    pub(super) fn has(&self, uuid: &Uuid) -> bool {
        self.all.contains(uuid)
    }

    /// Those named `name` that `caller` sees, the ones of the innermost block
    /// first.
    pub(super) fn seen_by(&self, caller: &CallerScope<'_>, name: &str) -> Vec<Uuid> {
        let of_file = self.by_file.get(caller.file_path);
        let named = of_file.and_then(|names| names.get(name));
        let mut seen: Vec<&(Lines, Uuid)> = named
            .into_iter()
            .flatten()
            .filter(|((first, last), _)| (*first..=*last).contains(&caller.line))
            .collect();
        seen.sort_by_key(|((first, last), _)| last - first);
        seen.into_iter().map(|(_, uuid)| *uuid).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_function_sees_what_the_blocks_around_it_declare() {
        let mut locals = LocalDeclarations::default();
        let mut declare = |name: &str, block: Lines| {
            let uuid = Uuid::new_v4();
            locals.add(uuid, name, "app.ts", block);
            uuid
        };
        let helper = declare("helper", (1, 20));
        let inner = declare("helper", (4, 6));
        let other = declare("helper", (30, 40));
        let class = declare("Local", (1, 20));
        for (line, name, expected) in [
            (3, "helper", vec![helper]),
            (5, "helper", vec![inner, helper]),
            (20, "helper", vec![helper]),
            (21, "helper", vec![]),
            (30, "helper", vec![other]),
            (5, "Local", vec![class]),
            (5, "run", vec![]),
        ] {
            let mut caller = CallerScope::of_file("app.ts", "run");
            caller.line = line;
            assert_eq!(locals.seen_by(&caller, name), expected, "{line} {name}");
        }
        let elsewhere = CallerScope::of_file("other.ts", "run");
        assert!(locals.seen_by(&elsewhere, "helper").is_empty());
        assert!(locals.has(&class) && !locals.has(&Uuid::new_v4()));
    }
}
