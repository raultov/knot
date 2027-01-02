//! What the files of Varnish use and call.

use super::super::test_utils::{lined_edges_of_tree, located_edges_of_tree};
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

const VMODS: &str = "
=== vmods/vmod_qatools.vcc
$Module qatools 3 \"QA tools\"
$Function VOID note(STRING msg)
$Function BOOL sane(STRING name)
$Function STRING lower(STRING s, INT max = 10)
$Object pool(INT size = 1)
$Method BACKEND .backend()
=== vmods/vmod_other.vcc
$Module other 3 \"Another one\"
$Function VOID log(STRING msg)
$Function VOID note(STRING msg)
$Object ring()
$Method BACKEND .backend()
";

/// What the file `caller` of `program` calls, of itself and of the [`VMODS`], as
/// `<caller> -> <FQN>`.
fn called_by(caller: &str, program: &str) -> Vec<String> {
    let tree = VMODS.to_string() + program;
    let calls = edges(&tree, &RelationshipType::Calls);
    let of_caller = calls.iter().filter_map(|call| {
        let (name, called) = call
            .strip_prefix(caller)?
            .strip_prefix('#')?
            .split_once(" -> ")?;
        let (_, called) = called.split_once('#')?;
        Some(format!("{name} -> {called}"))
    });
    let mut calls: Vec<String> = of_caller.collect();
    calls.sort();
    calls
}

/// Issue #318: what an `if` holds, its condition or its body, called nothing,
/// and a function was taken by its name alone from any VMOD.
#[test]
fn vmods_are_called_from_any_statement() {
    let program = "
=== main.vcl
vcl 4.1;
import std;
import qatools;
import other as misc from \"/usr/lib/varnish/vmods/libvmod_other.so\";
sub purge { misc.note(\"purge\"); }
sub top { qatools.note(\"x\"); }
sub body { if (req.url) { /* y */ qatools.note(\"y\"); } }
sub otherwise {
    if (req.url) { unset req.http.a; } elsif (req.http.b) { call purge; } else { misc.log(\"z\"); }
}
sub condition {
    if (req.http.a && !qatools.sane(\"z\")) { return (synth(404, qatools.lower(\"NO\", 2))); }
}
sub added { set beresp.ttl += qatools.lower(\"1s\"); }
sub nested {
    set req.http.a = \"a\" + regsub(qatools.lower(req.url), \"a\", \"b\");
    std.log(qatools.lower({\"qatools.note(\"}));
    missing.note(\"n\");
}
sub vcl_init {
    new all = qatools.pool(2);
    new one = misc.ring();
}
sub vcl_recv {
    if (req.restarts == 0) { set req.backend_hint = all.backend(); }
    else { set req.backend_hint = one.backend(); }
}
";
    assert_eq!(
        called_by("main.vcl", program),
        [
            "added -> vcc:qatools::lower",
            "body -> vcc:qatools::note",
            "condition -> vcc:qatools::lower",
            "condition -> vcc:qatools::sane",
            "nested -> vcc:qatools::lower",
            "otherwise -> purge",
            "otherwise -> vcc:other::log",
            "purge -> vcc:other::note",
            "top -> vcc:qatools::note",
            "vcl_init -> vcc:other::ring",
            "vcl_init -> vcc:qatools::pool",
            "vcl_recv -> vcc:other::ring::backend",
            "vcl_recv -> vcc:qatools::pool::backend",
        ]
    );
}

/// The ACL of that name was called, when declared before the subroutine.
#[test]
fn a_call_is_of_a_subroutine() {
    let tree = "
=== main.vcl
acl purge { \"127.0.0.1\"; }
sub purge { }
sub vcl_recv { if (client.ip ~ purge) { call purge; } }
";
    let edges = |rel_type| lined_edges_of_tree(tree, &rel_type);
    let to_line = |line| {
        let purge = format!("main.vcl:{line}#vcl:probe:purge");
        [format!("main.vcl:3#vcl:probe:vcl_recv -> {purge}")]
    };
    assert_eq!(edges(RelationshipType::UsesAcl), to_line(1));
    assert_eq!(edges(RelationshipType::Calls), to_line(2));
}

/// A file calls the VMODs that another one of the program imports, and the
/// objects that it makes.
#[test]
fn vmods_are_called_by_the_names_another_file_gives_them() {
    let program = "
=== dev/init.vcl
import other;
sub vcl_init { new cluster = other.ring(); }
=== prod/default.vcl
vcl 4.1;
include \"init.vcl\";
sub vcl_recv {
    tools.note(\"a\");
    other.note(\"b\");
    set req.backend_hint = cluster.backend();
}
=== prod/init.vcl
import qatools as tools;
sub vcl_init { new cluster = tools.pool(); }
";
    assert_eq!(
        called_by("prod/default.vcl", program),
        [
            "vcl_recv -> vcc:other::note",
            "vcl_recv -> vcc:qatools::note",
            "vcl_recv -> vcc:qatools::pool::backend",
        ]
    );
}

/// An import was one of itself.
#[test]
fn an_import_is_of_the_vmod() {
    let tree = VMODS.to_string() + "=== main.vcl\nimport std;\nimport qatools as tools;\n";
    assert_eq!(
        edges(&tree, &RelationshipType::ImportsVmod),
        ["main.vcl#import:qatools -> vmods/vmod_qatools.vcc#vcc:qatools"]
    );
}
