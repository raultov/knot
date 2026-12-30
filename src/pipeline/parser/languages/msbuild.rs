//! MSBuild (`.csproj`, `Directory.Packages.props`) parser.
//!
//! Handwritten, `roxmltree`-based — mirrors the structure of
//! [`crate::pipeline::parser::languages::xml`] (Maven). Two public entry
//! points are required because the dispatcher in
//! [`crate::pipeline::parser::mod`] uses both extension-based dispatch
//! (`.csproj`) and filename-first dispatch (`Directory.Packages.props`):
//!
//! - [`extract_entities_csproj`] — emits one `ProjectIdentity` and one
//!   `BuildDependency` per `<PackageReference>`. Version comes from the
//!   element's `VersionOverride`, then its `Version`, each an attribute or a
//!   child element; if absent, falls back to the Central Package Management
//!   map built from [`extract_entities_props`], then to `"unknown"`.
//! - [`extract_entities_props`] — emits no entities in v1; the props file
//!   is parsed into the parse run's CPM cache on its first lookup by a
//!   project. Exists so the dispatcher is total and the `props` filename
//!   branch has a target.
//!
//! Identity fallback chain for the project FQN:
//!
//! 1. `<PackageId>...</PackageId>` (explicit; signals a published package)
//! 2. `<AssemblyName>...</AssemblyName>`
//! 3. The csproj's file stem (the `gradle.rs:127-134` containing-directory
//!    precedent)
//!
//! The first two are properties, as the `<Version>` of the project is
//! ([`property`]).
//!
//! MSBuild files are commonly UTF-8 with a leading BOM on Windows — defensive
//! strip is applied unconditionally before parsing (see §10.4).

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};

use crate::models::{EntityKind, ParsedEntity};
use crate::pipeline::files::read_source;
use crate::pipeline::parser::run_files::nearest_file;

/// Identity marker carried by `ProjectIdentity.signature` when the identity
/// came from an explicit `<PackageId>`. The cross-repo resolver
/// (`cross_repo.rs`) prefers this marker over the depth tie (see §11.5).
const PACKAGE_ID_MARKER: &str = "identity: package_id";

/// Strip a leading UTF-8 BOM if present. The Maven XML parser never had to
/// do this, but MSBuild files authored on Windows routinely carry one and
/// the spec pins the behavior rather than relying on `roxmltree`'s
/// tolerance (which is reported inconsistently across versions — see
/// §10.4).
fn strip_utf8_bom(source: &str) -> &str {
    source.strip_prefix('\u{FEFF}').unwrap_or(source)
}

/// The value of the first property `name` of the project that has one. The
/// metadata of its items (`<PackageReference>`) and what its targets set while
/// they run are none of its properties (issue #278).
fn property(project: &roxmltree::Node, name: &str) -> Option<String> {
    let is_in_target = |node: &roxmltree::Node| {
        node.ancestors()
            .any(|outer| outer.tag_name().name() == "Target")
    };
    project
        .descendants()
        .filter(|node| node.tag_name().name() == "PropertyGroup" && !is_in_target(node))
        .flat_map(|group| group.children())
        .filter(|node| node.tag_name().name() == name)
        .find_map(text_of)
}

/// The metadata `name` of an item, written as an attribute or as an element.
/// MSBuild takes an empty one for one that is not set.
fn metadata(item: roxmltree::Node, name: &str) -> Option<String> {
    let attribute = attr(item, name).filter(|value| !value.is_empty());
    attribute.or_else(|| {
        item.children()
            .filter(|node| node.tag_name().name() == name)
            .find_map(text_of)
    })
}

fn text_of(node: roxmltree::Node) -> Option<String> {
    let text = node.text().map(str::trim);
    text.filter(|text| !text.is_empty()).map(str::to_string)
}

/// Locate the first attribute value matching `attr` on `node`. Local-name
/// match — namespaces are ignored.
fn attr(node: roxmltree::Node, attr: &str) -> Option<String> {
    node.attributes()
        .find(|a| a.name() == attr)
        .map(|a| a.value().trim().to_string())
}

// ─── Central Package Management (CPM) cache ────────────────────────────
//
// `parse_single_file` runs on parallel threads, so N csproj files in a repo
// must not each re-read the props file. A cache keyed by the resolved
// absolute path of the props file is the cheapest correct option (see
// §11.4).
//
// Lifetime is one parse run (`RunFiles` owns the cache): build files do not
// change mid-run, but a later run of the same process (`--watch`, a library
// consumer) must read them anew (issue #99).

type CpmMap = HashMap<String, String>;

/// The CPM maps of the props files a parse run read, by resolved path.
#[derive(Default)]
pub(crate) struct CpmCache(Mutex<HashMap<PathBuf, CpmMap>>);

impl CpmCache {
    /// The CPM map of the props file at `path`, parsed on its first lookup.
    fn map(&self, path: &Path) -> CpmMap {
        let mut maps = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        maps.entry(path.to_path_buf())
            .or_insert_with(|| parse_props_file(path))
            .clone()
    }
}

/// Find the nearest ancestor `Directory.Packages.props`, starting from
/// `start_dir` and walking up to `repo_root`. Returns its path (`None` when
/// the walk exhausts the repo root) and every candidate looked at, nearest
/// first, the one found last: the project's versions depend on all of them
/// (issue #98).
///
/// A candidate `readable` rejects (not listed by discovery: a symlink or
/// an ignored file) is treated as absent, so nothing it declares reaches
/// the index (issue #94).
///
/// `start_dir` and `repo_root` are absolute paths; canonicalization is the
/// caller's responsibility (the dispatcher already canonicals
/// `repo_root` once per run, §10.1).
fn find_nearest_props(
    start_dir: &Path,
    repo_root: &Path,
    readable: &dyn Fn(&Path) -> bool,
) -> (Option<PathBuf>, Vec<PathBuf>) {
    nearest_file(start_dir, repo_root, "Directory.Packages.props", readable)
}

/// Read the props file at `path` and parse the `<PackageVersion>` entries
/// into a `(Include → Version)` map. Returns an empty map on parse error
/// or missing file — callers treat missing as "no overrides available".
fn parse_props_file(path: &Path) -> CpmMap {
    let Ok(source) = read_source(path) else {
        return HashMap::new();
    };
    let doc = match roxmltree::Document::parse(&source) {
        Ok(d) => d,
        Err(_) => return HashMap::new(),
    };
    let mut map = HashMap::new();
    for item in doc.descendants().filter(|n| {
        n.tag_name().name() == "PackageVersion" || n.tag_name().name() == "PackageVersionOverride"
    }) {
        if let (Some(include), Some(version)) = (attr(item, "Include"), metadata(item, "Version")) {
            map.insert(include, version);
        }
    }
    map
}

/// The CPM map of the props file nearest to the project's directory, from
/// the run's cache (same props file shared across N csproj projects → 1
/// read per run), and the candidates looked at (see [`find_nearest_props`]).
fn cpm_map_for(ctx: &MsbuildContext<'_>) -> (CpmMap, Vec<PathBuf>) {
    let (found, looked_at) = find_nearest_props(ctx.csproj_abs_dir, ctx.repo_root, ctx.readable);
    let map = found
        .map(|props_path| ctx.cpm_cache.map(&props_path))
        .unwrap_or_default();
    (map, looked_at)
}

// ─── Public API ─────────────────────────────────────────────────────────

/// Parse a `.csproj` source and emit one `ProjectIdentity` and one
/// `BuildDependency` per `<PackageReference>`. Used by the dispatcher when
/// `Path::extension() == "csproj"`.
///
/// `source` is the file contents; `file_path` is the canonical repo-relative
/// path; `repo_name` is the logical repo name; `csproj_abs_dir` is the
/// directory of the csproj (used to locate `Directory.Packages.props`);
/// `repo_root` is the canonical repo root (used as the CPM walk
/// boundary).
pub(crate) fn extract_entities_csproj(ctx: &MsbuildContext<'_>) -> CsprojParse {
    let mut entities = Vec::new();

    let doc = match roxmltree::Document::parse(strip_utf8_bom(ctx.source)) {
        Ok(d) => d,
        Err(_) => return CsprojParse::default(),
    };
    let root = doc.root_element();

    // Build the CPM map once per csproj (cached by props path).
    let (cpm, props_looked_at) = cpm_map_for(ctx);

    // Identity resolution: PackageId → AssemblyName → file stem.
    let stem = Path::new(ctx.file_path)
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("unknown");
    let (identity, identity_marker) = if let Some(pkg_id) = property(&root, "PackageId") {
        (pkg_id, Some(PACKAGE_ID_MARKER))
    } else if let Some(asm) = property(&root, "AssemblyName") {
        (asm, None)
    } else {
        (stem.to_string(), None)
    };

    let version = property(&root, "Version").unwrap_or_else(|| "unknown".to_string());

    let fqn = format!("nuget:{identity}");
    let mut signature = format!("version: {}, build_system: nuget", version);
    if let Some(marker) = identity_marker {
        signature.push_str(", ");
        signature.push_str(marker);
    }

    entities.push(ParsedEntity::new(
        &identity,
        EntityKind::ProjectIdentity,
        &fqn,
        Some(signature),
        Some(format!("NuGet project identity: {identity}")),
        "csproj",
        ctx.file_path,
        1,
        1,
        None,
        ctx.repo_name,
    ));

    // Walk for <PackageReference> elements. We accept any of:
    //   <PackageReference Include="X" Version="Y" />
    //   <PackageReference Include="X"><Version>Y</Version></PackageReference>
    //   <PackageReference Include="X" VersionOverride="Y" />   ← over the CPM one
    //   <PackageReference Include="X" />       ← version via CPM or unknown
    //   <PackageReference Update="X" Version="Y" />   (Update is rare but valid)
    //   <PackageReference Update="X" />        (CPM fallback)
    //
    // <ProjectReference> is intentionally skipped (see §10.4 / §15).
    for item in root
        .descendants()
        .filter(|n| n.tag_name().name() == "PackageReference")
    {
        let include = attr(item, "Include").or_else(|| attr(item, "Update"));
        let Some(name) = include else { continue };

        // Version resolution: VersionOverride → Version → CPM → "unknown".
        // VersionOverride on a PackageReference takes precedence over the
        // centrally defined PackageVersion (#280).
        let version = if let Some(v) = metadata(item, "VersionOverride") {
            v
        } else if let Some(v) = metadata(item, "Version") {
            v
        } else if let Some(v) = cpm.get(&name) {
            v.clone()
        } else {
            "unknown".to_string()
        };

        let dep_name = format!("nuget:{name}:{version}");
        let dep_fqn = dep_name.clone();

        entities.push(ParsedEntity::new(
            &dep_name,
            EntityKind::BuildDependency,
            &dep_fqn,
            None,
            Some(format!("NuGet dependency: {name}")),
            "csproj",
            ctx.file_path,
            1,
            1,
            None,
            ctx.repo_name,
        ));
    }

    CsprojParse {
        entities,
        props_looked_at,
    }
}

/// What [`extract_entities_csproj`] built from a project.
#[derive(Default)]
pub(crate) struct CsprojParse {
    pub entities: Vec<ParsedEntity>,
    /// The absolute `Directory.Packages.props` paths its CPM lookup looked
    /// at, nearest first, the one it read last: the project's versions
    /// follow an edit, addition or deletion of any of them (issue #98).
    pub props_looked_at: Vec<PathBuf>,
}

/// Aggregated inputs to the MSBuild parser.
///
/// The csproj parsing needs seven distinct inputs (file contents + path +
/// repo name + csproj directory + repo root, readable-file gate and cache
/// for CPM). Bundling them into one struct keeps the function signature
/// under `clippy::too_many_arguments`'s threshold without sacrificing the
/// explicit call site at the dispatcher.
pub(crate) struct MsbuildContext<'a> {
    pub source: &'a str,
    pub file_path: &'a str,
    pub repo_name: &'a str,
    pub csproj_abs_dir: &'a Path,
    pub repo_root: &'a Path,
    /// Whether the parser may read a `Directory.Packages.props` at this
    /// absolute path: only when file discovery lists it (issue #94).
    pub readable: &'a dyn Fn(&Path) -> bool,
    /// The props files the parse run read (issue #99).
    pub cpm_cache: &'a CpmCache,
}

/// Placeholder entry for `Directory.Packages.props`. Emits no entities —
/// the file only contributes to the CPM map (populated lazily by
/// `extract_entities_csproj` via [`cpm_map_for`]). Exists so the
/// dispatcher has a target and the file is "discovered" even when no
/// csproj consumes it.
pub(crate) fn extract_entities_props(
    _source: &str,
    _file_path: &str,
    _repo_name: &str,
) -> Vec<ParsedEntity> {
    // Deliberately empty: the only artefact that matters (the CPM map)
    // is built on demand by `cpm_map_for`, not by iterating every props
    // file at parse time.
    Vec::new()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Build the [`MsbuildContext`] and call the parser. Tests pass only
    /// the four inputs they care about; `repo_name` is fixed at
    /// `"test-repo"` (matches the cross-repo tests' convention).
    fn call_extract(
        source: &str,
        file_path: &str,
        abs_dir: &str,
        abs_root: &str,
    ) -> Vec<ParsedEntity> {
        parse_in_run(source, file_path, abs_dir, abs_root, &CpmCache::default()).entities
    }

    /// [`extract_entities_csproj`] in the parse run whose CPM cache is
    /// `cache`.
    fn parse_in_run(
        source: &str,
        file_path: &str,
        abs_dir: &str,
        abs_root: &str,
        cache: &CpmCache,
    ) -> CsprojParse {
        // The files discovery lists under the root, as in a parse run.
        let listed =
            crate::pipeline::input::list_indexable_files(abs_root, false).unwrap_or_default();
        let readable = |path: &Path| listed.iter().any(|file| file == path);
        let ctx = MsbuildContext {
            source,
            file_path,
            repo_name: "test-repo",
            csproj_abs_dir: Path::new(abs_dir),
            repo_root: Path::new(abs_root),
            readable: &readable,
            cpm_cache: cache,
        };
        extract_entities_csproj(&ctx)
    }

    /// The single dependency `csproj` (at `src/App/App.csproj` of the
    /// repository at `root`) declares.
    fn only_dependency(root: &Path, csproj: &str) -> String {
        let app_dir = root.join("src").join("App");
        let entities = call_extract(
            csproj,
            "src/App/App.csproj",
            app_dir.to_str().unwrap(),
            root.to_str().unwrap(),
        );
        let deps: Vec<_> = entities
            .iter()
            .filter(|e| e.kind == EntityKind::BuildDependency)
            .map(|e| e.name.clone())
            .collect();
        assert_eq!(deps.len(), 1, "{deps:?}");
        deps[0].clone()
    }

    fn props_declaring(version: &str) -> String {
        format!(
            "<Project>\n  <ItemGroup>\n    <PackageVersion Include=\"Foo\" Version=\"{version}\" />\n  </ItemGroup>\n</Project>"
        )
    }

    const VERSIONLESS_FOO: &str = r#"<Project Sdk="Microsoft.NET.Sdk">
  <ItemGroup>
    <PackageReference Include="Foo" />
  </ItemGroup>
</Project>"#;

    /// Issue #94: a gitignored props file is not read; the walk goes on to
    /// the nearest one discovery lists, or the version stays unknown.
    #[test]
    fn test_cpm_skips_gitignored_props() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let app_dir = root.join("src").join("App");
        std::fs::create_dir_all(&app_dir).unwrap();
        std::fs::create_dir_all(root.join(".git")).unwrap();
        std::fs::write(root.join(".gitignore"), "Directory.Packages.props\n").unwrap();
        std::fs::write(
            app_dir.join("Directory.Packages.props"),
            props_declaring("9.9.9-ignored"),
        )
        .unwrap();
        assert_eq!(only_dependency(root, VERSIONLESS_FOO), "nuget:Foo:unknown");

        std::fs::write(
            root.join(".gitignore"),
            "src/App/Directory.Packages.props\n",
        )
        .unwrap();
        std::fs::write(
            root.join("Directory.Packages.props"),
            props_declaring("1.0.0"),
        )
        .unwrap();
        assert_eq!(only_dependency(root, VERSIONLESS_FOO), "nuget:Foo:1.0.0");
    }

    /// Issue #94: a props file that links to a file outside the repository
    /// is not read.
    #[cfg(unix)]
    #[test]
    fn test_cpm_skips_symlinked_props() {
        let dir = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::create_dir_all(root.join("src").join("App")).unwrap();
        let target = outside.path().join("Directory.Packages.props");
        std::fs::write(&target, props_declaring("9.9.9-outside")).unwrap();
        std::os::unix::fs::symlink(&target, root.join("Directory.Packages.props")).unwrap();

        assert_eq!(only_dependency(root, VERSIONLESS_FOO), "nuget:Foo:unknown");
    }

    // ---- B-2 .csproj parser core ----

    #[test]
    fn test_extract_csproj_package_reference_attribute_version() {
        // Realistic shape — `<PackageReference Include="X" Version="Y"/>`.
        let source = r#"<Project Sdk="Microsoft.NET.Sdk">
  <PropertyGroup>
    <TargetFramework>net8.0</TargetFramework>
  </PropertyGroup>
  <ItemGroup>
    <PackageReference Include="Tomlyn" Version="0.17.0" />
  </ItemGroup>
</Project>"#;
        let entities = call_extract(source, "src/App/App.csproj", "/repo/src/App", "/repo");

        let deps: Vec<_> = entities
            .iter()
            .filter(|e| e.kind == EntityKind::BuildDependency)
            .collect();
        assert_eq!(deps.len(), 1, "expected one BuildDependency");
        assert_eq!(deps[0].name, "nuget:Tomlyn:0.17.0");
        assert_eq!(deps[0].fqn, "nuget:Tomlyn:0.17.0");
        assert!(deps[0].docstring.as_ref().unwrap().contains("NuGet"));
    }

    #[test]
    fn test_extract_csproj_identity_from_package_id() {
        // Real `CodeMap.Daemon.csproj` shape.
        let source = r#"<Project Sdk="Microsoft.NET.Sdk">
  <PropertyGroup>
    <PackageId>codemap-mcp</PackageId>
    <Version>2.8.1</Version>
    <TargetFramework>net8.0</TargetFramework>
  </PropertyGroup>
</Project>"#;
        let entities = call_extract(
            source,
            "src/CodeMap.Daemon/CodeMap.Daemon.csproj",
            "/repo/src/CodeMap.Daemon",
            "/repo",
        );

        let identities: Vec<_> = entities
            .iter()
            .filter(|e| e.kind == EntityKind::ProjectIdentity)
            .collect();
        assert_eq!(identities.len(), 1);
        assert_eq!(identities[0].name, "codemap-mcp");
        assert_eq!(identities[0].fqn, "nuget:codemap-mcp");
        let sig = identities[0].signature.as_ref().unwrap();
        assert!(sig.contains("version: 2.8.1"));
        assert!(sig.contains("build_system: nuget"));
        assert!(
            sig.contains("identity: package_id"),
            "PackageId path must carry the marker, got {sig}"
        );
    }

    #[test]
    fn test_extract_csproj_identity_falls_back_to_assembly_name() {
        let source = r#"<Project Sdk="Microsoft.NET.Sdk">
  <PropertyGroup>
    <AssemblyName>OpenLogi.Agent</AssemblyName>
  </PropertyGroup>
</Project>"#;
        let entities = call_extract(
            source,
            "src/OpenLogi/OpenLogi.Agent.csproj",
            "/repo/src/OpenLogi",
            "/repo",
        );

        let identities: Vec<_> = entities
            .iter()
            .filter(|e| e.kind == EntityKind::ProjectIdentity)
            .collect();
        assert_eq!(identities.len(), 1);
        assert_eq!(identities[0].name, "OpenLogi.Agent");
        assert_eq!(identities[0].fqn, "nuget:OpenLogi.Agent");
        let sig = identities[0].signature.as_ref().unwrap();
        assert!(
            !sig.contains("identity: package_id"),
            "AssemblyName path must NOT carry the marker, got {sig}"
        );
    }

    #[test]
    fn test_extract_csproj_identity_falls_back_to_file_stem() {
        // No `<PackageId>`, no `<AssemblyName>` → csproj file stem.
        let source = r#"<Project Sdk="Microsoft.NET.Sdk">
  <PropertyGroup>
    <TargetFramework>net8.0</TargetFramework>
  </PropertyGroup>
</Project>"#;
        let entities = call_extract(source, "src/MyApp/MyApp.csproj", "/repo/src/MyApp", "/repo");

        let identities: Vec<_> = entities
            .iter()
            .filter(|e| e.kind == EntityKind::ProjectIdentity)
            .collect();
        assert_eq!(identities.len(), 1);
        assert_eq!(identities[0].name, "MyApp");
        assert_eq!(identities[0].fqn, "nuget:MyApp");
    }

    #[test]
    fn test_extract_csproj_version_property() {
        let source = r#"<Project Sdk="Microsoft.NET.Sdk">
  <PropertyGroup>
    <Version>1.4.0</Version>
  </PropertyGroup>
</Project>"#;
        let entities = call_extract(source, "src/MyApp/MyApp.csproj", "/repo/src/MyApp", "/repo");
        let identities: Vec<_> = entities
            .iter()
            .filter(|e| e.kind == EntityKind::ProjectIdentity)
            .collect();
        let sig = identities[0].signature.as_ref().unwrap();
        assert!(sig.contains("version: 1.4.0"), "got {sig}");
    }

    /// Issue #278: the identity of a project is told by its properties. An item
    /// and a target may have a `<Version>` of their own.
    #[test]
    fn the_metadata_of_an_item_is_none_of_the_project() {
        const SERILOG: &str = r#"<ItemGroup><PackageReference Include="Serilog">
            <Version> 9.8.7 </Version><PackageId>Item.Id</PackageId>
            <AssemblyName>Item.Name</AssemblyName></PackageReference></ItemGroup>"#;
        const TARGET: &str = r#"<Target Name="Pack"><PropertyGroup><Version>7.7.7</Version>
            <PackageId>Target.Id</PackageId></PropertyGroup></Target>"#;
        const UNKNOWN: &str = "version: unknown, build_system: nuget";
        for (properties, name, signature) in [
            ("", "App", UNKNOWN),
            ("<PropertyGroup><Version/></PropertyGroup>", "App", UNKNOWN),
            (
                "<PropertyGroup><Version>1.4.0</Version></PropertyGroup>",
                "App",
                "version: 1.4.0, build_system: nuget",
            ),
            (
                "<PropertyGroup/><Choose><When Condition=\"true\"><PropertyGroup>\
                 <Version>1.4.0</Version><AssemblyName>Own</AssemblyName>\
                 </PropertyGroup></When></Choose>",
                "Own",
                "version: 1.4.0, build_system: nuget",
            ),
            (
                "<PropertyGroup><PackageId>Own.Id</PackageId></PropertyGroup>",
                "Own.Id",
                "version: unknown, build_system: nuget, identity: package_id",
            ),
        ] {
            for source in [
                format!("<Project>{SERILOG}{TARGET}{properties}</Project>"),
                format!("<Project>{properties}{TARGET}{SERILOG}</Project>"),
            ] {
                let entities = call_extract(&source, "App.csproj", "/repo", "/repo");
                let identity = &entities[0];
                assert_eq!(identity.kind, EntityKind::ProjectIdentity);
                assert_eq!(identity.name, name, "{source}");
                assert_eq!(identity.signature.as_deref(), Some(signature), "{source}");
                // It is that of the dependency.
                assert_eq!(entities[1].name, "nuget:Serilog:9.8.7", "{source}");
                assert_eq!(entities.len(), 2, "{source}");
            }
        }
    }

    /// Issue #278: the metadata of an item is an attribute or an element.
    #[test]
    fn test_cpm_version_of_an_element() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("Directory.Packages.props"),
            "<Project><ItemGroup><PackageVersion Include=\"Foo\"><Version>3.1.0</Version>\
             </PackageVersion></ItemGroup></Project>",
        )
        .unwrap();
        assert_eq!(
            only_dependency(dir.path(), VERSIONLESS_FOO),
            "nuget:Foo:3.1.0"
        );
    }

    #[test]
    fn test_extract_csproj_project_reference_skipped() {
        // `<ProjectReference>` must NOT emit any `BuildDependency`.
        let source = r#"<Project Sdk="Microsoft.NET.Sdk">
  <ItemGroup>
    <ProjectReference Include="..\Other\Other.csproj" />
  </ItemGroup>
</Project>"#;
        let entities = call_extract(source, "src/App/App.csproj", "/repo/src/App", "/repo");
        let deps: Vec<_> = entities
            .iter()
            .filter(|e| e.kind == EntityKind::BuildDependency)
            .collect();
        assert!(deps.is_empty(), "ProjectReference must be skipped");
    }

    #[test]
    fn test_extract_csproj_tolerates_utf8_bom() {
        // Exact BOM bytes (EF BB BF) followed by a tiny project file.
        let source = "\u{FEFF}<Project Sdk=\"Microsoft.NET.Sdk\">
  <PropertyGroup>
    <PackageId>codemap-mcp</PackageId>
    <Version>2.8.1</Version>
  </PropertyGroup>
  <ItemGroup>
    <PackageReference Include=\"Tomlyn\" Version=\"0.17.0\" />
  </ItemGroup>
</Project>";

        let entities = call_extract(
            source,
            "src/CodeMap.Daemon/CodeMap.Daemon.csproj",
            "/repo/src/CodeMap.Daemon",
            "/repo",
        );

        // Without the BOM strip, roxmltree 0.21.1 would refuse to parse
        // and the function would silently return an empty vec.
        assert!(
            !entities.is_empty(),
            "BOM-stripped parse must yield entities"
        );

        let identities: Vec<_> = entities
            .iter()
            .filter(|e| e.kind == EntityKind::ProjectIdentity)
            .collect();
        assert_eq!(
            identities.len(),
            1,
            "ProjectIdentity must survive BOM strip"
        );
        assert_eq!(identities[0].name, "codemap-mcp");

        let deps: Vec<_> = entities
            .iter()
            .filter(|e| e.kind == EntityKind::BuildDependency)
            .collect();
        assert_eq!(deps.len(), 1);
        assert_eq!(deps[0].name, "nuget:Tomlyn:0.17.0");
    }

    #[test]
    fn test_extract_csproj_empty_project_yields_identity_only() {
        // An empty `<Project />` still has a file stem → still emits the
        // identity (with "unknown" version and stem-derived name). No
        // dependencies though.
        let source = r#"<Project />"#;
        let entities = call_extract(source, "src/Empty/Empty.csproj", "/repo/src/Empty", "/repo");
        let deps: Vec<_> = entities
            .iter()
            .filter(|e| e.kind == EntityKind::BuildDependency)
            .collect();
        assert!(deps.is_empty(), "no dependencies from an empty project");
        let identities: Vec<_> = entities
            .iter()
            .filter(|e| e.kind == EntityKind::ProjectIdentity)
            .collect();
        assert_eq!(identities.len(), 1);
        assert_eq!(identities[0].name, "Empty");
        assert_eq!(identities[0].fqn, "nuget:Empty");
    }

    #[test]
    fn test_extract_csproj_xmlns_and_conditions_ignored() {
        // Legacy namespace and a `Condition` attribute on a PackageReference
        // must not disrupt extraction.
        let source = r#"<?xml version="1.0" encoding="utf-8"?>
<Project xmlns="http://schemas.microsoft.com/developer/msbuild/2003">
  <ItemGroup>
    <PackageReference Include="Tomlyn" Version="0.17.0" Condition="'$(Configuration)' == 'Release'" />
  </ItemGroup>
</Project>"#;
        let entities = call_extract(
            source,
            "src/Legacy/Legacy.csproj",
            "/repo/src/Legacy",
            "/repo",
        );
        let deps: Vec<_> = entities
            .iter()
            .filter(|e| e.kind == EntityKind::BuildDependency)
            .collect();
        assert_eq!(deps.len(), 1, "xmlns + Condition must not block extraction");
        assert_eq!(deps[0].name, "nuget:Tomlyn:0.17.0");
    }

    #[test]
    fn test_extract_csproj_versionless_without_props_is_unknown() {
        // No `Version` attribute and no CPM available → version "unknown".
        let source = r#"<Project Sdk="Microsoft.NET.Sdk">
  <ItemGroup>
    <PackageReference Include="LibGit2Sharp" />
  </ItemGroup>
</Project>"#;
        // Use a unique tmp-style repo root with NO `Directory.Packages.props`
        // (the test's CWD has none) and walk boundary `/repo`.
        let entities = call_extract(
            source,
            "src/App/App.csproj",
            "/__nonexistent_repo__/src/App",
            "/__nonexistent_repo__",
        );
        let deps: Vec<_> = entities
            .iter()
            .filter(|e| e.kind == EntityKind::BuildDependency)
            .collect();
        assert_eq!(deps.len(), 1);
        assert_eq!(deps[0].name, "nuget:LibGit2Sharp:unknown");
    }

    #[test]
    fn test_extract_csproj_package_reference_update_attribute() {
        // The rare `Update="..."` form must still extract.
        let source = r#"<Project Sdk="Microsoft.NET.Sdk">
  <ItemGroup>
    <PackageReference Update="Serilog" Version="3.1.0" />
  </ItemGroup>
</Project>"#;
        let entities = call_extract(source, "src/App/App.csproj", "/repo/src/App", "/repo");
        let deps: Vec<_> = entities
            .iter()
            .filter(|e| e.kind == EntityKind::BuildDependency)
            .collect();
        assert_eq!(deps.len(), 1);
        assert_eq!(deps[0].name, "nuget:Serilog:3.1.0");
    }

    // ---- B-3 CPM resolution ----

    #[test]
    fn test_extract_csproj_version_override_beats_cpm() {
        // #280: VersionOverride on a PackageReference takes precedence over the
        // centrally defined PackageVersion, both as an attribute and nested.
        let dir = tempfile::tempdir().unwrap();
        let repo_root = dir.path();
        let app_dir = repo_root.join("src").join("App");
        std::fs::create_dir_all(&app_dir).unwrap();
        std::fs::write(
            repo_root.join("Directory.Packages.props"),
            props_declaring("1.0.0").replace("Foo", "Serilog"),
        )
        .unwrap();

        let attribute = r#"<Project Sdk="Microsoft.NET.Sdk">
  <ItemGroup>
    <PackageReference Include="Serilog" VersionOverride="2.0.0" />
  </ItemGroup>
</Project>"#;
        assert_eq!(only_dependency(repo_root, attribute), "nuget:Serilog:2.0.0");

        let nested = r#"<Project Sdk="Microsoft.NET.Sdk">
  <ItemGroup>
    <PackageReference Include="Serilog">
      <VersionOverride>2.0.0</VersionOverride>
    </PackageReference>
  </ItemGroup>
</Project>"#;
        assert_eq!(only_dependency(repo_root, nested), "nuget:Serilog:2.0.0");
    }

    /// Issue #280: an empty `VersionOverride` overrides nothing.
    #[test]
    fn test_extract_csproj_ignores_empty_versions() {
        let dir = tempfile::tempdir().unwrap();
        let repo_root = dir.path();
        std::fs::create_dir_all(repo_root.join("src").join("App")).unwrap();
        std::fs::write(
            repo_root.join("Directory.Packages.props"),
            props_declaring("1.0.0"),
        )
        .unwrap();
        for (versions, expected) in [
            (r#"VersionOverride="""#, "nuget:Foo:1.0.0"),
            (r#"Version="""#, "nuget:Foo:1.0.0"),
            (r#"Version="3.0.0" VersionOverride=" ""#, "nuget:Foo:3.0.0"),
            (
                r#"Version="3.0.0" VersionOverride="2.0.0""#,
                "nuget:Foo:2.0.0",
            ),
        ] {
            let csproj = format!(
                r#"<Project><ItemGroup><PackageReference Include="Foo" {versions} /></ItemGroup></Project>"#
            );
            assert_eq!(only_dependency(repo_root, &csproj), expected, "{versions}");
        }
    }

    #[test]
    fn test_extract_csproj_cpm_resolves_version_from_props() {
        // Real csharp-code-map shapes: 78/83 of the PackageReferences are
        // version-less and resolve via `Directory.Packages.props`.
        let csproj = r#"<Project Sdk="Microsoft.NET.Sdk">
  <ItemGroup>
    <PackageReference Include="LibGit2Sharp" />
    <PackageReference Include="Tomlyn" Version="0.17.0" />
  </ItemGroup>
</Project>"#;

        let dir = tempfile::tempdir().unwrap();
        let repo_root = dir.path();
        let app_dir = repo_root.join("src").join("App");
        std::fs::create_dir_all(&app_dir).unwrap();
        std::fs::write(app_dir.join("App.csproj"), csproj).unwrap();

        let props_source = r#"<Project>
  <ItemGroup>
    <PackageVersion Include="LibGit2Sharp" Version="0.30.0" />
    <PackageVersion Include="Tomlyn" Version="0.17.0" />
  </ItemGroup>
</Project>"#;
        // CPM file at the repo root.
        std::fs::write(repo_root.join("Directory.Packages.props"), props_source).unwrap();

        let entities = call_extract(
            csproj,
            "src/App/App.csproj",
            app_dir.to_str().unwrap(),
            repo_root.to_str().unwrap(),
        );
        let deps: Vec<_> = entities
            .iter()
            .filter(|e| e.kind == EntityKind::BuildDependency)
            .collect();
        assert_eq!(deps.len(), 2);

        let lib = deps
            .iter()
            .find(|d| d.name.starts_with("nuget:LibGit2Sharp"))
            .unwrap();
        assert_eq!(
            lib.name, "nuget:LibGit2Sharp:0.30.0",
            "CPM must resolve the version"
        );

        let tomlyn = deps
            .iter()
            .find(|d| d.name.starts_with("nuget:Tomlyn"))
            .unwrap();
        assert_eq!(tomlyn.name, "nuget:Tomlyn:0.17.0");
    }

    #[test]
    fn test_extract_csproj_cpm_nearest_ancestor_wins() {
        // Props in the project dir shadows a root props file.
        let csproj = r#"<Project Sdk="Microsoft.NET.Sdk">
  <ItemGroup>
    <PackageReference Include="Foo" />
  </ItemGroup>
</Project>"#;

        let dir = tempfile::tempdir().unwrap();
        let repo_root = dir.path();
        let app_dir = repo_root.join("src").join("App");
        std::fs::create_dir_all(&app_dir).unwrap();
        std::fs::write(app_dir.join("App.csproj"), csproj).unwrap();

        // Root props declares 1.0.0.
        let root_props = r#"<Project>
  <ItemGroup>
    <PackageVersion Include="Foo" Version="1.0.0" />
  </ItemGroup>
</Project>"#;
        std::fs::write(repo_root.join("Directory.Packages.props"), root_props).unwrap();

        // Project-local props overrides with 2.0.0.
        let local_props = r#"<Project>
  <ItemGroup>
    <PackageVersion Include="Foo" Version="2.0.0" />
  </ItemGroup>
</Project>"#;
        std::fs::write(app_dir.join("Directory.Packages.props"), local_props).unwrap();

        let entities = call_extract(
            csproj,
            "src/App/App.csproj",
            app_dir.to_str().unwrap(),
            repo_root.to_str().unwrap(),
        );
        let deps: Vec<_> = entities
            .iter()
            .filter(|e| e.kind == EntityKind::BuildDependency)
            .collect();
        assert_eq!(deps.len(), 1);
        assert_eq!(
            deps[0].name, "nuget:Foo:2.0.0",
            "nearest ancestor must win (2.0.0 from the project dir)"
        );
    }

    /// Two csproj projects of one run sharing a props file → one parse:
    /// the second project sees the map the first one read, though the file
    /// changed in between. A later run reads the file anew (issue #99).
    #[test]
    fn test_cpm_cache_parses_props_once_per_run() {
        let dir = tempfile::tempdir().unwrap();
        let repo_root = dir.path();
        let props_path = repo_root.join("Directory.Packages.props");
        std::fs::write(&props_path, props_declaring("9.9.9")).unwrap();
        let version_in = |project: &str, cache: &CpmCache| {
            let project_dir = repo_root.join("src").join(project);
            std::fs::create_dir_all(&project_dir).unwrap();
            let parsed = parse_in_run(
                VERSIONLESS_FOO,
                &format!("src/{project}/{project}.csproj"),
                project_dir.to_str().unwrap(),
                repo_root.to_str().unwrap(),
                cache,
            );
            parsed
                .entities
                .into_iter()
                .find(|e| e.kind == EntityKind::BuildDependency)
                .map(|e| e.name)
                .unwrap()
        };

        let run = CpmCache::default();
        assert_eq!(version_in("A", &run), "nuget:Foo:9.9.9");
        std::fs::write(&props_path, props_declaring("10.0.0")).unwrap();
        assert_eq!(version_in("B", &run), "nuget:Foo:9.9.9");

        let next_run = CpmCache::default();
        assert_eq!(version_in("A", &next_run), "nuget:Foo:10.0.0");
    }

    /// Issue #98: the props candidates the lookup looked at, nearest first,
    /// up to the one it read, or to the repository root without one. A
    /// gitignored candidate is looked at, though not read.
    #[test]
    fn test_cpm_lookup_reports_the_candidates_looked_at() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let app_dir = root.join("src").join("App");
        std::fs::create_dir_all(&app_dir).unwrap();
        let looked_at = || {
            parse_in_run(
                VERSIONLESS_FOO,
                "src/App/App.csproj",
                app_dir.to_str().unwrap(),
                root.to_str().unwrap(),
                &CpmCache::default(),
            )
            .props_looked_at
        };
        let all = vec![
            app_dir.join("Directory.Packages.props"),
            root.join("src").join("Directory.Packages.props"),
            root.join("Directory.Packages.props"),
        ];
        assert_eq!(looked_at(), all);

        std::fs::write(
            root.join("src").join("Directory.Packages.props"),
            props_declaring("1.0.0"),
        )
        .unwrap();
        assert_eq!(looked_at(), all[..2]);

        std::fs::create_dir_all(root.join(".git")).unwrap();
        std::fs::write(root.join(".gitignore"), "src/Directory.Packages.props\n").unwrap();
        assert_eq!(looked_at(), all);
    }

    // ---- B-1 fallback / no-props ----

    #[test]
    fn test_extract_csproj_under_root_dir_with_no_props() {
        // Repo root with no props file → version falls through to "unknown".
        let csproj = r#"<Project Sdk="Microsoft.NET.Sdk">
  <ItemGroup>
    <PackageReference Include="Foo" />
  </ItemGroup>
</Project>"#;

        let dir = tempfile::tempdir().unwrap();
        let repo_root = dir.path();
        let app_dir = repo_root.join("src").join("App");
        std::fs::create_dir_all(&app_dir).unwrap();
        std::fs::write(app_dir.join("App.csproj"), csproj).unwrap();

        let entities = call_extract(
            csproj,
            "src/App/App.csproj",
            app_dir.to_str().unwrap(),
            repo_root.to_str().unwrap(),
        );
        let deps: Vec<_> = entities
            .iter()
            .filter(|e| e.kind == EntityKind::BuildDependency)
            .collect();
        assert_eq!(deps.len(), 1);
        assert_eq!(deps[0].name, "nuget:Foo:unknown");
    }

    #[test]
    fn test_extract_entities_props_is_empty() {
        // v1: props file produces no entities of its own. CPM is consumed
        // lazily by csproj.
        let entities = extract_entities_props("<Project />", "Directory.Packages.props", "x");
        assert!(entities.is_empty());
    }
}
