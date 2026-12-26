//! What a file tells of the types of what it declares, recorded on its
//! entities for the files using it: see [`crate::models::value_types`].

use std::collections::BTreeSet;
use std::ops::Range;

use super::items::{ITEMS, split_items};
use super::table::{Binding, Declarations, Expression};
use super::{DeclaredTypes, FILE, Root, THIS};
use crate::models::value_types::{OF_FILE, imports_of};
use crate::models::{EntityKind, ImportScope, ParsedEntity, UNKNOWN_RECEIVER};
use crate::pipeline::parser::lines::Lines;

/// A byte no declaration of a file but its own ones reach.
const END: usize = FILE.end - 1;

impl DeclaredTypes {
    /// Records on the `entities` of the file, whose names stand for what
    /// `scope` says, the types it tells of them. Those of what is no entity
    /// are returned: they are of the file.
    pub(crate) fn record_facts(
        &self,
        entities: &mut [ParsedEntity],
        lines: &Lines,
        scope: Option<&ImportScope>,
    ) -> Vec<String> {
        let mut of_file: BTreeSet<String> = BTreeSet::new();
        self.record_members(entities, lines, &mut of_file);
        self.record_functions(entities, lines);
        if self.dialect.globals || self.dialect.implicit_this {
            self.record_values(entities, &mut of_file);
        }
        self.record_aliases(&mut of_file);
        let mut facts: Vec<String> = of_file.into_iter().collect();
        for entity in entities.iter_mut() {
            entity.value_types.sort();
            entity.value_types.dedup();
        }
        let all: Vec<String> = entities
            .iter()
            .flat_map(|entity| entity.value_types.iter().cloned())
            .chain(facts.iter().cloned())
            .collect();
        if let Some(scope) = scope.filter(|_| !all.is_empty()) {
            facts.extend(imports_of(&all, scope));
        }
        facts
    }

    /// The type, or the expression, of the value `name` of `declarations`, one
    /// `root` makes: `None` when nothing tells more than its name.
    fn fact(
        &self,
        name: &str,
        at: usize,
        root: impl Fn(&str) -> (Root, Vec<String>),
    ) -> Option<String> {
        let (name, items) = split_items(name);
        let (root, own) = root(name);
        let mut path = vec![ITEMS.to_string(); items.len() / ITEMS.len()];
        path.extend(own);
        let value = Expression { root, path, at };
        let itself = self.itself(&value);
        let told = self.read_from(&value)?.text;
        let is_told = told != itself && !told.starts_with(['{', '=']) && told != UNKNOWN_RECEIVER;
        is_told.then_some(told)
    }

    /// The text of `value` when nothing tells of it.
    fn itself(&self, value: &Expression) -> String {
        let root = match &value.root {
            Root::Named(name) => name.clone(),
            Root::Called(name) => format!("{name}()"),
            _ => THIS.to_string(),
        };
        super::Value::read(&root, &value.path).text
    }

    /// `log=Logger`, `getUsage()=Usage` on the classes.
    fn record_members(
        &self,
        entities: &mut [ParsedEntity],
        lines: &Lines,
        of_file: &mut BTreeSet<String>,
    ) {
        for (declarations, end) in [(&self.members, ""), (&self.methods, "()")] {
            for (body, names) in declarations.by_scope() {
                let Some(class) = self.named_classes.name_of(&body) else {
                    continue;
                };
                let facts = names.into_iter().filter_map(|name| {
                    let read =
                        |name: &str| (Root::This(THIS.to_string()), vec![format!("{name}{end}")]);
                    let told = if self.is_own_type(declarations, name, class, body.start) {
                        THIS.to_string()
                    } else {
                        self.fact(name, body.start, read)?
                    };
                    let (name, items) = split_items(name);
                    Some(format!("{name}{end}{items}={told}"))
                });
                let facts: Vec<String> = facts.collect();
                match class_on(entities, class, lines.around(&body)) {
                    Some(entity) => entity.value_types.extend(facts),
                    // `type Options = { log: Logger }`
                    None if self.dialect.globals => {
                        let facts = facts.into_iter();
                        of_file.extend(facts.map(|fact| format!("{OF_FILE}{class}.{fact}")));
                    }
                    None => {}
                }
            }
        }
    }

    /// Whether the member `name` of `class` is of a type parameter standing for
    /// the type of the object itself:
    /// `class Builder<B extends Builder<B>> { B size() }`.
    fn is_own_type(&self, declared: &Declarations, name: &str, class: &str, at: usize) -> bool {
        let Binding::Typed(written) = declared.at(name, at) else {
            return false;
        };
        match self.type_names.within(written, &(at..at + 1)) {
            Some((Binding::Typed(bound), _)) => {
                bound.rsplit('.').next() == Some(class) && written != class
            }
            _ => false,
        }
    }

    /// `()=Usage` on the functions that are no methods.
    fn record_functions(&self, entities: &mut [ParsedEntity], lines: &Lines) {
        for (scope, names) in self.functions.by_scope() {
            // Those of a class are its methods.
            if self.named_classes.has(&scope) {
                continue;
            }
            let at = if scope == FILE { END } else { scope.start };
            for name in names {
                let read = |name: &str| (Root::Called(name.to_string()), Vec::new());
                let Some(told) = self.fact(name, at, read) else {
                    continue;
                };
                let (name, items) = split_items(name);
                let (first, last) = if scope == FILE {
                    (0, usize::MAX)
                } else {
                    lines.around(&scope)
                };
                let declared = entities.iter_mut().filter(|entity| {
                    entity.name == name
                        && entity.kind.is_function_like()
                        && (first..=last).contains(&entity.start_line)
                        && (entity.enclosing_class.is_none()
                            || entity.kind == EntityKind::CppMethod)
                        && (scope != FILE || entity.scope_lines.is_none())
                });
                for entity in declared {
                    entity.value_types.push(format!("(){items}={told}"));
                }
            }
        }
    }

    /// `=Logger` on the constants of the file, and `::db=Database` for the
    /// variables that are no entities.
    fn record_values(&self, entities: &mut [ParsedEntity], of_file: &mut BTreeSet<String>) {
        let names = self.names.by_scope().into_iter();
        let of_file_itself = names.filter(|(scope, _)| *scope == FILE);
        for name in of_file_itself.flat_map(|(_, names)| names) {
            let (variable, items) = split_items(name);
            if !self.is_variable(variable, END) {
                continue;
            }
            let read = |name: &str| (Root::Named(name.to_string()), Vec::new());
            let Some(told) = self.fact(name, END, read) else {
                continue;
            };
            let mut declared = entities.iter_mut().filter(|entity| {
                entity.name == variable
                    && entity.kind.is_value()
                    && entity.enclosing_class.is_none()
                    && entity.scope_lines.is_none()
            });
            match declared.next() {
                Some(entity) => entity.value_types.push(format!("{items}={told}")),
                None if self.dialect.globals => {
                    of_file.insert(format!("{OF_FILE}{variable}{items}={told}"));
                }
                None => {}
            }
        }
    }

    /// `::eng::Engine=Motor`, the other names of the types.
    fn record_aliases(&self, of_file: &mut BTreeSet<String>) {
        if !self.dialect.member_aliases && !self.dialect.makers {
            return;
        }
        for (scope, names) in self.type_names.by_scope() {
            let (at, around) = if scope == FILE {
                (END, String::new())
            } else if let Some(path) = self.path_of(&scope) {
                (scope.start, format!("{path}::"))
            } else {
                continue;
            };
            for name in names {
                let (alias, items) = split_items(name);
                let told = match self.type_names.at(name, at) {
                    Binding::Typed(told) => self.type_receiver(told, at),
                    _ => None,
                };
                if let Some(told) = told.filter(|told| told.as_str() != alias) {
                    of_file.insert(format!("{OF_FILE}{around}{alias}{items}={told}"));
                }
            }
        }
    }

    /// The path of the namespace or of the class of the bytes `scope`.
    fn path_of(&self, scope: &Range<usize>) -> Option<String> {
        if let Some((_, namespace)) = self.namespaces.get(&scope.start) {
            return Some(namespace.clone());
        }
        let class = self.named_classes.name_of(scope)?;
        let path = self.named_classes.path(class, scope.start);
        let class = path.map_or(class.to_string(), |path| path.replace('.', "::"));
        let namespaces = self.namespaces.iter();
        let around = namespaces.filter(|(start, (end, _))| (**start..*end).contains(&scope.start));
        let namespace = around.max_by_key(|(start, _)| **start);
        Some(match namespace {
            Some((_, (_, namespace))) => format!("{namespace}::{class}"),
            None => class,
        })
    }
}

/// The entity of the class `name` whose body has these lines.
fn class_on<'e>(
    entities: &'e mut [ParsedEntity],
    name: &str,
    (first, last): (usize, usize),
) -> Option<&'e mut ParsedEntity> {
    entities
        .iter_mut()
        .filter(|entity| {
            // A category has the FQN of its class.
            let is_part = entity.kind == EntityKind::ObjcCategory && entity.fqn == name;
            (entity.name == name || is_part)
                && entity.kind.is_type_like()
                && entity.start_line <= first
                && entity.end_line >= last
        })
        .max_by_key(|entity| entity.start_line)
}
