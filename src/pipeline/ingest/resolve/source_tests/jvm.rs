//! Java, Kotlin and Groovy.

use super::super::test_utils::{edges_of_repo, edges_of_tree, lined_edges_of_tree};
use super::calls;
use crate::models::RelationshipType;

/// Issue #221: `super.m()` calls the method of the nearest superclass
/// declaring it, never the override around it.
#[test]
fn java_super_calls_start_above_the_class() {
    let files = [
        (
            "qa/Base.java",
            "package qa;\n\npublic class Base {\n    public void save() {}\n}\n",
        ),
        (
            "qa/Middle.java",
            "package qa;\n\npublic class Middle extends Base {\n}\n",
        ),
        (
            "qa/Left.java",
            "package qa;\n\npublic interface Left {\n    default void save() {}\n}\n",
        ),
        (
            "qa/Task.java",
            "package qa;\n\npublic class Task {\n    void save() {}\n}\n",
        ),
        (
            "qa/Doc.java",
            "package qa;\n\npublic class Doc extends Middle implements Left {\n    \
             @Override\n    public void save() {\n        super.save();\n    }\n\n    \
             void other() {\n        super.save();\n    }\n\n    \
             void reference() {\n        run(super::save);\n    }\n\n    \
             void ofInterface() {\n        Left.super.save();\n    }\n\n    \
             void ofClass() {\n        Doc.super.save();\n    }\n\n    \
             void anonymous() {\n        run(new Task() {\n            void save() {\n                super.save();\n            }\n        });\n    }\n\n    \
             void anonymousOfClass() {\n        run(new Task() {\n            void go() {\n                Doc.super.save();\n            }\n        });\n    }\n\n    \
             class Inner extends Task {\n        \
             void ofInner() {\n            super.save();\n        }\n\n        \
             void ofOuter() {\n            Doc.super.save();\n        }\n\n        \
             void ofQualified() {\n            qa.Doc.super.save();\n        }\n    }\n}\n",
        ),
        (
            "qa/other/Memo.java",
            "package qa.other;\n\npublic interface Memo {\n    default void save() {}\n}\n",
        ),
        (
            "qa/Memo.java",
            "package qa;\n\npublic class Memo extends Base implements qa.other.Memo {\n    \
             public void save() {}\n\n    \
             void ofNamesake() {\n        qa.other.Memo.super.save();\n    }\n}\n",
        ),
        // The class of a member written on its line is unknown.
        (
            "qa/Line.java",
            "package qa;\n\npublic class Line implements Left { void ofLine() { Left.super.save(); } }\n",
        ),
    ];
    assert_eq!(
        calls(&files),
        [
            "anonymous -> qa.Task",
            "anonymous -> qa.Task.save",
            "anonymousOfClass -> qa.Base.save",
            "anonymousOfClass -> qa.Task",
            "go -> qa.Base.save",
            "ofClass -> qa.Base.save",
            "ofInner -> qa.Task.save",
            "ofInterface -> qa.Left.save",
            "ofLine -> qa.Left.save",
            "ofNamesake -> qa.other.Memo.save",
            "ofOuter -> qa.Base.save",
            "ofQualified -> qa.Base.save",
            "other -> qa.Base.save",
            "reference -> qa.Base.save",
            "save -> qa.Base.save",
            "save -> qa.Task.save",
        ]
    );
}

/// Issue #221: a `super` call whose superclass is not indexed is bound to
/// nothing: neither to a same-named class of another package, nor to its
/// parents, nor to an interface of the class.
#[test]
fn a_java_super_call_without_an_indexed_target_is_unbound() {
    let files = [
        (
            "qa/Doc.java",
            "package qa;\n\nimport android.app.Activity;\n\npublic class Doc extends Activity implements Named {\n    \
             public String toString() {\n        return super.toString();\n    }\n\n    \
             public void onCreate() {\n        super.onCreate();\n    }\n}\n",
        ),
        (
            "qa/Named.java",
            "package qa;\n\npublic interface Named {\n    String toString();\n}\n",
        ),
        (
            "qa/Page.java",
            "package qa;\n\npublic class Page {\n    \
             public String toString() {\n        return super.toString();\n    }\n}\n",
        ),
        (
            "other/Page.java",
            "package other;\n\npublic class Page extends Text {\n}\n",
        ),
        (
            "other/Text.java",
            "package other;\n\npublic class Text {\n    \
             public String toString() {\n        return \"\";\n    }\n}\n",
        ),
        (
            "other/Activity.java",
            "package other;\n\npublic class Activity {\n    public void onCreate() {}\n}\n",
        ),
    ];
    assert!(calls(&files).is_empty(), "{:?}", calls(&files));
}

/// Issue #227: `super` in Kotlin, plain, with a supertype or with a label.
#[test]
fn kotlin_super_calls_start_above_the_class() {
    let files = [
        (
            "qa/Base.kt",
            "package qa\n\nopen class Base {\n    open fun save() {}\n}\n",
        ),
        (
            "qa/Left.kt",
            "package qa\n\ninterface Left {\n    fun save() {}\n    fun load() {}\n    override fun toString(): String\n}\n",
        ),
        (
            "qa/Right.kt",
            "package qa\n\ninterface Right {\n    fun save() {}\n}\n",
        ),
        (
            "qa/Page.kt",
            "package qa\n\nclass Page : Base(), Left {\n    \
             override fun save() {\n        super.save()\n    }\n\n    \
             fun ofClass() {\n        super<Base>.save()\n    }\n\n    \
             fun ofInterface() {\n        super<Left>.save()\n    }\n\n    \
             fun literal() {\n        run(object : Right {\n            override fun save() {\n                super.save()\n            }\n        })\n    }\n\n    \
             inner class Row : Right {\n        fun ofOuter() {\n            super@Page.save()\n        }\n    }\n}\n",
        ),
        (
            "qa/Both.kt",
            "package qa\n\nclass Both : Left, Right {\n    \
             override fun load() {\n        super.load()\n    }\n\n    \
             fun ofRight() {\n        super<Right>.save()\n    }\n\n    \
             override fun toString(): String {\n        return super.toString()\n    }\n}\n",
        ),
    ];
    assert_eq!(
        calls(&files),
        [
            "load -> qa.Left.load",
            "ofClass -> qa.Base.save",
            "ofInterface -> qa.Left.save",
            "ofOuter -> qa.Base.save",
            "ofRight -> qa.Right.save",
            "save -> qa.Base.save",
            "save -> qa.Right.save",
        ]
    );
}

/// A comment in a parameter list is no part of it: its apostrophe opened a
/// string and its commas counted as parameters, so the call of `Sub` went to
/// the method it overrides, and `Sub` overrode each overload.
#[test]
fn a_comment_among_the_parameters_is_no_parameter() {
    let files = [
        (
            "qa/Log.java",
            "package qa;\n\npublic class Log {\n    \
             void write(String text) {}\n}\n\nclass Loud extends Log {\n    \
             void write(String text, int level) {}\n}\n",
        ),
        (
            "qa/Sub.java",
            "package qa;\n\npublic class Sub extends Loud {\n    @Override\n    void write(\n        \
             String text /* the user's text, as typed */, // what's written, raw\n        \
             int level) {}\n\n    void run() {\n        write(\"a\", 1);\n    }\n}\n",
        ),
        (
            "qa/Page.kt",
            "package qa\n\nopen class View {\n    open fun show(id: Int) {}\n}\n\nopen class Pane : View() {\n    \
             open fun show(id: Int, on: Boolean) {}\n}\n\nclass Page : Pane() {\n    \
             override fun show(id: Int, /* it's shown, or not */ on: Boolean) {}\n\n    \
             fun open() {\n        show(1, true)\n    }\n}\n",
        ),
        (
            "Store.cs",
            "namespace Qa;\n\npublic class Shelf\n{\n    public virtual void Save(int id) {}\n}\n\n\
             public class Box : Shelf\n{\n    public virtual void Save(int id, bool on) {}\n}\n\n\
             public class Store : Box\n{\n    \
             public override void Save(int id, /* it's kept, always */ bool on) {}\n\n    \
             void Close()\n    {\n        Save(1, true);\n    }\n}\n",
        ),
    ];
    assert_eq!(
        calls(&files),
        [
            "Close -> Qa.Store.Save",
            "open -> qa.Page.show",
            "run -> qa.Sub.write"
        ]
    );
    assert_eq!(
        edges_of_repo(&files, &RelationshipType::Overrides),
        [
            "Save -> Qa.Box.Save",
            "show -> qa.Pane.show",
            "write -> qa.Loud.write"
        ]
    );
}

/// The scanner of the Kotlin grammar never ends on an annotation at the end of
/// a file without a last line break, and the file was lost.
#[test]
fn a_kotlin_file_may_end_in_an_annotation() {
    let class = "class Last {\n    fun go() { stop() }\n    fun stop() {}\n}\n";
    for end in ["class Empty\n@Deprecated", "val last = 1\n@Deprecated"] {
        let file = format!("{class}{end}");
        assert_eq!(calls(&[("Last.kt", &file)]), ["go -> Last.stop"], "{end}");
    }
}

/// Issue #227: the receiver of `repo!!.find()` is `repo`, as in
/// `repo?.find()`, and never the class around the call.
#[test]
fn a_kotlin_non_null_assertion_keeps_its_receiver() {
    let files = [
        (
            "qa/Repo.kt",
            "package qa\n\nclass Repo {\n    fun find() {}\n}\n",
        ),
        (
            "qa/Page.kt",
            "package qa\n\nclass Page(private val repo: Repo?, private val box: Box) {\n    \
             fun find() {}\n\n    \
             fun safe() {\n        repo?.find()\n    }\n\n    \
             fun bang() {\n        repo!!.find()\n    }\n\n    \
             fun member() {\n        this.repo!!.find()\n    }\n\n    \
             fun nested() {\n        box!!.repo!!.find()\n    }\n}\n",
        ),
    ];
    assert_eq!(
        calls(&files),
        [
            "bang -> qa.Repo.find",
            "member -> qa.Repo.find",
            "nested -> qa.Repo.find",
            "safe -> qa.Repo.find",
        ]
    );
}

/// Issue #220: a Java enum implements interfaces, and its methods those of
/// the interface, the ones of a constant's body included.
#[test]
fn a_java_enum_implements_its_interfaces() {
    let files = [
        (
            "qa/Priced.java",
            "package qa;\n\npublic interface Priced {\n    int price();\n}\n",
        ),
        (
            "qa/Shop.java",
            "package qa;\n\npublic class Shop {\n    \
             enum Plan implements Priced, Comparable<Plan> {\n        \
             FREE {\n            @Override\n            public int price() {\n                return 0;\n            }\n        },\n        \
             PAID;\n\n        \
             @Override\n        public int price() {\n            return 1;\n        }\n    }\n}\n",
        ),
        ("qa/kinds.ts", "export enum Kind {\n  Priced = 1,\n}\n"),
    ];
    assert_eq!(
        edges_of_repo(&files, &RelationshipType::Implements),
        ["Plan -> qa.Priced"]
    );
    assert_eq!(
        edges_of_repo(&files, &RelationshipType::Overrides),
        ["price -> qa.Priced.price", "price -> qa.Priced.price"]
    );
}

/// Issue #226: a Kotlin supertype written through its outer type or with its
/// package is that type, and its methods are overridden.
#[test]
fn a_kotlin_supertype_keeps_its_outer_type_and_package() {
    let files = [
        (
            "qa/LoginContract.kt",
            "package qa\n\ninterface LoginContract {\n    \
             interface View {\n        fun show()\n    }\n\n    \
             abstract class Base<T> {\n        abstract fun load()\n    }\n}\n",
        ),
        (
            "qa/Other.kt",
            "package qa\n\ninterface Other {\n    \
             interface View {\n        fun show()\n    }\n}\n",
        ),
        (
            "qa/base/Base.kt",
            "package qa.base\n\nopen class Base {\n    open fun load() {}\n}\n",
        ),
        (
            "qa/Screen.kt",
            "package qa\n\nclass Screen : LoginContract.View {\n    \
             override fun show() {}\n}\n",
        ),
        (
            "qa/Full.kt",
            "package qa\n\nclass Full : qa.base.Base() {\n    \
             override fun load() {}\n}\n",
        ),
        (
            "qa/Generic.kt",
            "package qa\n\nclass Generic : LoginContract.Base<String>() {\n    \
             override fun load() {}\n}\n",
        ),
    ];
    assert_eq!(
        edges_of_repo(&files, &RelationshipType::Implements),
        ["Screen -> qa.LoginContract.View"]
    );
    assert_eq!(
        edges_of_repo(&files, &RelationshipType::Extends),
        ["Full -> qa.base.Base", "Generic -> qa.LoginContract.Base"]
    );
    assert_eq!(
        edges_of_repo(&files, &RelationshipType::Overrides),
        [
            "load -> qa.LoginContract.Base.load",
            "load -> qa.base.Base.load",
            "show -> qa.LoginContract.View.show",
        ]
    );
}

/// Issue #229: a type written after another one is the one that type
/// declares, inherits or, in Kotlin, holds in its companion object.
#[test]
fn a_member_type_is_found_from_the_type_before_it() {
    let files = [
        (
            "qa/Base.java",
            "package qa;\n\npublic class Base {\n    public static class Item {\n    }\n}\n",
        ),
        (
            "qa/Sub.java",
            "package qa;\n\npublic class Sub extends Base {\n}\n",
        ),
        (
            "qa/other/Item.java",
            "package qa.other;\n\npublic class Item {\n}\n",
        ),
        (
            "qa/Host.kt",
            "package qa\n\nclass Host {\n    companion object {\n        class Key\n    }\n}\n",
        ),
        (
            "qa/Named.kt",
            "package qa\n\nclass Named {\n    companion object Factory {\n        class Part\n    }\n}\n",
        ),
        (
            "qa/app/Jobs.java",
            "package qa.app;\n\nimport qa.Sub;\nimport qa.other.Item;\n\npublic class Jobs {\n    \
             void inherited(Sub.Item item) {}\n\n    \
             void missing(Sub.Gone.Item item) {}\n}\n",
        ),
        (
            "qa/app/Uses.kt",
            "package qa.app\n\nimport qa.Host\nimport qa.Named\n\nclass Uses {\n    \
             fun ofCompanion(key: Host.Companion.Key) {}\n\n    \
             fun ofNamed(part: Named.Factory.Part) {}\n}\n",
        ),
    ];
    let references = edges_of_repo(&files, &RelationshipType::References);
    let of = |caller: &str| -> Vec<&str> {
        let edges = references.iter().filter_map(|edge| edge.split_once(" -> "));
        edges
            .filter(|(from, _)| *from == caller)
            .map(|(_, to)| to)
            .collect()
    };
    assert_eq!(of("inherited"), ["qa.Base.Item", "qa.Sub"]);
    assert_eq!(of("missing"), ["qa.Sub"]);
    assert_eq!(of("ofCompanion"), ["qa.Host", "qa.Host.Key"]);
    assert_eq!(
        of("ofNamed"),
        ["qa.Named", "qa.Named.Factory", "qa.Named.Part"]
    );
}

/// Issue #229: a type written with its package is that one, whatever type of
/// the same name the file imports, in Java and Kotlin alike.
#[test]
fn a_reference_keeps_the_package_it_is_written_with() {
    let java = [
        (
            "qa/ann/Audit.java",
            "package qa.ann;\n\npublic @interface Audit {\n}\n",
        ),
        (
            "qa/other/Audit.java",
            "package qa.other;\n\npublic @interface Audit {\n}\n",
        ),
        (
            "qa/ann/User.java",
            "package qa.ann;\n\npublic class User {\n}\n",
        ),
        (
            "qa/other/User.java",
            "package qa.other;\n\npublic class User {\n    \
             public static class Builder {\n        User.Builder name() {\n            return this;\n        }\n    }\n}\n",
        ),
        (
            "qa/app/Jobs.java",
            "package qa.app;\n\nimport qa.other.Audit;\nimport qa.other.User;\n\npublic class Jobs {\n    \
             @Audit\n    void imported() {}\n\n    \
             @qa.ann.Audit\n    void qualified() {}\n\n    \
             @org.audit.Audit\n    void external() {}\n\n    \
             void typed(qa.ann.User user) {}\n\n    \
             void nested(User.Builder builder) {}\n}\n",
        ),
    ];
    let references = edges_of_repo(&java, &RelationshipType::References);
    let of = |caller: &str| -> Vec<&str> {
        let edges = references.iter().filter_map(|edge| edge.split_once(" -> "));
        edges
            .filter(|(from, _)| *from == caller)
            .map(|(_, to)| to)
            .collect()
    };
    assert_eq!(of("imported"), ["qa.other.Audit"]);
    assert_eq!(of("qualified"), ["qa.ann.Audit"]);
    assert!(of("external").is_empty());
    assert_eq!(of("typed"), ["qa.ann.User"]);
    assert_eq!(of("nested"), ["qa.other.User", "qa.other.User.Builder"]);
    assert_eq!(of("Builder"), ["qa.other.User"], "no edge to itself");

    let kotlin = [
        (
            "qa/ann/Audit.kt",
            "package qa.ann\n\nannotation class Audit\n",
        ),
        (
            "qa/other/Audit.kt",
            "package qa.other\n\nannotation class Audit\n",
        ),
        ("qa/ann/User.kt", "package qa.ann\n\nclass User\n"),
        ("qa/other/User.kt", "package qa.other\n\nclass User\n"),
        (
            "qa/app/Jobs.kt",
            "package qa.app\n\nimport qa.other.Audit\nimport qa.other.User\n\nclass Jobs {\n    \
             @Audit\n    fun imported() {}\n\n    \
             @qa.ann.Audit\n    fun qualified() {}\n\n    \
             fun typed(user: List<qa.ann.User>) {}\n}\n",
        ),
    ];
    let references = edges_of_repo(&kotlin, &RelationshipType::References);
    for edge in [
        "imported -> qa.other.Audit",
        "qualified -> qa.ann.Audit",
        "typed -> qa.ann.User",
    ] {
        assert!(references.contains(&edge.to_string()), "{references:?}");
    }
    for edge in ["qualified -> qa.other.Audit", "typed -> qa.other.User"] {
        assert!(!references.contains(&edge.to_string()), "{references:?}");
    }
}

/// A nested type extends the one its outer type inherits, whatever others
/// declare one of its name, and its calls are those of that one.
#[test]
fn a_nested_type_extends_the_one_its_outer_type_inherits() {
    let tree = r#"
=== qa/a/Prompt.java
package qa.a;
public abstract class Prompt {
  protected static class Base<T> { T name(String m) { return null; } void check() {} }
}
=== qa/b/Core.java
package qa.b;
public abstract class Core {
  protected static class Base<T> { T name(String m) { return null; } void check() {} }
}
=== qa/b/Resource.java
package qa.b;
public abstract class Resource extends Core {}
=== qa/c/Sync.java
package qa.c;
import qa.b.Resource;
public class Sync extends Resource {
  public static Builder builder() { return new Builder(); }
  public static class Builder extends Base<Builder> {
    public Sync build() { check(); return null; }
  }
}
=== qa/c/Use.java
package qa.c;
class Use { void go() { Sync.builder().name("m").build(); } }
"#;
    assert_eq!(
        edges_of_tree(tree, &RelationshipType::Calls),
        [
            "qa.c.Sync.Builder.build -> qa.b.Core.Base.check",
            "qa.c.Sync.builder -> qa.c.Sync.Builder",
            "qa.c.Use.go -> qa.b.Core.Base.name",
            "qa.c.Use.go -> qa.c.Sync.Builder.build",
            "qa.c.Use.go -> qa.c.Sync.builder",
        ]
    );
}

/// An anonymous object of Kotlin is of the type it extends.
#[test]
fn a_kotlin_object_expression_has_the_type_it_extends() {
    let tree = r#"
=== qa/Jobs.kt
package qa
interface Task { fun launch() }
open class Base(name: String) { fun begin() {} }
class Other { fun launch() {}  fun begin() {} }
fun direct() {
    val job = object : Task { override fun launch() {} }
    job.launch()
}
fun built() {
    val job = object : Base("a"), Task { override fun launch() {} }
    job.begin()
}
"#;
    assert_eq!(
        edges_of_tree(tree, &RelationshipType::Calls),
        ["qa.built -> qa.Base.begin", "qa.direct -> qa.Task.launch",]
    );
}

/// Issue #239: the members of an object expression are named after it, and
/// make their own calls.
#[test]
fn a_kotlin_object_expression_is_a_scope() {
    let tree = r#"
=== qb/Page.kt
package qb
interface Task { fun run() }
class Page {
    private val field = object : Task {
        override fun run() { stop() }
    }
    fun start() {
        val job = object : Task { override fun run() { stop() } }
        job.run()
        val nested = object : Task {
            val size = count()
            override fun run() {
                own()
                val other = object { fun run() { own(); stop() } }
            }
            fun own() { this.own() }
        }
    }
    fun stop() {}
    fun count() = 1
}
fun top() { object : Task { override fun run() { help() } } }
fun help() {}
"#;
    assert_eq!(
        edges_of_tree(tree, &RelationshipType::Calls),
        [
            "qb.Page.field.<anonymous@4>.run -> qb.Page.stop",
            "qb.Page.start -> qb.Task.run",
            "qb.Page.start.<anonymous@10>.own -> qb.Page.start.<anonymous@10>.own",
            "qb.Page.start.<anonymous@10>.run -> qb.Page.start.<anonymous@10>.own",
            "qb.Page.start.<anonymous@10>.run.<anonymous@14>.run -> qb.Page.start.<anonymous@10>.own",
            "qb.Page.start.<anonymous@10>.run.<anonymous@14>.run -> qb.Page.stop",
            "qb.Page.start.<anonymous@10>.size -> qb.Page.count",
            "qb.Page.start.<anonymous@8>.run -> qb.Page.stop",
            "qb.top.<anonymous@22>.run -> qb.help",
        ]
    );
    let overrides = edges_of_tree(tree, &RelationshipType::Overrides);
    assert!(
        overrides.contains(&"qb.Page.start.<anonymous@8>.run -> qb.Task.run".to_string()),
        "{overrides:?}"
    );
}

/// A static import names its class in full: the class of that name in another
/// package has nothing to do with it (issue #298).
#[test]
fn a_java_static_import_names_one_class() {
    let calls_with = |import: &str| {
        let tree = format!(
            "
=== qa/Base.java
package qa;
public class Base {{ public static void assertTrue(boolean ok) {{ }} }}
=== qa/Assert.java
package qa;
public class Assert extends Base {{ }}
=== qa/Use.java
package qa;
import static {import};
class Use {{ void run() {{ assertTrue(true); }} }}
"
        );
        edges_of_tree(&tree, &RelationshipType::Calls)
    };
    for import in ["org.junit.Assert.*", "org.junit.Assert.assertTrue"] {
        assert_eq!(calls_with(import), [""; 0], "{import}");
    }
    for import in ["qa.Assert.*", "qa.Assert.assertTrue"] {
        assert_eq!(
            calls_with(import),
            ["qa.Use.run -> qa.Base.assertTrue"],
            "{import}"
        );
    }
}

/// Issue #309: no code names a task or a plugin of a build. A build file of
/// Kotlin makes the calls the same script under another name does, whatever
/// the tasks and the plugins it declares are called.
#[test]
fn a_kotlin_build_file_keeps_the_calls_of_a_script() {
    const DECLARED: &str = "plugins {\n    java\n    shadow\n}\ntasks.register(\"deploy\") {\n    doLast { deploy() }\n}\n";
    const FUNCTIONS: &str =
        "fun deploy() {\n    upload()\n}\nfun upload() {}\njava { }\nshadow { }\n";
    let calls = |file: &str, script: &str| {
        let tree = format!(
            "\n=== {file}\n{script}\n=== src/Main.kt\nfun main() {{\n    deploy()\n    shadow()\n}}\n=== src/Tool.groovy\ndef run() {{\n    shadow()\n}}\n"
        );
        lined_edges_of_tree(&tree, &RelationshipType::Calls)
    };
    for (script, deploy, upload, called) in [
        (format!("{DECLARED}{FUNCTIONS}"), 8, 11, 1),
        (format!("{FUNCTIONS}{DECLARED}"), 1, 4, 1),
    ] {
        let expected = |file: &str| {
            [
                format!("{file}:{called}#<module> -> {file}:{deploy}#deploy"),
                format!("{file}:{deploy}#deploy -> {file}:{upload}#upload"),
                format!("src/Main.kt:1#main -> {file}:{deploy}#deploy"),
            ]
        };
        for file in ["script.kts", "build.gradle.kts"] {
            assert_eq!(calls(file, &script), expected(file), "{script}");
        }
    }
}
