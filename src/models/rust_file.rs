//! What a Rust file says for the resolution of the calls of other files.

/// The facts recorded on the first entity of a Rust file, empty on any other
/// entity and in other languages. All are sorted.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct RustFileFacts {
    /// The paths it gives to what is declared elsewhere, as `<path>=<what it
    /// names>`. Persisted (issue #219):
    ///
    /// - `qa::prelude::Store=qa::store::Store` for `pub use`,
    ///   `qa::prelude::*=qa::store` for a glob one. A private `use` is there
    ///   too when a file below the module sees it (`use super::*;`);
    /// - `qa::note=qa::log::note` for a macro with `#[macro_export]`;
    /// - `qa::sys=qa::unix` for `#[path = "unix.rs"] mod sys;`;
    /// - `qa::store::Disk::&=qa::store::Tape` for what the values of a type
    ///   are used as: the type an alias names, the target of its `Deref`, the
    ///   supertraits of a trait; `*` for any type (`type Target = T`).
    pub reexports: Vec<String>,
    /// The functions Rust and another language call each other by. Persisted
    /// (issue #205):
    ///
    /// - `<name>` for a C function an `extern` block declares;
    /// - `<language> <symbol>=<FQN>` for a function the file exports to it
    ///   (`c rs_add=qa::rs_add`), see [`super::LanguageFamily::of_export`].
    pub ffi_names: Vec<String>,
    /// The methods of traits, those and the types by their paths, as
    /// [`super::ReferenceIntent::RustPathCall`] writes them:
    ///
    /// - `<FQN>=<trait>` for a default one;
    /// - `<FQN>=<trait> for <type>` for one of an `impl` block, `*` being any
    ///   type (`T`, `[u8]`), and `=<trait> for <type>` for the block itself.
    ///
    /// Persisted (issue #206).
    pub trait_methods: Vec<String>,
    /// What tells which crates the file is compiled in: a package has one for
    /// its library and one for each binary, all of them with the same FQNs.
    /// Persisted (issue #297), by no version up to 1.40.0:
    ///
    /// - what the file is, with the path of its module: `lib qa` for the root
    ///   of a library, `bin qa::bin::tool` for that of another crate of the
    ///   package, `in qa::store` for any other file, those of the tests and the
    ///   examples included;
    /// - `mod src/store` for `mod store;`, by the path of its file without the
    ///   extension: it is `src/store.rs` or `src/store/mod.rs`. Those a file
    ///   names otherwise are its
    ///   [`included_sources`](super::ParsedEntity::included_sources).
    pub targets: Vec<String>,
    /// The simple names its `use` declarations import and those of the traits
    /// it declares, `*` among them for a glob import of another file: a
    /// method of a trait is called only where the trait is in scope (issue
    /// #206). Not persisted.
    pub imported: Vec<String>,
}

impl RustFileFacts {
    /// Every fact persisted that tells of a name: no two kinds share a form.
    pub fn persisted(&self) -> impl Iterator<Item = &String> {
        self.reexports
            .iter()
            .chain(&self.ffi_names)
            .chain(&self.trait_methods)
    }

    /// Whether the file imports `name`, or may through a glob.
    pub fn may_import(&self, name: &str) -> bool {
        self.imported
            .iter()
            .any(|imported| imported == name || imported == "*")
    }
}
