mod dialect;
mod lexer;
mod vcc;
mod vcl;
mod vtc;

pub(crate) use vcc::extract_entities_vcc;
pub(crate) use vcl::extract_entities_vcl;
pub(crate) use vtc::extract_entities_vtc;

use crate::models::{EntityKind, ParsedEntity};

/// Suffix of the name of a built-in sub's aggregator entity.
const AGGREGATOR_SUFFIX: &str = "_aggregator";

/// What every file defining a built-in sub depends on: the VCL and VTC
/// files of the repository, wherever they are (see
/// `crate::pipeline::state::FileDependencies`). An aggregator spans those
/// files and belongs to the first of them, so a run that parsed only some
/// would leave two aggregators, or none once the owner is deleted
/// (issue #114); they are re-parsed together instead.
const AGGREGATED_FILES: [&str; 2] = ["**/*.vcl", "**/*.vtc"];

fn is_builtin_sub_part(entity: &ParsedEntity) -> bool {
    entity.kind == EntityKind::VclBuiltinSub && !entity.name.ends_with(AGGREGATOR_SUFFIX)
}

/// For each file defining a built-in sub, the files its aggregators are
/// built from ([`AGGREGATED_FILES`]).
pub(crate) fn aggregator_dependencies(
    entities: &[ParsedEntity],
) -> crate::pipeline::state::FileDependencies {
    entities
        .iter()
        .filter(|e| is_builtin_sub_part(e))
        .map(|e| {
            (
                e.file_path.clone(),
                AGGREGATED_FILES.iter().map(|f| f.to_string()).collect(),
            )
        })
        .collect()
}

/// Post-process: emit one synthetic aggregator entity per built-in sub name
/// across all parsed VCL/VTC files in a repo.
///
/// Each aggregator gets:
/// - `name` = `<sub_name>_aggregator`
/// - `kind` = `VclBuiltinSub`
/// - `fqn` = `vcl:<repo>:<sub_name>`
/// - `file_path` = the lexicographically first file containing the sub
///   (matches `discover_files` sort order at `src/pipeline/input.rs:184`)
///
/// Must be called after all VCL/VTC files in the repo have been parsed.
/// Calling it again replaces the aggregators instead of adding a second set.
pub(crate) fn aggregate_varnish_builtin_subs(entities: &mut Vec<ParsedEntity>, repo_name: &str) {
    use std::collections::BTreeMap;

    entities
        .retain(|e| !(e.kind == EntityKind::VclBuiltinSub && e.name.ends_with(AGGREGATOR_SUFFIX)));

    // Group indices by sub name, sorted by file_path for deterministic first-file selection.
    let mut groups: BTreeMap<String, Vec<(String, usize)>> = BTreeMap::new();
    for (i, e) in entities.iter().enumerate() {
        if is_builtin_sub_part(e) {
            groups
                .entry(e.name.clone())
                .or_default()
                .push((e.file_path.clone(), i));
        }
    }

    for (sub_name, mut entries) in groups {
        entries.sort_by(|a, b| a.0.cmp(&b.0));
        let first_file = entries[0].0.clone();

        let aggregator = ParsedEntity::new(
            format!("{sub_name}{AGGREGATOR_SUFFIX}"),
            EntityKind::VclBuiltinSub,
            format!("vcl:{}:{}", repo_name, sub_name),
            Some(format!("sub {}", sub_name)),
            Some("Aggregator for multi-part built-in sub".to_string()),
            "vcl",
            first_file,
            0,
            0,
            None,
            repo_name,
        );
        entities.push(aggregator);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn builtin_sub(name: &str, file: &str) -> ParsedEntity {
        ParsedEntity::new(
            name,
            EntityKind::VclBuiltinSub,
            format!("vcl:repo:{file}:{name}"),
            None,
            None,
            "vcl",
            file,
            1,
            2,
            None,
            "repo",
        )
    }

    fn aggregators(entities: &[ParsedEntity]) -> Vec<(&str, &str)> {
        entities
            .iter()
            .filter(|e| e.name.ends_with(AGGREGATOR_SUFFIX))
            .map(|e| (e.name.as_str(), e.file_path.as_str()))
            .collect()
    }

    /// Issue #114: one aggregator per built-in sub, owned by the first file
    /// defining it, also when the pass runs twice over the same entities.
    #[test]
    fn test_aggregation_is_idempotent() {
        let mut entities = vec![
            builtin_sub("vcl_recv", "b.vcl"),
            builtin_sub("vcl_recv", "a.vcl"),
            builtin_sub("vcl_deliver", "b.vcl"),
        ];
        let expected = [
            ("vcl_deliver_aggregator", "b.vcl"),
            ("vcl_recv_aggregator", "a.vcl"),
        ];
        aggregate_varnish_builtin_subs(&mut entities, "repo");
        assert_eq!(aggregators(&entities), expected);
        aggregate_varnish_builtin_subs(&mut entities, "repo");
        assert_eq!(aggregators(&entities), expected);
        assert_eq!(entities.len(), 5);
    }

    /// Issue #114: every file defining a built-in sub depends on the VCL
    /// and VTC files of the repository, so they are re-parsed together and
    /// the aggregator is rebuilt from all its parts.
    #[test]
    fn test_files_with_builtin_subs_depend_on_every_varnish_file() {
        let mut entities = vec![builtin_sub("vcl_recv", "a.vcl")];
        let mut plain = builtin_sub("helper", "lib.vcl");
        plain.kind = EntityKind::VclSubroutine;
        entities.push(plain);
        aggregate_varnish_builtin_subs(&mut entities, "repo");

        let dependencies = aggregator_dependencies(&entities);
        assert_eq!(dependencies.len(), 1);
        let patterns: Vec<&str> = dependencies["a.vcl"].iter().map(String::as_str).collect();
        assert_eq!(patterns, ["**/*.vcl", "**/*.vtc"]);
    }
}
