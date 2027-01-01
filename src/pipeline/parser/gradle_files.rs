//! What a Gradle build file takes from the files around it. Each is read only
//! when discovery lists it, and recorded as a dependency of the build file,
//! found or not: an edit of one indexes the build file again.

use std::cell::OnceCell;
use std::path::{Path, PathBuf};

use super::FileCtx;
use super::languages::gradle::catalog::{CATALOG_FILE, Catalog, name_in_catalog};
use super::languages::gradle::{
    Around, SETTINGS_FILES, extract_entities_gradle, root_project_name, set_for_subprojects,
};
use super::languages::groovy::Language;
use super::languages::properties;
use crate::models::ParsedEntity;

/// The build files a directory may have. Gradle reads the first it finds.
const BUILD_FILES: [&str; 2] = ["build.gradle", "build.gradle.kts"];

/// What a Kotlin script declares to Gradle, besides what any script does:
/// nothing unless it configures a project (issue #309).
pub(super) fn entities_of_script(ctx: &FileCtx<'_>) -> Vec<ParsedEntity> {
    let Some(name) = ctx.filename.strip_suffix(".gradle.kts") else {
        return Vec::new();
    };
    // `settings.gradle.kts`, or `qa.settings.gradle.kts` for a plugin.
    if matches!(name.rsplit('.').next(), Some("settings" | "init")) {
        return Vec::new();
    }
    let directory = ctx.path.parent().and_then(Path::file_name);
    let read_before = match name {
        "build" => &BUILD_FILES[..1],
        // A build may name that of each project after it: `core/core.gradle.kts`.
        _ if directory == Some(name.as_ref()) => &BUILD_FILES[..],
        _ => return entities_of(ctx, false),
    };
    let read_before = read_before.iter().map(|file| ctx.path.with_file_name(file));
    let read_before: Vec<PathBuf> = read_before.collect();
    ctx.run_files
        .record_dependencies(&ctx.file_path, &read_before);
    let is_build_file = !read_before.iter().any(|file| ctx.run_files.is_listed(file));
    if name == "build" && !is_build_file {
        return Vec::new();
    }
    entities_of(ctx, is_build_file)
}

/// The entities of the script `ctx` is of, the build file of a project or
/// another one.
pub(super) fn entities_of(ctx: &FileCtx<'_>, is_build_file: bool) -> Vec<ParsedEntity> {
    extract_entities_gradle(
        &ctx.source,
        &ctx.file_path,
        &ctx.parse_cfg.repo_name,
        &GradleFiles {
            ctx,
            is_build_file,
            catalog: OnceCell::new(),
        },
    )
}

/// The files around the build file `ctx` is of.
struct GradleFiles<'c, 'a> {
    ctx: &'c FileCtx<'a>,
    is_build_file: bool,
    /// The version catalog of the build, read once for all the names that the
    /// build file takes from it.
    catalog: OnceCell<Catalog>,
}

impl GradleFiles<'_, '_> {
    /// Records `files` as dependencies of the build file.
    fn follow(&self, files: &[PathBuf]) {
        let ctx = self.ctx;
        ctx.run_files.record_dependencies(&ctx.file_path, files);
    }

    /// What `file`, which the build file follows from now on, holds.
    fn read(&self, file: PathBuf) -> Option<String> {
        self.follow(std::slice::from_ref(&file));
        self.ctx.listed_source(&file)
    }

    /// The settings files that `directory` may hold, followed too.
    fn settings_in(&self, directory: &Path) -> Vec<PathBuf> {
        let settings = SETTINGS_FILES.iter().map(|file| directory.join(file));
        let settings: Vec<PathBuf> = settings.collect();
        self.follow(&settings);
        settings
    }

    /// The directory of the root of the build: the nearest one, that of the
    /// build file or one above, with a settings file, else that of the
    /// repository.
    fn build_root(&self) -> &Path {
        let ctx = self.ctx;
        let repo_root = ctx.parse_cfg.repo_root.as_path();
        let directories = ctx.path.ancestors().skip(1);
        directories
            .take_while(|directory| directory.starts_with(repo_root))
            .find(|directory| {
                let settings = self.settings_in(directory);
                settings.iter().any(|file| ctx.run_files.is_listed(file))
            })
            .unwrap_or(repo_root)
    }

    fn catalog(&self) -> &Catalog {
        self.catalog.get_or_init(|| {
            let source = self.read(self.build_root().join(CATALOG_FILE));
            Catalog::of(&source.unwrap_or_default())
        })
    }
}

impl Around for GradleFiles<'_, '_> {
    fn is_build_file(&self) -> bool {
        self.is_build_file
    }

    /// The `rootProject.name` of the settings file beside it, or else the
    /// repository's directory, as Gradle does (issue #184).
    fn root_project(&self) -> Option<String> {
        let ctx = self.ctx;
        let repo_root = &ctx.parse_cfg.repo_root;
        self.settings_in(repo_root)
            .iter()
            .find_map(|path| root_project_name(&ctx.listed_source(path)?, Language::of(path)))
            .or_else(|| Some(repo_root.file_name()?.to_str()?.to_string()))
    }

    fn set_above(&self, key: &str) -> Option<String> {
        self.ctx.told_above(&BUILD_FILES, |path, source| {
            set_for_subprojects(source, Language::of(path), key)
        })
    }

    /// The one beside the build file comes before that of the root of the
    /// build. One in a directory between both counts for nothing (issue #310).
    fn property(&self, key: &str) -> Option<String> {
        let set_in = |directory: &Path| {
            let source = self.read(directory.join("gradle.properties"))?;
            properties::property(&source, key)
        };
        set_in(self.ctx.path.parent()?).or_else(|| set_in(self.build_root()))
    }

    fn libraries(&self, accessor: &str) -> Vec<String> {
        name_in_catalog(accessor)
            .map(|name| self.catalog().libraries(name))
            .unwrap_or_default()
    }

    fn plugin(&self, accessor: &str) -> Option<String> {
        let name = name_in_catalog(accessor)?;
        self.catalog().plugin(name)
    }
}
