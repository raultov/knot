//! The edges of small source trees: what a parser reads and the resolver
//! binds, for the cases neither shows alone.

use super::test_utils::edges_of_repo;
use crate::models::RelationshipType;

fn calls(files: &[(&str, &str)]) -> Vec<String> {
    edges_of_repo(files, &RelationshipType::Calls)
}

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
            "literal -> qa.Right.save",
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

/// Issue #230: a default import is what the module exports by default,
/// whatever the local name, in JavaScript and TypeScript, and wherever the
/// export is written.
#[test]
fn a_default_import_under_another_name_is_followed() {
    let caller =
        "import Power from './engine';\n\nexport function start() {\n  return new Power();\n}\n";
    for exported in [
        "export default class Engine {}\n",
        "export default function Engine() {}\n",
        "export default async function* Engine() {}\n",
        "class Engine {}\n\nexport default Engine;\n",
        "class Engine {}\n\nexport { Engine as default };\n",
        // Another export named like the import is not the default one.
        "export class Power {}\n\nexport default class Engine {}\n",
    ] {
        for extension in ["js", "ts"] {
            let engine = format!("src/engine.{extension}");
            let main = format!("src/main.{extension}");
            let files = [(engine.as_str(), exported), (main.as_str(), caller)];
            assert_eq!(
                calls(&files),
                ["start -> Engine"],
                "{extension}: {exported}"
            );
        }
    }
    let commonjs = "class Engine {}\n\nmodule.exports = Engine;\n";
    let files = [("src/engine.js", commonjs), ("src/main.js", caller)];
    assert_eq!(calls(&files), ["start -> Engine"]);

    // Knot names an anonymous default function `default` in TypeScript.
    let files = [
        ("src/run.ts", "export default () => 1;\n"),
        (
            "src/main.ts",
            "import launch from './run';\n\nexport function start() {\n  return launch();\n}\n",
        ),
    ];
    assert_eq!(calls(&files), ["start -> default"]);
}

/// Issue #230: nothing is guessed for the default import of a package, nor of
/// a module whose default export is unknown; the name lookup stays.
#[test]
fn a_default_import_of_an_unknown_export_binds_by_its_name_only() {
    let main = |specifier: &str| {
        format!(
            "import Power from '{specifier}';\nimport Engine from '{specifier}';\n\nexport function start() {{\n  return [new Power(), new Engine()];\n}}\n"
        )
    };
    let wrapped = "class Engine {}\n\nexport default wrap(Engine);\n";
    for extension in ["js", "ts"] {
        let caller = format!("src/main.{extension}");
        let engine = format!("src/engine.{extension}");
        // An unrelated anonymous default export, and a directory named like
        // the module, which its file hides.
        let run = format!("src/run.{extension}");
        let index = format!("src/engine/index.{extension}");
        let started = |specifier: &str| {
            let caller_source = main(specifier);
            let edges = calls(&[
                (engine.as_str(), wrapped),
                (run.as_str(), "export default () => 1;\n"),
                (index.as_str(), "export default class Motor {}\n"),
                (caller.as_str(), caller_source.as_str()),
            ]);
            let of_start = edges.into_iter().filter(|e| e.starts_with("start"));
            of_start.collect::<Vec<_>>()
        };
        assert_eq!(started("engine"), ["start -> Engine"], "{extension}");
        assert_eq!(started("./engine"), ["start -> Engine"], "{extension}");
        assert!(started("./missing").is_empty(), "{extension}");
    }
}

/// Issue #230: what a module exports is a declaration of its own, neither a
/// member of a class nor a method of an object.
#[test]
fn a_member_is_not_what_its_module_exports() {
    let main = "import go from './api';\n\nexport function start() {\n  go();\n}\n";
    let members = "class Api {\n  client = null;\n\n  default() {}\n}\n\n\
        const tools = {\n  client() {},\n  default() {},\n};\n\n";
    for (exported, expected) in [
        (
            "function client() {}\n\nexport default client;\n",
            &["start -> client"][..],
        ),
        // Declared by another module, or by none.
        (
            "import { client } from './other';\n\nexport default client;\n",
            &[],
        ),
        ("export default wrap(tools);\n", &[]),
    ] {
        for extension in ["js", "ts"] {
            let api = format!("src/api.{extension}");
            let caller = format!("src/main.{extension}");
            let source = format!("{members}{exported}");
            let edges = calls(&[(api.as_str(), &source), (caller.as_str(), main)]);
            assert_eq!(edges, expected, "{extension}: {exported}");
        }
    }
    let commonjs = format!("{members}function client() {{}}\n\nmodule.exports = client;\n");
    let edges = calls(&[("src/api.js", &commonjs), ("src/main.js", main)]);
    assert_eq!(edges, ["start -> client"]);
}

/// Issue #230: a package is no file of the directory of the module importing
/// it, whatever the name of one.
#[test]
fn a_package_is_not_a_file_beside_the_import() {
    for exported in [
        "export default function fake() {}\n",
        "export default class Fake {}\n",
        "export default () => 1;\n",
        "function fake() {}\n\nexport default fake;\n",
    ] {
        let main = "import go from 'react';\n\nexport function start() {\n  go();\n}\n";
        let files = [("src/react.ts", exported), ("src/main.ts", main)];
        assert!(calls(&files).is_empty(), "{exported}: {:?}", calls(&files));
    }
}

/// Issue #232: the dots of a module's name are part of it.
#[test]
fn a_dotted_module_is_not_its_undotted_sibling() {
    let files = [
        (
            "src/user.service.ts",
            "class UserService {}\n\nexport default UserService;\n",
        ),
        ("src/user.ts", "class User {}\n\nexport default User;\n"),
        (
            "src/main.ts",
            "import UserService from './user.service';\nimport Account from './user.js';\n\nexport function create() {\n  return new UserService();\n}\n\nexport function open() {\n  return new Account();\n}\n",
        ),
    ];
    assert_eq!(calls(&files), ["create -> UserService", "open -> User"]);
}

/// Issues #222, #231: class fields, generators and `#private` members are
/// entities of their own in JavaScript and TypeScript, the callers of what
/// they call, and callees themselves.
#[test]
fn fields_generators_and_private_members_are_callers() {
    let source = "export function step() {}\n\nexport function* walk() {\n  yield step();\n}\n\n\
        export class Queue {\n  count = 0;\n  onTick = () => step();\n  #hidden = 1;\n\n  \
        #sync() {\n    step();\n  }\n\n  *each() {\n    yield step();\n  }\n\n  \
        run() {\n    this.#sync();\n    this.onTick();\n    return this.#hidden + this.count;\n  }\n}\n\n\
        export function outer() {\n  function* inner() {\n    step();\n  }\n  return inner();\n}\n";
    for file in ["src/queue.js", "src/queue.ts"] {
        assert_eq!(
            calls(&[(file, source)]),
            [
                "#sync -> step",
                "each -> step",
                "inner -> step",
                "onTick -> step",
                "outer -> inner",
                "outer -> step",
                "run -> Queue.#sync",
                "run -> Queue.onTick",
                "walk -> step",
            ],
            "{file}"
        );
        assert_eq!(
            edges_of_repo(&[(file, source)], &RelationshipType::References),
            ["run -> Queue.#hidden", "run -> Queue.count"],
            "{file}"
        );
    }
}

/// Issue #222: a class field holding a module binds no name of the file.
#[test]
fn a_field_holding_a_module_is_no_import() {
    let files = [
        (
            "src/client.js",
            "function client() {}\n\nmodule.exports = client;\n",
        ),
        (
            "src/app.js",
            "class App {\n  client = require('./client');\n}\n\nfunction other() {\n  client();\n}\n",
        ),
    ];
    assert!(!calls(&files).contains(&"other -> client".to_string()));
}
