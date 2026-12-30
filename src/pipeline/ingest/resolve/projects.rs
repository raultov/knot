//! The projects of a repository, each of which may declare a type of its own
//! under the FQN of another's (issue #289).
//!
//! The FQNs of Java, Kotlin, Groovy and C# hold the package or the namespace,
//! not the project: `com.qa.Service` may be a class of `billing` and another
//! one of `orders`. Code means the one its own project declares, or else the
//! one of the nearest project by its directories. A project is what the
//! directory of a `.csproj` holds in C#, whose files may each declare a part
//! of a class, and what the one named `src` does in the other languages.

use std::borrow::Cow;
use std::cmp::Reverse;
use std::collections::{HashMap, HashSet};

use uuid::Uuid;

use super::context::ResolutionContext;
use crate::db::graph::Member;
use crate::models::LanguageFamily;
use crate::pipeline::files::{shared_directories, sources_directory};

/// A type, as code of the file `from` sees it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct SeenType<'a> {
    /// Its FQN, or the name written for one that no loaded repository
    /// declares.
    pub(crate) fqn: &'a str,
    pub(crate) from: &'a str,
}

impl<'a> SeenType<'a> {
    /// The type `fqn` that some loaded repository declares.
    pub(super) fn indexed(
        fqn: &str,
        from: &'a str,
        ctx: &'a ResolutionContext<'_>,
    ) -> Option<Self> {
        let (fqn, _) = ctx.fqn_to_uuid.get_key_value(fqn)?;
        Some(Self { fqn, from })
    }

    /// The same type for code of `file`, which has it through that of `from`.
    /// A class path holds one class of each FQN, that of the own project if it
    /// declares one, whatever class names it (`actual` in Kotlin), while what a
    /// project of C# names stays the same for those using it.
    pub(super) fn through(self, file: &'a str, ctx: &'a ResolutionContext<'_>) -> Self {
        let is_shared = || {
            let first = ctx.fqn_to_uuid.get(self.fqn);
            first.is_some_and(|uuid| ctx.projects.is_shared(uuid))
        };
        let is_jvm = LanguageFamily::of_file(file) == Some(LanguageFamily::Jvm);
        if is_jvm && self.from != file && is_shared() && ctx.projects.declare(self, file, ctx) {
            return Self { from: file, ..self };
        }
        self
    }
}

/// The project a file is in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Project<'a> {
    directory: &'a str,
    /// Whether the file is under no `.csproj`: any project may link it.
    is_loose: bool,
}

impl Project<'_> {
    /// How near `other` is to the code of this project.
    fn nearness_of(&self, other: Project<'_>) -> usize {
        if self.directory == other.directory {
            usize::MAX
        } else {
            shared_directories(self.directory, other.directory)
        }
    }
}

/// One of those declaring a type that several do.
#[derive(Debug)]
struct Declaring {
    directory: String,
    is_loose: bool,
}

impl Declaring {
    fn project(&self) -> Project<'_> {
        Project {
            directory: &self.directory,
            is_loose: self.is_loose,
        }
    }
}

#[derive(Debug, Default)]
pub(crate) struct Projects {
    /// The directories holding a `.csproj`.
    of_csharp: HashSet<String>,
    /// Those declaring each type that several do.
    declaring: Vec<Vec<Declaring>>,
    /// What those types are and hold: the type, and which of the projects
    /// declaring it has the entity, by their places in `declaring`.
    shared: HashMap<Uuid, (usize, usize)>,
}

impl Projects {
    /// The projects of the repository holding `files`, without the types they
    /// declare.
    pub(crate) fn of_files<'f>(files: impl Iterator<Item = &'f str>) -> Self {
        let directory = |file: &'f str| match file.strip_suffix(".csproj")?.rsplit_once('/') {
            Some((directory, _)) => Some(directory),
            None => Some(""),
        };
        Self {
            of_csharp: files.filter_map(directory).map(str::to_string).collect(),
            ..Self::default()
        }
    }

    /// The same with their types: `types` gives the files declaring each FQN
    /// that several entities have, and `entities` every entity, with its FQN
    /// and its file.
    pub(super) fn with_types<'e>(
        mut self,
        types: impl Iterator<Item = (&'e str, Vec<&'e str>)>,
        entities: impl Iterator<Item = (&'e Uuid, &'e str, &'e str)>,
    ) -> Self {
        let mut by_fqn: HashMap<&str, usize> = HashMap::new();
        let mut declaring_files: HashSet<&str> = HashSet::new();
        for (fqn, files) in types {
            let mut projects: Vec<Declaring> = Vec::new();
            for file in files
                .iter()
                .filter(|file| LanguageFamily::has_types_by_project(file))
            {
                let own = self.project_of(file);
                if projects.iter().all(|known| known.project() != own) {
                    projects.push(Declaring {
                        directory: own.directory.to_string(),
                        is_loose: own.is_loose,
                    });
                }
            }
            if projects.len() > 1 {
                by_fqn.insert(fqn, self.declaring.len());
                self.declaring.push(projects);
                declaring_files.extend(files);
            }
        }
        for (uuid, fqn, file) in entities {
            if !declaring_files.contains(file) {
                continue;
            }
            // Of a type nested in another, the outer one is in the same files.
            let mut paths = fqn.match_indices('.').map(|(end, _)| &fqn[..end]);
            let outermost = paths.find_map(|path| by_fqn.get(path));
            let Some(&shared) = outermost.or_else(|| by_fqn.get(fqn)) else {
                continue;
            };
            let own = self.project_of(file);
            let mut declaring = self.declaring[shared].iter();
            if let Some(project) = declaring.position(|known| known.project() == own) {
                self.shared.insert(*uuid, (shared, project));
            }
        }
        self
    }

    fn project_of<'f>(&self, file: &'f str) -> Project<'f> {
        let around = file.rsplit_once('/').map_or("", |(around, _)| around);
        let (directory, is_loose) = if LanguageFamily::of_file(file) != Some(LanguageFamily::CSharp)
        {
            (sources_directory(file).unwrap_or(around), false)
        } else if self.of_csharp.is_empty() {
            ("", false)
        } else {
            let mut directories = std::iter::successors(Some(around), |directory| {
                let outer = directory.rsplit_once('/').map(|(outer, _)| outer);
                outer.or_else(|| (!directory.is_empty()).then_some(""))
            });
            match directories.find(|directory| self.of_csharp.contains(*directory)) {
                Some(directory) => (directory, false),
                None => (around, true),
            }
        };
        Project {
            directory,
            is_loose,
        }
    }

    /// The directory of the project the C# file `file` is in, `None` when it is
    /// under no `.csproj`.
    pub(super) fn csharp_project_of<'f>(&self, file: &'f str) -> Option<&'f str> {
        let project = self.project_of(file);
        (!project.is_loose).then_some(project.directory)
    }

    /// The members `uuids` of the file `file`, each with the files that may
    /// declare its type: its own for a class of Java, Kotlin or Groovy, those
    /// of the project for one of C#, which may be written in parts, and any
    /// for a type of another language.
    pub(crate) fn members<'f>(
        &self,
        file: &'f str,
        uuids: impl IntoIterator<Item = String> + 'f,
    ) -> impl Iterator<Item = Member> + 'f {
        let under = |directory: &str| match directory {
            "" => String::new(),
            _ => format!("{directory}/"),
        };
        let mut apart = Vec::new();
        let within = match LanguageFamily::of_file(file) {
            Some(LanguageFamily::Jvm) => file.to_string(),
            Some(LanguageFamily::CSharp) => {
                self.csharp_project_of(file)
                    .map_or_else(String::new, |own| {
                        let within = under(own);
                        let others = self.of_csharp.iter().filter(|directory| *directory != own);
                        apart = others
                            .map(|directory| under(directory))
                            .filter(|directory| directory.starts_with(&within))
                            .collect();
                        within
                    })
            }
            _ => String::new(),
        };
        uuids.into_iter().map(move |uuid| Member {
            uuid,
            within: within.clone(),
            apart: apart.clone(),
        })
    }

    /// Whether several projects declare the type that the entity is, or is in.
    pub(super) fn is_shared(&self, uuid: &Uuid) -> bool {
        self.shared.contains_key(uuid)
    }

    /// Whether the project of `file` declares the type `class`.
    pub(super) fn declare(
        &self,
        class: SeenType<'_>,
        file: &str,
        ctx: &ResolutionContext<'_>,
    ) -> bool {
        let nearest = ctx.declared_as(class.fqn, file).next();
        let declaring = nearest.and_then(|uuid| ctx.file_of(&uuid));
        declaring.is_some_and(|declaring| self.are_together(declaring, file))
    }

    /// Whether `a` and `b` are files of one project.
    pub(super) fn are_together(&self, a: &str, b: &str) -> bool {
        self.project_of(a) == self.project_of(b)
    }

    /// Whether code of `own` means what `uuid` is when it names it: not when
    /// its type is one that `own`, or a project nearer to it, declares too.
    fn is_seen(&self, uuid: &Uuid, own: Project<'_>) -> bool {
        let Some(&(shared, project)) = self.shared.get(uuid) else {
            return true;
        };
        let declaring = &self.declaring[shared];
        let project = &declaring[project];
        let others = declaring.iter().filter(|project| !project.is_loose);
        let nearest = others.map(|other| own.nearness_of(other.project())).max();
        project.is_loose || Some(own.nearness_of(project.project())) == nearest
    }

    /// Those of `uuids` that code of `file` means when it names them.
    pub(super) fn seen_from<'u>(&self, uuids: Cow<'u, [Uuid]>, file: &str) -> Cow<'u, [Uuid]> {
        let is_told_apart = !self.shared.is_empty() && LanguageFamily::has_types_by_project(file);
        if !is_told_apart || !uuids.iter().any(|uuid| self.is_shared(uuid)) {
            return uuids;
        }
        let own = self.project_of(file);
        if uuids.iter().all(|uuid| self.is_seen(uuid, own)) {
            return uuids;
        }
        let seen = uuids.iter().filter(|uuid| self.is_seen(uuid, own));
        Cow::Owned(seen.copied().collect())
    }

    /// `uuids`, in the files `file_of` tells, the nearest to `file` first. The
    /// parts of a class of C# keep their order.
    pub(super) fn nearest_first<'u, 'f>(
        &self,
        uuids: Cow<'u, [Uuid]>,
        file: &str,
        file_of: impl Fn(&Uuid) -> Option<&'f str>,
    ) -> Cow<'u, [Uuid]> {
        let [first, rest @ ..] = uuids.as_ref() else {
            return uuids;
        };
        let of_first = file_of(first);
        if rest.iter().all(|uuid| file_of(uuid) == of_first)
            || !LanguageFamily::has_types_by_project(file)
        {
            return uuids;
        }
        let own = self.project_of(file);
        let is_csharp = LanguageFamily::of_file(file) == Some(LanguageFamily::CSharp);
        let mut uuids = uuids.into_owned();
        uuids.sort_by_cached_key(|uuid| {
            // Those of a dependency, whose files are not known, come last.
            let nearness = file_of(uuid).map(|declaring| {
                let project = self.project_of(declaring);
                let shared = (!is_csharp).then(|| shared_directories(declaring, file));
                (own.nearness_of(project), !project.is_loose, shared)
            });
            Reverse(nearness)
        });
        Cow::Owned(uuids)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn files_are_in_the_project_around_them() {
        let csproj = ["src/App/App.csproj", "src/App/Plugin/Plugin.csproj"];
        let projects = Projects::of_files(csproj.into_iter());
        for (file, directory, is_loose) in [
            ("src/App/Page.cs", "src/App", false),
            ("src/App/Models/Page.cs", "src/App", false),
            ("src/App/Plugin/Page.cs", "src/App/Plugin", false),
            ("src/Application/Page.cs", "src/Application", true),
            ("Page.cs", "", true),
            ("orders/src/main/java/qa/Page.java", "orders/src", false),
            (
                "orders/src/it/one/src/Page.kt",
                "orders/src/it/one/src",
                false,
            ),
            ("src/Page.groovy", "src", false),
            ("orders/qa/Page.java", "orders/qa", false),
            ("Page.java", "", false),
        ] {
            let project = projects.project_of(file);
            assert_eq!(project.directory, directory, "{file}");
            assert_eq!(project.is_loose, is_loose, "{file}");
        }
        assert!(projects.are_together("src/App/A.cs", "src/App/Models/B.cs"));
        assert!(!projects.are_together("src/App/A.cs", "src/App/Plugin/B.cs"));
        // A `.csproj` at the root, or none, make one project of a repository.
        for csproj in [vec!["App.csproj"], vec![]] {
            let projects = Projects::of_files(csproj.into_iter());
            let project = projects.project_of("Assets/Scripts/Player.cs");
            assert_eq!((project.directory, project.is_loose), ("", false));
        }
    }

    /// A member is linked to the parts of its type that its project holds.
    #[test]
    fn the_types_of_members_are_in_their_projects() {
        let csproj = ["src/App/App.csproj", "src/App/Plugin/Plugin.csproj"];
        let projects = Projects::of_files(csproj.into_iter());
        let of_root = Projects::of_files(["App.csproj", "Tests/Tests.csproj"].into_iter());
        let of_none = Projects::of_files(std::iter::empty());
        for (projects, file, within, apart) in [
            (
                &projects,
                "src/App/Page.cs",
                "src/App/",
                vec!["src/App/Plugin/"],
            ),
            (
                &projects,
                "src/App/Plugin/Page.cs",
                "src/App/Plugin/",
                vec![],
            ),
            (&projects, "shared/Page.cs", "", vec![]),
            (&of_root, "Models/Page.cs", "", vec!["Tests/"]),
            (&of_none, "Models/Page.cs", "", vec![]),
            (&projects, "a/src/Page.kt", "a/src/Page.kt", vec![]),
            (&projects, "a/src/page.rs", "", vec![]),
        ] {
            let members = projects.members(file, ["1".to_string(), "2".to_string()]);
            let expected = ["1", "2"].map(|uuid| Member {
                uuid: uuid.to_string(),
                within: within.to_string(),
                apart: apart.iter().map(|other| other.to_string()).collect(),
            });
            assert_eq!(members.collect::<Vec<_>>(), expected, "{file}");
        }
    }

    #[test]
    fn the_types_of_the_own_project_are_seen_alone() {
        let files = [
            "a/src/qa/Service.java",
            "b/src/qa/Service.java",
            "b/src/qa/Page.java",
            "c/x/src/qa/Service.java",
        ];
        let uuids: Vec<Uuid> = files.iter().map(|_| Uuid::new_v4()).collect();
        let fqns = ["qa.Service", "qa.Service.save", "qa.Page", "qa.Service"];
        let entities = uuids.iter().zip(fqns).zip(files);
        let projects = Projects::of_files(files.into_iter()).with_types(
            [("qa.Service", vec![files[0], files[1], files[3]])].into_iter(),
            entities.map(|((uuid, fqn), file)| (uuid, fqn, file)),
        );
        let seen = |from: &str| -> Vec<usize> {
            let seen = projects.seen_from(Cow::Borrowed(&uuids), from);
            let place = |uuid: &Uuid| uuids.iter().position(|other| other == uuid);
            seen.iter().filter_map(place).collect()
        };
        assert_eq!(seen("b/src/qa/Other.java"), [1, 2]);
        assert_eq!(seen("c/y/src/qa/Other.java"), [2, 3]);
        assert_eq!(seen("d/src/qa/Other.java"), [0, 1, 2, 3]);
        assert_eq!(seen("d/src/qa/other.ts"), [0, 1, 2, 3]);

        let file_of = |uuid: &Uuid| {
            let place = uuids.iter().position(|other| other == uuid)?;
            Some(files[place])
        };
        let nearest = projects.nearest_first(Cow::Borrowed(&uuids), "c/y/src/A.java", file_of);
        assert_eq!(nearest[0], uuids[3]);
    }
}
