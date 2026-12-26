//! What a JavaScript or TypeScript file takes from other modules, for the
//! resolver: the scope of its imports, and an entity for each name it exports
//! without declaring it.

use std::collections::HashSet;

use crate::models::{EntityKind, ImportScope, ParsedEntity};
use crate::pipeline::parser::languages::javascript::{ModuleName, ModuleNames};

/// The names a module imports, the modules they come from, and what each is
/// there when the file names it otherwise (issues #48, #140, #149).
pub(super) fn import_scope(names: &ModuleNames) -> ImportScope {
    let mut module_sources: Vec<(String, String)> = Vec::new();
    let mut imported_names: Vec<(String, String)> = Vec::new();
    for name in &names.imported {
        module_sources.push((name.local.clone(), name.module.clone()));
        if let Some(original) = name
            .original
            .as_ref()
            .filter(|name_there| **name_there != name.local)
        {
            imported_names.push((name.local.clone(), original.clone()));
        }
    }
    for bindings in [&mut module_sources, &mut imported_names] {
        bindings.sort();
        bindings.dedup();
    }
    ImportScope {
        module_sources,
        imported_names,
        ..ImportScope::default()
    }
}

/// Records on an entity of its own what each name another module declares
/// stands for: those the file exports, for the files importing them from it,
/// and in TypeScript those it imports under another name. The constant a
/// `require` declares is that entity.
pub(super) fn add_aliases(
    names: &ModuleNames,
    lang_name: &str,
    file_path: &str,
    repo_name: &str,
    entities: &mut Vec<ParsedEntity>,
) {
    let renames = |name: &ModuleName| name.original.as_ref() != Some(&name.local);
    let mut declared: HashSet<String> = HashSet::new();
    for entity in entities.iter_mut().filter(|e| e.enclosing_class.is_none()) {
        declared.insert(entity.name.clone());
        let required = names
            .imported
            .iter()
            .find(|name| entity.kind == EntityKind::Constant && name.local == entity.name);
        if let Some(name) = required {
            entity.alias_module_path = Some(name.module.clone());
            entity.original_export_name.clone_from(&name.original);
        }
    }
    let imported = names
        .imported
        .iter()
        .filter(|name| (lang_name == "typescript" && renames(name)) || names.exports(&name.local));
    for name in imported.chain(&names.reexported) {
        if !declared.insert(name.local.clone()) {
            continue;
        }
        let mut alias = ParsedEntity::new(
            &name.local,
            EntityKind::Constant,
            &name.local,
            None,
            None,
            lang_name,
            file_path,
            name.line,
            name.line,
            None,
            repo_name,
        );
        alias.alias_module_path = Some(name.module.clone());
        alias.original_export_name.clone_from(&name.original);
        entities.push(alias);
    }
}
