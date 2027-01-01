//! Which repository builds what a dependency is on (issue #296).
//!
//! A repository builds every artifact one of its manifests identifies: its own,
//! by which it is known, and those of its modules, the packages of a workspace
//! or the projects of a solution. This is the only place that chooses among
//! the repositories building one: indexing either side of a dependency and
//! `knot deps` all ask it, so none of them can tell another edge.

use std::collections::{BTreeMap, HashMap};

use super::{artifact_fqn, dependency_lookup_probes};
use crate::db::graph::{BuildDependencyRow, BuiltArtifact, RepoIdentity};

/// The directories holding the tests, the fixtures and the examples of a
/// repository.
const UNPUBLISHED_DIRECTORIES: [&str; 17] = [
    "test",
    "tests",
    "__tests__",
    "spec",
    "testdata",
    "test-data",
    "fixtures",
    "__fixtures__",
    "mocks",
    "__mocks__",
    "e2e",
    "example",
    "examples",
    "sample",
    "samples",
    "demo",
    "demos",
];

/// Whether `manifest`, a repo-relative path, is that of a fixture or of an
/// example. These are often named like a real package, whose place they must
/// not take, and what they depend on is no dependency of the repository (issue
/// #311).
pub(super) fn is_unpublished(manifest: &str) -> bool {
    let directories = manifest.rsplit_once('/').map_or("", |(path, _)| path);
    directories
        .split('/')
        .any(|name| UNPUBLISHED_DIRECTORIES.contains(&name.to_lowercase().as_str()))
}

/// How a repository builds an artifact. Among several, a dependency is on the
/// one that comes first here.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum BuiltAs {
    /// The repository is known by it.
    Itself,
    /// A module of it, whose manifest is that deep.
    Module { depth: usize },
    /// A module it does not publish: only its other modules can be on it.
    PrivateModule,
}

/// The repositories building each artifact, by the FQN of its identity
/// (`maven:qa.lib:lib-api`).
#[derive(Debug, Default)]
pub(crate) struct Builders(HashMap<String, BTreeMap<String, BuiltAs>>);

impl Builders {
    /// Those of the artifacts the repositories are known by, `identities`, and
    /// of the ones any of their manifests identifies, `artifacts`.
    pub(crate) fn of(
        identities: impl IntoIterator<Item = (String, RepoIdentity)>,
        artifacts: impl IntoIterator<Item = BuiltArtifact>,
    ) -> Self {
        let mut builders = Self::default();
        for (repo_name, known_as) in identities {
            let fqn = artifact_fqn(
                &known_as.build_system,
                &known_as.group_id,
                &known_as.artifact_id,
            );
            builders.add(fqn, repo_name, BuiltAs::Itself);
        }
        for artifact in artifacts {
            if is_unpublished(&artifact.file_path) {
                continue;
            }
            let built_as = if artifact.is_private {
                BuiltAs::PrivateModule
            } else {
                let depth = artifact.file_path.split('/').count();
                BuiltAs::Module { depth }
            };
            builders.add(artifact.fqn, artifact.repo_name, built_as);
        }
        builders
    }

    fn add(&mut self, fqn: String, repo_name: String, built_as: BuiltAs) {
        let of_artifact = self.0.entry(fqn).or_default();
        let known = of_artifact.entry(repo_name).or_insert(built_as);
        *known = built_as.min(*known);
    }

    /// The repositories building the artifact `fqn`, ordered by name.
    pub(crate) fn building(&self, fqn: &str) -> impl Iterator<Item = &str> {
        self.0
            .get(fqn)
            .into_iter()
            .flat_map(|repos| repos.keys().map(String::as_str))
    }

    /// The repository that the `dependency` declared by `consumer` is on:
    /// `consumer` when it builds it, even if others do, as a fork does. Else
    /// the one known by it, or the one that has it as a module, the shallowest
    /// first, then by name. When each was indexed does not matter.
    pub(crate) fn repository_of<'a>(
        &'a self,
        consumer: &'a str,
        dependency: &BuildDependencyRow,
    ) -> Option<&'a str> {
        let named = dependency_lookup_probes(dependency);
        let named = named.iter().enumerate();
        let builders = named.filter_map(|(place, (build_system, group_id, artifact_id))| {
            let fqn = artifact_fqn(build_system, group_id, artifact_id);
            Some((place, self.0.get(&fqn)?))
        });
        let builders: Vec<_> = builders.collect();
        if builders
            .iter()
            .any(|(_, repos)| repos.contains_key(consumer))
        {
            return Some(consumer);
        }
        builders
            .into_iter()
            .flat_map(|(place, repos)| {
                repos
                    .iter()
                    .map(move |(repo, built_as)| (*built_as, place, repo.as_str()))
            })
            .filter(|(built_as, ..)| *built_as != BuiltAs::PrivateModule)
            .min()
            .map(|(.., repo)| repo)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The builders of `artifacts`, each the repository, the FQN and the
    /// manifest of one, the repositories in `known` being known by the FQN
    /// they go with.
    fn builders(known: &[(&str, &str)], artifacts: &[(&str, &str, &str)]) -> Builders {
        let identities = known.iter().map(|(repo, fqn)| {
            let build_system = super::super::parse_build_system_from_fqn(fqn);
            let (group_id, artifact_id) = super::super::parse_artifact_identity(fqn, build_system);
            let identity = RepoIdentity {
                build_system: build_system.to_string(),
                group_id: group_id.to_string(),
                artifact_id: artifact_id.to_string(),
                version: "1.0".to_string(),
            };
            (repo.to_string(), identity)
        });
        let artifacts = artifacts.iter().map(|(repo, fqn, manifest)| BuiltArtifact {
            repo_name: repo.to_string(),
            fqn: fqn.trim_end_matches('!').to_string(),
            file_path: manifest.to_string(),
            // `npm:config!`: `"private": true`.
            is_private: fqn.ends_with('!'),
        });
        Builders::of(identities, artifacts)
    }

    fn dependency(language: &str, name: &str) -> BuildDependencyRow {
        BuildDependencyRow {
            name: name.to_string(),
            language: language.to_string(),
            manifests: Vec::new(),
        }
    }

    /// Issue #296: a dependency on any module of a repository is on it, in
    /// every build system.
    #[test]
    fn a_dependency_is_on_the_repository_of_the_module() {
        let builders = builders(
            &[
                ("mvn", "maven:qa.lib:lib-parent"),
                ("grid", "gradle:qa.grid:grid"),
                ("kit", "npm:kit-root"),
                ("net", "cargo:aa-first"),
                ("acme", "nuget:Acme.First"),
            ],
            &[
                ("mvn", "maven:qa.lib:lib-api", "lib-api/pom.xml"),
                ("grid", "gradle:qa.grid:core", "core/build.gradle"),
                ("kit", "npm:@qa/kit", "packages/kit/package.json"),
                ("net", "cargo:qa-net", "crates/net/Cargo.toml"),
                ("acme", "nuget:Acme.Net", "src/Net/Net.csproj"),
            ],
        );
        for (language, name, expected) in [
            ("xml", "qa.lib:lib-api:1.0", Some("mvn")),
            ("gradle", "implementation:qa.lib:lib-api:1.0", Some("mvn")),
            ("xml", "qa.lib:lib-parent:1.0", Some("mvn")),
            ("xml", "qa.grid:core:unknown", Some("grid")),
            ("gradle", "api:qa.grid:core", Some("grid")),
            ("json", "npm:@qa/kit:workspace:*", Some("kit")),
            ("toml", "qa-net:1", Some("net")),
            ("csproj", "nuget:Acme.Net:1.0.0", Some("acme")),
            // The same name in another ecosystem, or a longer one.
            ("toml", "core:1", None),
            ("xml", "qa.lib:lib-api-extra:1.0", None),
            ("json", "npm:kit:^1", None),
        ] {
            let dependency = dependency(language, name);
            assert_eq!(
                builders.repository_of("app", &dependency),
                expected,
                "{name}"
            );
        }
    }

    /// A dependency between two modules of a repository links nothing, even
    /// when a fork builds both too, known by one of them.
    #[test]
    fn the_modules_of_the_consumer_come_first() {
        let artifacts = [
            ("shop", "npm:config!", "tools/config/package.json"),
            ("shop", "maven:qa:api", "a/b/api/pom.xml"),
            ("fork", "maven:qa:api", "api/pom.xml"),
        ];
        let known = [("fork", "maven:qa:api"), ("other", "npm:config")];
        let builders = builders(&known, &artifacts);
        let api = dependency("xml", "qa:api:1.0");
        let config = dependency("json", "npm:config:workspace:*");
        assert_eq!(builders.repository_of("shop", &api), Some("shop"));
        assert_eq!(builders.repository_of("fork", &api), Some("fork"));
        assert_eq!(builders.repository_of("shop", &config), Some("shop"));
        // Another repository is on the one that publishes it.
        assert_eq!(builders.repository_of("app", &config), Some("other"));
        assert_eq!(
            builders.building("maven:qa:api").collect::<Vec<_>>(),
            ["fork", "shop"]
        );
    }

    /// The repository known by the artifact, then the shallowest module, then
    /// the first name: whatever the order they are read in.
    #[test]
    fn the_choice_among_repositories_does_not_depend_on_their_order() {
        let choose = |known: &[(&str, &str)], artifacts: &[(&str, &str, &str)]| {
            let api = dependency("xml", "qa:api:1.0");
            let mut backwards = artifacts.to_vec();
            backwards.reverse();
            let [one, other] = [artifacts, &backwards].map(|artifacts| {
                let found = builders(known, artifacts);
                found.repository_of("app", &api).map(str::to_string)
            });
            assert_eq!(one, other);
            one
        };
        let deep = ("aa-deep", "maven:qa:api", "libs/api/pom.xml");
        let shallow = ("shallow", "maven:qa:api", "api/pom.xml");
        let same = ("zz-same", "maven:qa:api", "core/pom.xml");
        let gradle = ("aa-gradle", "gradle:qa:api", "api/build.gradle");
        let found = |known: &[(&str, &str)], artifacts: &[(&str, &str, &str)]| {
            choose(known, artifacts).unwrap_or_default()
        };
        assert_eq!(found(&[], &[deep, shallow, same]), "shallow");
        assert_eq!(found(&[], &[deep, same]), "zz-same");
        assert_eq!(
            found(&[("zz-known", "maven:qa:api")], &[deep, shallow]),
            "zz-known"
        );
        // As deep, the build system Maven coordinates are of first.
        assert_eq!(found(&[], &[gradle, shallow]), "shallow");
        assert_eq!(found(&[], &[gradle, deep]), "aa-gradle");
        assert_eq!(choose(&[], &[]), None);
    }

    /// What a fixture, an example or a private package is named never stands
    /// for a dependency of another repository, unless the repository is known
    /// by it.
    #[test]
    fn a_fixture_builds_nothing_for_others() {
        let react = dependency("json", "npm:react:^19");
        for manifest in [
            "test/react/package.json",
            "packages/app/src/test/resources/package.json",
            "Examples/react/package.json",
            "a/__fixtures__/package.json",
        ] {
            assert!(is_unpublished(manifest), "{manifest}");
            let fixture = ("aa-tool", "npm:react", manifest);
            let alone = builders(&[], &[fixture]);
            assert_eq!(alone.repository_of("app", &react), None, "{manifest}");
            // Nor for one of the repository holding it.
            let real = ("ui", "npm:react", "packages/lib/react/package.json");
            let both = builders(&[], &[fixture, real]);
            assert_eq!(
                both.repository_of("aa-tool", &react),
                Some("ui"),
                "{manifest}"
            );
        }
        for manifest in [
            "package.json",
            "packages/testing/package.json",
            "latest/package.json",
            "contest/spec.d/package.json",
            "src/Acme.Test/Acme.Test.csproj",
        ] {
            assert!(!is_unpublished(manifest), "{manifest}");
        }
        let private = builders(
            &[],
            &[("tool", "npm:react!", "packages/react/package.json")],
        );
        assert_eq!(private.repository_of("app", &react), None);
        let known = builders(
            &[("tool", "npm:react")],
            &[("tool", "npm:react!", "test/react/package.json")],
        );
        assert_eq!(known.repository_of("app", &react), Some("tool"));
    }
}
