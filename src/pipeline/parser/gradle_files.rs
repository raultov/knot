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
use super::languages::properties;
use crate::models::ParsedEntity;

/// The entities of the build file `ctx` is of.
pub(super) fn entities_of(ctx: &FileCtx<'_>) -> Vec<ParsedEntity> {
    extract_entities_gradle(
        &ctx.source,
        &ctx.file_path,
        &ctx.parse_cfg.repo_name,
        &GradleFiles {
            ctx,
            catalog: OnceCell::new(),
        },
    )
}

/// The files around the build file `ctx` is of.
struct GradleFiles<'c, 'a> {
    ctx: &'c FileCtx<'a>,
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
    /// The `rootProject.name` of the settings file beside it, or else the
    /// repository's directory, as Gradle does (issue #184).
    fn root_project(&self) -> Option<String> {
        let ctx = self.ctx;
        let repo_root = &ctx.parse_cfg.repo_root;
        self.settings_in(repo_root)
            .iter()
            .filter_map(|path| ctx.listed_source(path))
            .find_map(|settings| root_project_name(&settings))
            .or_else(|| Some(repo_root.file_name()?.to_str()?.to_string()))
    }

    fn set_above(&self, key: &str) -> Option<String> {
        self.ctx
            .told_above("build.gradle", |source| set_for_subprojects(source, key))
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
