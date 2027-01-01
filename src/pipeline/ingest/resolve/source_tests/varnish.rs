//! What the files of Varnish use and call.

use super::super::test_utils::located_edges_of_tree;
use crate::models::RelationshipType;

/// The edges of type `rel_type` of `tree`, as `<file>#<name> -> <file>#<name>`.
fn edges(tree: &str, rel_type: &RelationshipType) -> Vec<String> {
    let edges = located_edges_of_tree(tree, rel_type);
    let named = edges.iter().map(|edge| edge.replace("#vcl:probe:", "#"));
    named.collect()
}

/// Issue #316: what an included file declares was used by that file alone. The
/// name after `~` is that of an ACL, and a probe and a backend may share theirs.
#[test]
fn what_another_file_declares_is_used() {
    let tree = "
=== shared.vcl
vcl 4.1;
acl purgers { \"127.0.0.1\"; }
probe health { .url = \"/\"; }
backend tunnel { .host = \"10.0.0.1\"; }
=== default.vcl
vcl 4.1;
include \"shared.vcl\";
acl localnet { \"10.0.0.0\"/8; }
backend health { .host = \"10.0.0.2\"; .via = tunnel; .probe = health; }
backend other { .host = \"10.0.0.3\"; .probe = { .url = \"/\"; } }
sub purgers { }
sub vcl_recv {
    if (client.ip ~ localnet) { return (pass); }
    elseif (!client.ip ~ /* those of */ purgers) { return (hash); }
    set req.backend_hint = health;
}
sub vcl_deliver {
    if (req.url ~ \"purgers\" || client.ip ~ missing) { return (deliver); }
}
";
    assert_eq!(
        edges(tree, &RelationshipType::UsesAcl),
        [
            "default.vcl#vcl_recv -> default.vcl#localnet",
            "default.vcl#vcl_recv -> shared.vcl#purgers"
        ]
    );
    assert_eq!(
        edges(tree, &RelationshipType::UsesProbe),
        ["default.vcl#health -> shared.vcl#health"]
    );
    assert_eq!(
        edges(tree, &RelationshipType::UsesBackend),
        [
            "default.vcl#health -> shared.vcl#tunnel",
            "default.vcl#vcl_recv -> default.vcl#health"
        ]
    );
}

/// Two programs of one repository declare an ACL and a backend of one name.
#[test]
fn the_declaration_of_the_same_program_is_used() {
    let program = |directory: &str| {
        format!(
            "
=== {directory}/shared.vcl
acl purgers {{ \"127.0.0.1\"; }}
backend web {{ .host = \"10.0.0.1\"; }}
=== {directory}/sites/default.vcl
vcl 4.1;
include \"shared.vcl\";
sub vcl_recv {{
    if (client.ip !~ purgers) {{ return (pass); }}
    set req.backend_hint = web;
}}
"
        )
    };
    let tree = program("dev") + &program("prod");
    let used = |name: &str| {
        ["dev", "prod"].map(|directory| {
            format!("{directory}/sites/default.vcl#vcl_recv -> {directory}/shared.vcl#{name}")
        })
    };
    assert_eq!(edges(&tree, &RelationshipType::UsesAcl), used("purgers"));
    assert_eq!(edges(&tree, &RelationshipType::UsesBackend), used("web"));
}
