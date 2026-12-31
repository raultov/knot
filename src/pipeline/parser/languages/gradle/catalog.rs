//! The version catalog of a Gradle build: the libraries and the plugins that its
//! build files name (`libs.nacos.client`) instead of writing their coordinates
//! (issue #309).

use toml::{Table, Value};

/// The catalog that Gradle calls `libs`, from the root of the build.
pub(crate) const CATALOG_FILE: &str = "gradle/libs.versions.toml";

/// The name that `accessor` has in the catalog: `nacos.client` for
/// `libs.nacos.client`, and for the `libs.nacos.client.get` of a call. None when
/// it is of no catalog called `libs`.
pub(crate) fn name_in_catalog(accessor: &str) -> Option<&str> {
    let name = accessor.strip_prefix("libs.")?;
    Some(name.strip_suffix(".get").unwrap_or(name))
}

/// What a catalog declares, nothing when its file is no TOML.
pub(crate) struct Catalog(Table);

impl Catalog {
    pub(crate) fn of(source: &str) -> Self {
        Self(toml::from_str(source).unwrap_or_default())
    }

    /// The libraries `name` stands for, each as
    /// `<group>:<artifact>[:<version>]`: one, or those of a bundle
    /// (`bundles.web`).
    pub(crate) fn libraries(&self, name: &str) -> Vec<String> {
        let Some(bundle) = name.strip_prefix("bundles.") else {
            return self.library(name).into_iter().collect();
        };
        let aliases = self.declared("bundles", bundle).and_then(Value::as_array);
        let aliases = aliases.into_iter().flatten().filter_map(Value::as_str);
        aliases.filter_map(|alias| self.library(alias)).collect()
    }

    /// The id of the plugin `name` (`plugins.kotlin.jvm`) stands for.
    pub(crate) fn plugin(&self, name: &str) -> Option<String> {
        let plugin = self.declared("plugins", name.strip_prefix("plugins.")?)?;
        let id = match plugin.as_str() {
            Some(with_version) => with_version.split(':').next()?,
            None => plugin.get("id")?.as_str()?,
        };
        Some(id.to_string())
    }

    fn library(&self, alias: &str) -> Option<String> {
        let library = self.declared("libraries", alias)?;
        if let Some(coordinates) = library.as_str() {
            return Some(coordinates.to_string());
        }
        let text = |key: &str| library.get(key).and_then(Value::as_str);
        let module = match text("module") {
            Some(module) => module.to_string(),
            None => format!("{}:{}", text("group")?, text("name")?),
        };
        Some(match self.version_of(library) {
            Some(version) => format!("{module}:{version}"),
            None => module,
        })
    }

    /// The version `library` has, or takes from `[versions]`. Of one written as
    /// a table, what counts first for Gradle.
    fn version_of<'a>(&'a self, library: &'a Value) -> Option<&'a str> {
        let mut version = library.get("version")?;
        if let Some(alias) = version.get("ref") {
            version = self.declared("versions", alias.as_str()?)?;
        }
        let of_table = |key| version.get(key).and_then(Value::as_str);
        version.as_str().or_else(|| {
            ["strictly", "require", "prefer"]
                .into_iter()
                .find_map(of_table)
        })
    }

    /// What the table `section` declares as `alias`.
    fn declared(&self, section: &str, alias: &str) -> Option<&Value> {
        let declared = self.0.get(section)?.as_table()?;
        let is_it = |name: &str| with_dots(name).eq(with_dots(alias));
        let found = declared.iter().find(|(name, _)| is_it(name));
        found.map(|(_, value)| value)
    }
}

/// `alias` with one separator: Gradle takes `nacos-client`, `nacos_client` and
/// `nacos.client` for the same.
fn with_dots(alias: &str) -> impl Iterator<Item = char> {
    let dot = |c| if matches!(c, '-' | '_') { '.' } else { c };
    alias.chars().map(dot)
}

#[cfg(test)]
mod tests {
    use super::*;

    const CATALOG: &str = r#"
[versions]
nacos = "2.3.0"
spring_boot = "3.1"
ranged = { strictly = "[1.0, 2.0[", prefer = "1.2" }
required = { prefer = "3.2", require = "3.1" }
preferred = { prefer = "4.0" }
rejecting = { reject = ["5.0"] }

[libraries]
nacos-client = "com.alibaba.nacos:nacos-client:2.2.0"
nacos_api = { module = "com.alibaba.nacos:nacos-api", version.ref = "nacos" }
"nacos.common" = { group = "com.alibaba.nacos", name = "nacos-common", version = "2.1.0" }
boot = { module = "org.boot:boot", version.ref = "spring-boot" }
unversioned.module = "org.x:unversioned"
ranged = { module = "org.x:ranged", version.ref = "ranged" }
required = { module = "org.x:required", version = { ref = "required" } }
preferred = { module = "org.x:preferred", version.ref = "preferred" }
strict = { module = "org.x:strict", version = { strictly = "6.0" } }
rejecting = { module = "org.x:rejecting", version.ref = "rejecting" }
dangling = { module = "org.x:dangling", version.ref = "nowhere" }
nameless = { group = "org.x" }

[bundles]
nacos-all = ["nacos-client", "nacos.api", "nowhere", "nacos_common"]

[plugins]
kotlin-jvm = "org.jetbrains.kotlin.jvm:1.9.0"
boot = { id = "org.springframework.boot", version.ref = "spring-boot" }
"#;

    #[test]
    fn a_library_is_what_its_alias_declares() {
        let catalog = Catalog::of(CATALOG);
        for (name, expected) in [
            ("nacos.client", "com.alibaba.nacos:nacos-client:2.2.0"),
            ("nacos.api", "com.alibaba.nacos:nacos-api:2.3.0"),
            ("nacos.common", "com.alibaba.nacos:nacos-common:2.1.0"),
            ("boot", "org.boot:boot:3.1"),
            ("unversioned", "org.x:unversioned"),
            ("ranged", "org.x:ranged:[1.0, 2.0["),
            ("required", "org.x:required:3.1"),
            ("preferred", "org.x:preferred:4.0"),
            ("strict", "org.x:strict:6.0"),
            ("rejecting", "org.x:rejecting"),
            ("dangling", "org.x:dangling"),
        ] {
            assert_eq!(catalog.libraries(name), [expected], "{name}");
        }
        for name in ["nacos", "nacos.client.x", "nameless", "versions.nacos", ""] {
            assert!(catalog.libraries(name).is_empty(), "{name}");
        }
    }

    #[test]
    fn a_bundle_is_each_of_its_libraries() {
        let catalog = Catalog::of(CATALOG);
        assert_eq!(
            catalog.libraries("bundles.nacos.all"),
            [
                "com.alibaba.nacos:nacos-client:2.2.0",
                "com.alibaba.nacos:nacos-api:2.3.0",
                "com.alibaba.nacos:nacos-common:2.1.0",
            ]
        );
        assert!(catalog.libraries("bundles.nowhere").is_empty());
    }

    #[test]
    fn a_plugin_is_its_id() {
        let catalog = Catalog::of(CATALOG);
        for (name, expected) in [
            ("plugins.kotlin.jvm", Some("org.jetbrains.kotlin.jvm")),
            ("plugins.boot", Some("org.springframework.boot")),
            ("plugins.nowhere", None),
            // A library.
            ("boot", None),
        ] {
            assert_eq!(catalog.plugin(name).as_deref(), expected, "{name}");
        }
    }

    #[test]
    fn a_file_that_is_no_catalog_declares_nothing() {
        for source in [
            "",
            "[libraries",
            "libraries = 1\n",
            "[libraries]\nnacos-client = 1\n",
        ] {
            let catalog = Catalog::of(source);
            assert!(catalog.libraries("nacos.client").is_empty(), "{source}");
            assert_eq!(catalog.plugin("plugins.nacos.client"), None, "{source}");
        }
    }

    #[test]
    fn an_accessor_names_something_of_the_catalog() {
        for (accessor, expected) in [
            ("libs.nacos.client", Some("nacos.client")),
            ("libs.nacos.client.get", Some("nacos.client")),
            ("libs.bundles.web", Some("bundles.web")),
            ("testLibs.nacos.client", None),
            ("libs", None),
            ("project", None),
        ] {
            assert_eq!(name_in_catalog(accessor), expected, "{accessor}");
        }
    }
}
