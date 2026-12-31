//! What a Rust file writes for the resolution of the references of other
//! files ([`crate::models::RustFileFacts`]), its paths being those of
//! [`super::names`] until [`super::fqn`] anchors them.

use std::collections::{BTreeSet, HashSet};

use super::impls::SelfType;
use super::items::{Block, Item, Items};
use super::names::STD_CRATES;
use super::uses::{GLOB, UseBinding};
use crate::models::{ParsedEntity, RustFileFacts};
use crate::pipeline::parser::extractor::FileContext;
use crate::pipeline::parser::orphans::first_entity;

/// What separates a type from what a value of it is used as, in
/// [`RustFileFacts::reexports`].
pub(crate) const USED_AS: &str = "::&";

/// What starts the path of a file, in place of that of the module it is.
pub(super) const FILE_MARK: char = '@';

/// Record on the first of the `entities` of `file` what it says for others, `used_as` among it: what the values of its types are
/// used as.
pub(super) fn record_rust_facts(
    file: &FileContext<'_>,
    items: &Items,
    used_as: Vec<String>,
    entities: &mut Vec<ParsedEntity>,
) {
    let file_path = file.file_path;
    let trait_impls = trait_impls(items);
    let included_sources = included_sources(items, file_path);
    let facts = RustFileFacts {
        reexports: sorted(reexports(items, file_path).chain(used_as)),
        ffi_names: ffi_names(items),
        trait_methods: trait_methods(items),
        targets: file_modules(items),
        imported: imported(items),
    };
    // A file of `pub use` alone declares no entity.
    let says_nothing =
        trait_impls.is_empty() && included_sources.is_empty() && facts.persisted().next().is_none();
    if entities.is_empty() && says_nothing {
        return;
    }
    let first = first_entity(entities, "rust", file_path, file.repo_name);
    first.trait_impls = Some(trait_impls);
    first.included_sources = included_sources;
    first.rust_file = facts;
}

fn sorted(found: impl Iterator<Item = String>) -> Vec<String> {
    found.collect::<BTreeSet<String>>().into_iter().collect()
}

/// The trait implementations of the file, as [`ParsedEntity::trait_impls`]
/// holds them (issue #198), for the types an entity may declare. Left out:
/// one for a type parameter (`impl<T> Store for T`) or a type without a name
/// of its own (`&Disk`, `[Disk]`, `dyn Store`).
fn trait_impls(items: &Items) -> Vec<String> {
    let of_types = items.blocks.iter().filter_map(|block| {
        let SelfType::Named(self_type) = &block.self_type else {
            return None;
        };
        let implemented = block.trait_path.as_ref().filter(|_| !block.is_trait)?;
        let named = |path: &[String]| items.type_named(path, block.scope);
        Some(format!("{} for {}", named(implemented), named(self_type)))
    });
    sorted(of_types)
}

/// The names of others the file gives paths to: those of its `use`
/// declarations with a `pub`, and every one of a module with others below it
/// in their own files, which see it through `use super::*;`; its exported
/// macros, whose path is the root of the crate; and the modules read from a
/// file of another name.
fn reexports<'a>(items: &'a Items, file_path: &'a str) -> impl Iterator<Item = String> + 'a {
    let of_files = items.declared.iter().filter(|item| item.is_file_module);
    let has_files_below: HashSet<usize> =
        of_files.flat_map(|item| items.around(item.scope)).collect();
    let modules = items.scopes.iter().enumerate();
    let modules = modules.filter(|(_, scope)| scope.is_module);
    let given = modules.flat_map(move |(place, scope)| {
        let is_seen_below = has_files_below.contains(&place);
        let uses = scope.bindings.values().chain(&scope.globs);
        uses.filter(move |binding| binding.is_reexport || is_seen_below)
            .map(move |binding| {
                let name = items.member_of(place, &binding.name).join("::");
                let target = items.imported(&binding.path, place);
                format!("{name}={}", items.written_import(&target))
            })
    });
    let macros = items.macros.values().flatten();
    let exported = macros.map(|item| &items.declared[*item]).filter(|item| {
        let mut attributes = item.attributes.iter();
        attributes.any(|attribute| words(attribute).any(|word| word == "macro_export"))
    });
    let exported =
        exported.map(|item| format!("crate::{}={}", item.name, items.path_of(item).join("::")));
    let renamed = items.declared.iter().filter(|item| item.is_file_module);
    let renamed = renamed.filter_map(move |item| {
        let name = items.path_of(item).join("::");
        Some(format!(
            "{name}={FILE_MARK}{}",
            path_of_module(items, item, file_path)?
        ))
    });
    given.chain(exported).chain(renamed)
}

/// See [`RustFileFacts::trait_methods`].
fn trait_methods(items: &Items) -> Vec<String> {
    let of_trait = |block: &Block| {
        if block.is_trait {
            return Some(block.type_path.join("::"));
        }
        let named = |path: &[String]| items.type_named(path, block.scope);
        let self_type = match &block.self_type {
            SelfType::Named(path) | SelfType::Behind(path) => named(path),
            SelfType::Primitive(name) => name.clone(),
            SelfType::Parameter(_) | SelfType::Unnamed(_) => GLOB.to_string(),
        };
        let trait_name = named(block.trait_path.as_ref()?);
        Some(format!("{trait_name} for {self_type}"))
    };
    let blocks = items
        .blocks
        .iter()
        .filter(|block| !block.is_trait)
        .filter_map(|block| Some(format!("={}", of_trait(block)?)));
    let methods = items.declared.iter().filter_map(|item| {
        let block = &items.blocks[item.block.filter(|_| item.is_function)?];
        let fqn = items.written(&items.path_of(item));
        Some(format!("{fqn}={}", of_trait(block)?))
    });
    sorted(blocks.chain(methods))
}

/// See [`RustFileFacts::imported`].
fn imported(items: &Items) -> Vec<String> {
    let of_uses = items.scopes.iter().enumerate().flat_map(|(place, scope)| {
        let names = |binding: &UseBinding| {
            let source = binding.path.last().cloned();
            let name = (!binding.is_unnamed()).then(|| binding.name.clone());
            source.into_iter().chain(name)
        };
        // `use super::*;` in an inline module: the file itself.
        let brings_others = move |glob: &&UseBinding| {
            let module = items.imported(&glob.path, place);
            let of_crate = module.first().map_or("", String::as_str);
            !STD_CRATES.contains(&of_crate) && items.module_at(&module).is_none()
        };
        let globs = scope.globs.iter().filter(brings_others);
        let bindings = scope.bindings.values().chain(&scope.unnamed);
        bindings
            .flat_map(names)
            .chain(globs.map(|_| GLOB.to_string()))
    });
    // The methods of a trait the file declares are callable in it.
    let declared = items.blocks.iter().filter(|block| block.is_trait);
    sorted(of_uses.chain(declared.map(|block| block.self_type.name().to_string())))
}

/// See [`RustFileFacts::ffi_names`].
fn ffi_names(items: &Items) -> Vec<String> {
    let foreign = items
        .scopes
        .iter()
        .flat_map(|scope| scope.foreign.iter().cloned());
    let functions = items.declared.iter().filter(|item| item.is_function);
    let exported = functions.flat_map(|item| {
        let fqn = items.written(&items.path_of(item));
        let exports = exports_of(item, items).into_iter();
        exports.map(move |(language, symbol)| format!("{language} {symbol}={fqn}"))
    });
    sorted(foreign.chain(exported))
}

/// The languages the function `item` is exported to and the name each calls
/// it by: C (`#[no_mangle]`, `#[export_name = "x"]`), Python
/// (`#[pyfunction]`, the methods of a `#[pymethods]` block) and JavaScript
/// (`#[wasm_bindgen]`, `#[napi]`, on the function or on its block). See
/// [`crate::models::LanguageFamily::of_export`].
fn exports_of(item: &Item, items: &Items) -> Vec<(&'static str, String)> {
    let (own, of_block) = items.attributes_of(item);
    let has = |attributes: &[String], names: &[&str]| {
        attributes
            .iter()
            .any(|attribute| words(attribute).any(|word| names.contains(&word)))
    };
    let named = |is_exported: bool| is_exported.then(|| item.name.clone());
    let bindings = ["wasm_bindgen", "napi"];
    let renamed = attribute_value_of(item, "export_name");
    [
        ("c", renamed.or_else(|| named(has(own, &["no_mangle"])))),
        (
            "python",
            named(has(own, &["pyfunction"]) || has(of_block, &["pymethods"])),
        ),
        (
            "javascript",
            named(has(own, &bindings) || has(of_block, &bindings)),
        ),
    ]
    .into_iter()
    .filter_map(|(language, symbol)| Some((language, symbol?)))
    .collect()
}

/// The identifiers of `text`.
fn words(text: &str) -> impl Iterator<Item = &str> {
    text.split(|c: char| !(c.is_alphanumeric() || c == '_'))
        .filter(|word| !word.is_empty())
}

/// The string an attribute of `item` gives `key`: `x.rs` for `path` in
/// `#[path = "x.rs"]` and `#[cfg_attr(unix, path = "x.rs")]`.
fn attribute_value_of(item: &Item, key: &str) -> Option<String> {
    item.attributes.iter().find_map(|attribute| {
        attribute.match_indices(key).find_map(|(at, _)| {
            let is_word = !attribute[..at].ends_with(|c: char| c.is_alphanumeric() || c == '_');
            let value = attribute[at + key.len()..]
                .trim_start()
                .strip_prefix('=')
                .filter(|_| is_word)?
                .trim_start()
                .strip_prefix('"')?;
            Some(value.split_once('"')?.0.to_string())
        })
    })
}

/// The repo-relative paths of the files compiled as a part of the one at
/// `file_path` or of a module below it, wherever they are:
/// `#[path = "x.rs"] mod x;`, `include!("x.rs")`.
fn included_sources(items: &Items, file_path: &str) -> Vec<String> {
    let of_modules = items.declared.iter().filter(|item| item.is_file_module);
    let of_modules = of_modules.filter_map(|item| path_of_module(items, item, file_path));
    let of_macros = items.included.iter();
    let of_macros = of_macros.filter_map(|path| included_path(file_path, &[], path));
    sorted(of_modules.chain(of_macros))
}

/// The modules whose bodies are in other files, as [`RustFileFacts::targets`]
/// holds them, but from the directory the file has its modules in: that is
/// for [`super::fqn`] to tell.
fn file_modules(items: &Items) -> Vec<String> {
    let modules = items.declared.iter().filter(|item| item.is_file_module);
    sorted(modules.map(|item| {
        let mut path = items.modules_around(item.scope);
        path.push(item.name.clone());
        path.join("/")
    }))
}

/// The repo-relative path of the file `#[path = "x.rs"] mod x;` reads the
/// module `item` from.
fn path_of_module(items: &Items, item: &Item, file_path: &str) -> Option<String> {
    let path = attribute_value_of(item, "path").filter(|path| path.ends_with(".rs"))?;
    included_path(file_path, &items.modules_around(item.scope), &path)
}

/// The repo-relative path the file `file` names `written`, each of the inline
/// `modules` around being a directory it is read from. `None` for one outside
/// the repository.
fn included_path(file: &str, modules: &[String], written: &str) -> Option<String> {
    let (directory, name) = file.rsplit_once('/').unwrap_or(("", file));
    let mut path: Vec<&str> = directory.split('/').filter(|s| !s.is_empty()).collect();
    let stem = name.strip_suffix(".rs").unwrap_or(name);
    // The root of a crate, such as `tests/it.rs`, has its modules beside it.
    let is_root = matches!(stem, "mod" | "lib" | "main")
        || matches!(
            path.last(),
            Some(&("tests" | "examples" | "benches" | "bin"))
        );
    if !modules.is_empty() && !is_root {
        path.push(stem);
    }
    path.extend(modules.iter().map(String::as_str));
    if written.starts_with('/') {
        return None;
    }
    for segment in written.split(['/', '\\']) {
        match segment {
            "" | "." => {}
            ".." => {
                path.pop()?;
            }
            segment => path.push(segment),
        }
    }
    Some(path.join("/"))
}

/// The traits the types of the file implement in it, by simple names: those a
/// struct, an enum or a union is described with. The `IMPLEMENTS` edges are
/// made of [`ParsedEntity::trait_impls`], a type being also implemented in
/// other files than its own.
pub(crate) fn implemented_traits(items: &Items) -> impl Iterator<Item = (usize, String, usize)> {
    items
        .blocks
        .iter()
        .enumerate()
        .filter_map(|(place, block)| {
            if block.is_trait || !matches!(block.self_type, SelfType::Named(_)) {
                return None;
            }
            let interface = block.trait_path.as_ref()?.last()?.clone();
            Some((items.owner_of(place)?, interface, block.line))
        })
}
