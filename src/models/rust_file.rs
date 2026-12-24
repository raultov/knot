//! What a Rust file says for the resolution of the calls of other files.

/// The facts recorded on the first entity of a Rust file, empty on any other
/// entity and in other languages. All are sorted.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct RustFileFacts {
    /// The names its `pub use` declarations re-export, as `<path>=<what it
    /// names>`: `qa::prelude::Store=qa::store::Store`, or
    /// `qa::prelude::*=qa::store` for a glob. Persisted (issue #219).
    pub reexports: Vec<String>,
    /// The functions Rust and another language call each other by. Persisted
    /// (issue #205):
    ///
    /// - `<name>` for a C function an `extern` block declares;
    /// - `<language> <symbol>=<FQN>` for a function the file exports to it
    ///   (`c rs_add=qa::rs_add`), see [`super::LanguageFamily::of_export`].
    pub ffi_names: Vec<String>,
    /// The methods of traits, by simple names but for their own FQN:
    ///
    /// - `<FQN>=<trait>` for a default one;
    /// - `<FQN>=<trait> for <type>` for one of an `impl` block, `*` being any
    ///   type (`T`, `[u8]`), and `=<trait> for <type>` for the block itself.
    ///
    /// Persisted (issue #206).
    pub trait_methods: Vec<String>,
    /// The simple names its `use` declarations import and those of the traits
    /// it declares, `*` among them for a glob import of another file: a
    /// method of a trait is called only where the trait is in scope (issue
    /// #206). Not persisted.
    pub imported: Vec<String>,
}

impl RustFileFacts {
    /// Every fact persisted, whatever it tells: no two kinds share a form.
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
