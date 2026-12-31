//! What a Gradle build file takes from the files around it. Each is read only
//! when discovery lists it, and recorded as a dependency of the build file,
//! found or not: an edit of one indexes the build file again.

use std::path::PathBuf;

use super::FileCtx;
use super::languages::gradle::{
    Around, SETTINGS_FILES, extract_entities_gradle, root_project_name, set_for_subprojects,
};
use crate::models::ParsedEntity;

/// The entities of the build file `ctx` is of.
pub(super) fn entities_of(ctx: &FileCtx<'_>) -> Vec<ParsedEntity> {
    extract_entities_gradle(
        &ctx.source,
        &ctx.file_path,
        &ctx.parse_cfg.repo_name,
        &GradleFiles(ctx),
    )
}

/// The files around the build file of a [`FileCtx`].
struct GradleFiles<'c, 'a>(&'c FileCtx<'a>);

impl Around for GradleFiles<'_, '_> {
    /// The `rootProject.name` of the settings file beside it, or else the
    /// repository's directory, as Gradle does (issue #184).
    fn root_project(&self) -> Option<String> {
        let ctx = self.0;
        let repo_root = &ctx.parse_cfg.repo_root;
        let settings: Vec<PathBuf> = SETTINGS_FILES
            .iter()
            .map(|file| repo_root.join(file))
            .collect();
        ctx.run_files.record_dependencies(&ctx.file_path, &settings);
        settings
            .iter()
            .filter_map(|path| ctx.listed_source(path))
            .find_map(|settings| root_project_name(&settings))
            .or_else(|| Some(repo_root.file_name()?.to_str()?.to_string()))
    }

    fn set_above(&self, key: &str) -> Option<String> {
        self.0
            .told_above("build.gradle", |source| set_for_subprojects(source, key))
    }
}
