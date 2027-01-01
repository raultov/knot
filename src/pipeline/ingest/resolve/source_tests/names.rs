//! What a name of a file stands for before any other file is looked at: the
//! names it declares, its type parameters and its aliases, in every language.

use super::super::test_utils::{edges_of_tree, located_edges_of_tree};
use crate::models::RelationshipType;

/// The references of `tree`, those of the `<module>` entities aside.
fn references(tree: &str) -> Vec<String> {
    let mut edges = edges_of_tree(tree, &RelationshipType::References);
    edges.retain(|edge| !edge.starts_with("<module>"));
    edges
}

/// Names of classes given to something else, by files of each language.
const DECLARED_NAMES: &[&str] = &[
    "
=== qa/Types.kt
package qa
class User
class Page
class Item
class Limit
class Label
=== qa/A.kt
package qa.Page
import qa.*
enum class Kind { User, Page(1) { val x = 1 }; }
object Holder { val Item = 1; const val Limit = 2; fun total() = Item + Limit }
fun Label(Page: Int, b: Int = f(User = 1)) {}
@Unknown(Label = \"x\") annotation class Note(val Label: String)
interface Shape { companion object Label { val y = 1 } }
fun run() {
    val Page = 1
    val double = { User: Int -> User * 2 }
    for (Item in 1..2) print(Item)
    val (Limit, rest) = pair()
    list.forEach User@{ return@User }
    try { } catch (Item: Exception) { print(Item) }
    a Page b
    print(Page.dec())
}
",
    "
=== qa/Types.java
package qa;
class User {}
class Page {}
class Item {}
class Limit {}
=== qa/A.java
package qa;
enum Kind { User, Page(1) { int x; }; Kind(int... a) {} }
class Holder {
    static final int Item = 1;
    int Limit;
    void Page(int User) { int Limit = User; }
}
",
    "
=== qa/Types.cs
namespace Qa;
class User {}
class Page {}
class Item {}
class Limit {}
class Models {}
=== qa/A.cs
using Other.Models;
namespace Qa.Page
{
    enum Kind { User, Page = 1 }
    class Holder
    {
        const int Item = 1;
        int Limit { get; set; }
        void Page(int User) { var total = User + Limit; Send(Item, Page: Limit); }
        int Total() { return Limit; }
        object Copy() => new { User = Limit, Item };
        int Size() => Limit.Digits.Count;
        void Fill(Crate box) { box = new Crate { User = 1, Page = Item }; }
        bool Has(object x) => x is Limit;
    }
}
",
    "
=== src/types.ts
export class User {}
export class Page {}
export class Item {}
export class Limit {}
=== src/a.ts
import { User, Page, Item, Limit } from './types';
export enum Kind { User, Page = 1 }
export class Holder {
  Item = 1;
  static Limit = 2;
  Page() {}
  run(User: number) {
    const Item = User;
    for (const Page of pages) { send(Page, Page.size); }
    return { Page: Item, Limit: 1 };
  }
}
export const each = (Limit: number) => Limit * 2;
export interface Shape { User: number; Page(Item: number): void }
",
    "
=== qa/types.py
class User: pass
class Page: pass
def limit(): pass
=== qa/a.py
from qa.types import User, Page, limit
class Kind:
    User = 1
def run(limit, start=make(Page=1)):
    User = 2
    return start(target=limit, other=User)
",
    "
=== qa/Types.groovy
package qa
class User {}
class Page {}
class Item {}
class Limit {}
=== qa/A.groovy
package qa
enum Kind { User, Page }
class Holder {
    static final int Item = 1
    int Limit
    def Page() {}
    def run(int User) { def Item = User; return Item + Limit }
}
",
];

/// What a file declares, or gives a parameter, a variable, a label or an
/// argument, is no reference to the class of that name.
#[test]
fn a_declared_name_is_no_reference() {
    for tree in DECLARED_NAMES {
        assert_eq!(references(tree), Vec::<String>::new(), "{tree}");
    }
}

/// Classes with type parameters named after others, and the references their
/// files make.
const TYPE_PARAMETERS: &[(&str, &[&str])] = &[
    (
        "
=== qa/Types.java
package qa;
class Item {}
class Shape {}
=== qa/A.java
package qa;
class Box<Item> {
    Item get() { return null; }
}
class Drawer {
    <Item extends Shape> void open(Item item) {}
    Item close() { return null; }
}
",
        &[
            "qa.Drawer -> qa.Item",
            "qa.Drawer -> qa.Shape",
            "qa.Drawer.close -> qa.Item",
            "qa.Drawer.open -> qa.Shape",
        ],
    ),
    (
        "
=== qa/Types.kt
package qa
class Item
class Shape
=== qa/A.kt
package qa
class Box<Item> {
    fun get(): Item = TODO()
    fun all(): List<Item> = listOf<Item>()
}
fun <Item : Shape> open(item: Item) {}
fun <Item> check(item: Item) where Item : Shape {}
fun close(): Item = Item()
",
        &[
            "qa.check -> qa.Shape",
            "qa.close -> qa.Item",
            "qa.open -> qa.Shape",
        ],
    ),
    (
        "
=== qa/Types.cs
namespace Qa;
class Item {}
class Shape {}
=== qa/A.cs
namespace Qa;
class Box<Item>
{
    Item Get() => default;
    Item Make() { return new Item(); }
    bool Has(object it) => it is Item || it is not Item || it is Item;
}
class Drawer
{
    void Open<Item>(Item item) where Item : Shape {}
    Item Close() => null;
}
",
        &[
            "Qa.Drawer -> Qa.Item",
            "Qa.Drawer -> Qa.Shape",
            "Qa.Drawer.Close -> Qa.Item",
            "Qa.Drawer.Open -> Qa.Shape",
        ],
    ),
    (
        "
=== src/types.ts
export class Item {}
export class Shape {}
=== src/a.ts
import { Item, Shape } from './types';
export class Box<Item> {
  get(): Item { return null as any; }
}
export function open<Item extends Shape>(item: Item): void {}
export function close(): Item { return null as any; }
",
        &["close -> Item", "open -> Shape"],
    ),
    (
        "
=== qa/Types.groovy
package qa
class Item {}
class Shape {}
=== qa/A.groovy
package qa
class Box<Item> {
    Item get() { null }
}
class Drawer {
    public <K, Item extends Shape> void open(Item item, Map<K, Item> all) {}
    Item close() { null }
}
",
        &["qa.Drawer.close -> qa.Item", "qa.Drawer.open -> qa.Shape"],
    ),
];

/// A type parameter stands for its bound, if it has one, and hides the class
/// of its name in what it is a parameter of, and nowhere else.
#[test]
fn a_type_parameter_is_no_class() {
    for (tree, expected) in TYPE_PARAMETERS {
        assert_eq!(references(tree), *expected, "{tree}");
    }
    let calls = |tree: &str| edges_of_tree(tree, &RelationshipType::Calls);
    let created = "
=== a.cs
namespace Qa;
class Item { public Item() {} }
class Box<Item> where Item : new()
{
    Item Make() { return new Item(); }
}
=== b.cpp
namespace qa {
struct Thing { Thing(); };
template <class Thing> void start(Thing thing) { Thing(); }
}
";
    assert_eq!(calls(created), Vec::<String>::new());
}

/// An alias of the file is the type it stands for.
#[test]
fn an_alias_is_the_type_it_stands_for() {
    let calls = |tree: &str| edges_of_tree(tree, &RelationshipType::Calls);
    let kotlin = "
=== qa/a/Repo.kt
package qa.a
class Repo(val url: String) { fun find() {} }
=== qa/A.kt
package qa
typealias Store = qa.a.Repo
typealias Handler = (Int) -> Unit
class Handler2
fun read(store: Store): Handler? { store.find(); return null }
fun make() = Store(\"x\")
";
    assert_eq!(
        references(kotlin),
        ["qa.make -> qa.a.Repo", "qa.read -> qa.a.Repo"]
    );
    assert_eq!(
        calls(kotlin),
        ["qa.make -> qa.a.Repo", "qa.read -> qa.a.Repo.find"]
    );
    let typescript = "
=== src/repo.ts
export class Repo { find() {} }
export class Color {}
=== src/a.ts
import { Repo } from './repo';
type Store = Repo | null;
type Color = 'red' | 'blue';
export const Tone = { Dark: 1 } as const;
export type Tone = keyof typeof Tone;
export function read(store: Store, color: Color): void { store.find(); }
export function shade(tone: Tone) { return Tone.Dark; }
";
    assert_eq!(references(typescript), ["read -> Repo", "shade -> Tone"]);
    assert_eq!(calls(typescript), ["read -> Repo.find"]);
}

/// Kotlin: a function and a property may share a path, and the name read is the
/// property, wherever each is declared.
#[test]
fn a_name_that_is_read_is_no_function() {
    let kotlin = "
=== qa/Builders.kt
package qa
class Config { fun install(plugin: Any) {} }
fun Config.SSE(show: Boolean) { install(SSE) }
fun setUp(config: Config) { config.install(SSE) }
=== qa/Sse.kt
package qa
val SSE = \"sse\"
=== jvm/System.kt
package qa
val Files.SYSTEM: Int get() = SYSTEM
=== native/System.kt
package qa
val Files.SYSTEM: Int get() = SYSTEM
";
    assert_eq!(
        located_edges_of_tree(kotlin, &RelationshipType::References),
        [
            "qa/Builders.kt#qa.SSE -> qa/Builders.kt#qa.Config",
            "qa/Builders.kt#qa.SSE -> qa/Sse.kt#qa.SSE",
            "qa/Builders.kt#qa.setUp -> qa/Builders.kt#qa.Config",
            "qa/Builders.kt#qa.setUp -> qa/Sse.kt#qa.SSE",
        ]
    );
}

/// A class does not refer to itself, while a function, a method or a property
/// named after a type refers to it.
#[test]
fn a_member_named_after_a_type_refers_to_it() {
    let kotlin = "
=== qa/Job.kt
package qa
class Job { fun next(): Job? = null }
fun Job(parent: Job?): Job = Job()
";
    assert_eq!(
        references(kotlin),
        ["qa.Job -> qa.Job", "qa.Job.next -> qa.Job"]
    );
    let csharp = "
=== Color.cs
namespace Qa;
class Color { static Color Red; Color Mix(Color other) => null; }
=== Shape.cs
namespace Qa;
class Shape { public Color Color { get; set; } bool IsRed() => Color.IsRed; }
";
    assert_eq!(
        references(csharp),
        [
            "Qa.Color.Mix -> Qa.Color",
            "Qa.Shape -> Qa.Color",
            "Qa.Shape.IsRed -> Qa.Color",
        ]
    );
}

/// A `using` written in a namespace of C# is read from there: `Topology` is a
/// namespace of `Qa.Orders` in `Qa.Orders.Setup`, else one of `Qa`.
#[test]
fn a_using_of_csharp_is_read_from_its_namespace() {
    let types = ["Qa.Billing.Topology", "Qa.Orders.Topology", "Topology"];
    let types = types.map(|namespace| {
        format!(
            "
=== {namespace}.cs
namespace {namespace};
public class Base {{ public void Add() {{ }} }}
public class Builder : Base {{ }}"
        )
    });
    let types = types.concat();
    let class = "class Use : Builder { Builder Own; void Run(Builder one) { one.Add(); } }";
    for (code, meant) in [
        (
            format!("namespace Qa.Orders.Setup {{ using Topology; {class} }}"),
            "Qa.Orders.Topology",
        ),
        (
            format!("namespace Qa {{ namespace Orders.Setup {{ using Topology; {class} }} }}"),
            "Qa.Orders.Topology",
        ),
        (
            format!("namespace Qa.Orders.Setup; using Topology; {class}"),
            "Qa.Orders.Topology",
        ),
        (
            format!("namespace Qa.Orders.Setup {{ using Billing.Topology; {class} }}"),
            "Qa.Billing.Topology",
        ),
        (
            format!("namespace Qa.Orders.Setup;\n#if NET8_0\nusing Topology;\n#endif\n{class}"),
            "Qa.Orders.Topology",
        ),
        // Neither is read from a namespace.
        (
            format!("namespace Qa.Orders.Setup {{ using global::Topology; {class} }}"),
            "Topology",
        ),
        (
            format!("using Topology; namespace Qa.Orders.Setup {{ {class} }}"),
            "Topology",
        ),
    ] {
        let tree = format!("{types}\n=== Use.cs\n{code}\n");
        let edges = |rel_type| edges_of_tree(&tree, &rel_type);
        let from_use = |rel_type| {
            let edges = edges(rel_type).into_iter();
            let made = edges.filter_map(|edge| Some(edge.strip_prefix("Qa.Orders.Setup.")?.into()));
            made.collect::<Vec<String>>()
        };
        assert_eq!(
            from_use(RelationshipType::Extends),
            [format!("Use -> {meant}.Builder")],
            "{code}"
        );
        assert_eq!(
            from_use(RelationshipType::Calls),
            [format!("Use.Run -> {meant}.Base.Add")],
            "{code}"
        );
    }
}

/// A class `Helpers` in the namespace `namespace`, in a file named after it.
fn csharp_helpers(namespace: &str) -> String {
    format!(
        "
=== {namespace}.cs
namespace {namespace};
public static class Helpers {{
    public static void Link() {{ }}
    public static Motor Make() => null;
    public class Motor {{ public void Open() {{ }} }}
}}"
    )
}

/// What the other files of `tree` call and refer to of its classes `Helpers`.
fn used_of_helpers(tree: &str) -> Vec<String> {
    let kinds = [RelationshipType::Calls, RelationshipType::References];
    let edges = kinds.map(|kind| edges_of_tree(tree, &kind)).concat();
    let edges = edges.iter().filter_map(|edge| edge.split_once(" -> "));
    let used = edges.filter(|(source, _)| !source.contains("Helpers"));
    let used = used.filter(|(_, target)| target.contains("Helpers"));
    used.map(|(_, target)| target.to_string()).collect()
}

/// Issue #298: so is a `using static`, which names the first class that
/// exists. The methods called and handed over and the nested types are those
/// of that class, whatever the order of the files.
#[test]
fn a_static_using_of_csharp_is_read_from_its_namespace() {
    let class = "class Use { Motor Own; void Run() { Link(); Make().Open(); Bus.On(Link); } }";
    let near = "Qa.Orders.Topology";
    for (code, meant) in [
        (
            format!("namespace Qa.Orders.Setup; using static Topology.Helpers; {class}"),
            near,
        ),
        (
            format!("namespace Qa.Orders.Setup {{ using static Topology.Helpers; {class} }}"),
            near,
        ),
        (
            format!(
                "namespace Qa {{ namespace Orders.Setup {{ using static Topology.Helpers; {class} }} }}"
            ),
            near,
        ),
        (
            format!(
                "namespace Qa.Orders.Setup;\n#if NET8_0\nusing System;\n#else\nusing static Topology.Helpers;\n#endif\n{class}"
            ),
            near,
        ),
        (
            format!("namespace Qa.Orders.Setup; using static Qa.Orders.Topology.Helpers; {class}"),
            near,
        ),
        (
            format!("using static Qa.Orders.Topology.Helpers; namespace Qa.Orders.Setup; {class}"),
            near,
        ),
        // A type of a namespace that the file uses.
        (
            format!("using {near}; namespace Qa.Orders.Setup {{ using static Helpers; {class} }}"),
            near,
        ),
        // None of these is read from a namespace.
        (
            format!("namespace Qa.Orders.Setup; using static global::Topology.Helpers; {class}"),
            "Topology",
        ),
        (
            format!("using static Topology.Helpers; namespace Qa.Orders.Setup; {class}"),
            "Topology",
        ),
        (
            format!("global using static Topology.Helpers; namespace Qa.Orders.Setup; {class}"),
            "Topology",
        ),
    ] {
        for other in ["Other.Topology", "Zeta.Topology"] {
            let types = [other, near, "Topology"].map(csharp_helpers).concat();
            let mut used = used_of_helpers(&format!("{types}\n=== Use.cs\n{code}\n"));
            // The directive itself, outside a namespace in braces.
            used.retain(|target| *target != format!("{meant}.Helpers"));
            let expected = ["Link", "Make", "Motor.Open", "Motor", "Link"];
            let expected = expected.map(|member| format!("{meant}.Helpers.{member}"));
            assert_eq!(used, expected, "{code}");
        }
    }
}

/// A `using static` of a class that is not in the repository brings nothing
/// of another one whose path ends alike.
#[test]
fn a_static_using_of_csharp_names_no_class_by_the_end_of_its_path() {
    let class = "class Use { void Run() { Link(); Bus.On(Link); } }";
    let other = csharp_helpers("Other.Topology");
    for code in [
        format!("namespace Qa.Setup; using static Topology.Helpers; {class}"),
        format!("namespace Qa.Setup; using static Helpers; {class}"),
        format!("namespace Qa.Setup; using static global::Topology.Helpers; {class}"),
        format!("using static Topology.Helpers; namespace Qa.Setup; {class}"),
        // A `using` brings the types of a namespace, not the namespaces in it.
        format!("using Other; namespace Qa.Setup {{ using static Topology.Helpers; {class} }}"),
    ] {
        let used = used_of_helpers(&format!("{other}\n=== Use.cs\n{code}\n"));
        assert_eq!(used, [""; 0], "{code}");
    }
}

/// The path of a `using static` may go through a type, generic or not, that
/// declares the last one or inherits it.
#[test]
fn a_static_using_of_csharp_may_name_a_nested_type() {
    let topology = |namespace: &str| {
        format!(
            "
=== {namespace}.cs
namespace {namespace}.Topology;
public class Box<T> {{ public static class Inner {{ public static void Dig() {{ }} }} }}
public class Crate : Box<int> {{ }}"
        )
    };
    let types = ["Other", "Qa"].map(topology).concat();
    for path in ["Box<int>.Inner", "Crate.Inner"] {
        let class = "class Use { void Run() { Dig(); } }";
        let code = format!("namespace Qa.Setup; using static Topology.{path}; {class}");
        assert_eq!(
            edges_of_tree(
                &format!("{types}\n=== Use.cs\n{code}\n"),
                &RelationshipType::Calls
            ),
            ["Qa.Setup.Use.Run -> Qa.Topology.Box.Inner.Dig"],
            "{path}"
        );
    }
}

/// The classes that the `using static` of one namespace name are read
/// together, before those of the namespaces around. Each brings what it
/// declares, not what it inherits.
#[test]
fn the_static_usings_of_csharp_are_read_by_namespace() {
    let edges = edges_of_tree(
        "
=== Topology.cs
namespace Qa.Topology;
public class Base { public static void Inherited() { } }
public class Near : Base { public static void Link() { } }
public static class AsNear { public static void Link(int size) { } }
public static class Far {
    public static void Link() { }
    public static void Outer() { }
    public static void Inherited() { }
}
=== Use.cs
using static Qa.Topology.Far;
namespace Qa.Setup {
    using static Topology.Near;
    using static Topology.AsNear;
    class Use {
        void A() { Link(); }
        void B() { Link(1); }
        void C() { Outer(); }
        void D() { Inherited(); }
    }
}
namespace Qa.Other { class Use { void A() { Link(); } } }
",
        &RelationshipType::Calls,
    );
    assert_eq!(
        edges,
        [
            "Qa.Other.Use.A -> Qa.Topology.Far.Link",
            "Qa.Setup.Use.A -> Qa.Topology.Near.Link",
            "Qa.Setup.Use.B -> Qa.Topology.AsNear.Link",
            "Qa.Setup.Use.C -> Qa.Topology.Far.Outer",
            "Qa.Setup.Use.D -> Qa.Topology.Far.Inherited",
        ]
    );
}

/// Issue #307: a name alone in a pattern of C# may be that of a constant which
/// a `using static` or a superclass brings.
#[test]
fn a_pattern_of_csharp_names_a_constant_of_another_file() {
    let tree = "
=== Limits.cs
namespace Qa.Shared;
public static class Limits { public const int Limit = 5; }
public class Gauge { protected const int Limit = 6; }
=== Billing.cs
namespace Qa.Billing;
public class Limit { }
=== Static.cs
using static Qa.Shared.Limits;
namespace Qa.App;
public class Static
{
    public bool Is(int x) { return x is Limit; }
    public bool Case(int x) { switch (x) { case Limit: return true; default: return false; } }
    public bool Written(int x) { return x is Qa.Shared.Limits.Limit; }
}
=== Inherited.cs
using Qa.Shared;
namespace Qa.App;
public class Inherited : Gauge { public bool IsNot(int x) { return x is not Limit; } }
";
    assert_eq!(
        references(tree),
        [
            "Qa.App.Inherited -> Qa.Shared.Gauge",
            "Qa.App.Inherited -> Qa.Shared.Gauge.Limit",
            "Qa.App.Inherited.IsNot -> Qa.Shared.Gauge.Limit",
            "Qa.App.Static -> Qa.Shared.Limits.Limit",
            "Qa.App.Static.Case -> Qa.Shared.Limits.Limit",
            "Qa.App.Static.Is -> Qa.Shared.Limits.Limit",
            "Qa.App.Static.Written -> Qa.Shared.Limits.Limit",
        ]
    );
}

/// Classes and constants named `Limit`: `Qa.Billing.Limit` is the only class of
/// that name.
const LIMITS: &str = "
=== Billing.cs
namespace Qa.Billing;
public class Limit { }
=== Shared.cs
namespace Qa.Shared;
public static class Limits { public const int Limit = 1; }
public static class Others { public const int Limit = 2; }
public class Gauge { protected const int Limit = 3; }
=== Meter.cs
namespace Qa.Shared;
public class Meter : Gauge { }
=== Split.A.cs
namespace Qa.Shared;
public partial class Split { public void Reset() { } }
=== Split.B.cs
namespace Qa.Shared;
public partial class Split : Base { }
=== Split.C.cs
namespace Qa.Shared;
public partial class Split { protected const int Limit = 4; }
=== ILimited.cs
namespace Qa.Shared;
public interface ILimited { const int Limit = 5; }";

/// What `Limit` is for the method `RUN` of `code`, beside [`LIMITS`]: in
/// `x is Limit`, and in `case Limit:`.
fn limits_meant(code: &str) -> [String; 2] {
    let is = "bool Run(object x) { return x is Limit; }";
    let case = "bool Run(object x) { switch (x) { case Limit: return true; } return false; }";
    [is, case].map(|run| {
        let edges = references(&format!("{LIMITS}\n{}", code.replace("RUN", run)));
        let named = edges.iter().filter_map(|edge| edge.split_once(".Run -> "));
        let named: Vec<&str> = named.map(|(_, target)| target).collect();
        named.join(",")
    })
}

/// A constant is that of the innermost scope having one: what each type around
/// declares or inherits, then what the `using`s of each namespace bring.
#[test]
fn a_pattern_of_csharp_names_the_nearest_constant() {
    for (code, meant) in [
        // Inherited, from two levels up and from a class in parts.
        (
            "=== Use.cs\nusing Qa.Shared;\nnamespace Qa.App;\nclass Use : Meter { RUN }",
            "Qa.Shared.Gauge.Limit",
        ),
        (
            "=== Use.cs\nusing Qa.Shared;\nnamespace Qa.App;\nclass Use : Split { RUN }",
            "Qa.Shared.Split.Limit",
        ),
        // Of another part of the class.
        (
            "=== Use.A.cs\nnamespace Qa.App;\npartial class Use { const int Limit = 1; }\n=== Use.B.cs\nnamespace Qa.App;\npartial class Use { RUN }",
            "Qa.App.Use.Limit",
        ),
        // Of an outer class, which declares or inherits it.
        (
            "=== Use.A.cs\nnamespace Qa.App;\npartial class Outer { const int Limit = 1; }\n=== Use.B.cs\nnamespace Qa.App;\npartial class Outer { class Use { RUN } }",
            "Qa.App.Outer.Limit",
        ),
        (
            "=== Use.cs\nusing Qa.Shared;\nnamespace Qa.App;\nclass Outer : Meter { class Use { RUN } }",
            "Qa.Shared.Gauge.Limit",
        ),
        // An inherited one hides that of an outer class, and that of a `using static`.
        (
            "=== Use.cs\nusing Qa.Shared;\nusing static Qa.Shared.Limits;\nnamespace Qa.App;\nclass Outer : Split\n{\n    class Use : Meter { RUN }\n}",
            "Qa.Shared.Gauge.Limit",
        ),
        // The `using static` of a namespace hides that of the file.
        (
            "=== Use.cs\nusing static Qa.Shared.Limits;\nnamespace Qa.App { using static Qa.Shared.Others; class Use { RUN } }",
            "Qa.Shared.Others.Limit",
        ),
        (
            "=== Use.cs\nusing static Qa.Shared.Limits;\nnamespace Qa.App { using static Qa.Shared.Meter; class Use { RUN } }",
            "Qa.Shared.Limits.Limit",
        ),
        // A class does not have the constants of the interfaces it implements.
        (
            "=== Use.cs\nusing Qa.Shared;\nusing static Qa.Shared.Limits;\nnamespace Qa.App;\nclass Use : ILimited { RUN }",
            "Qa.Shared.Limits.Limit",
        ),
        (
            "=== Use.cs\nusing Qa.Shared;\nnamespace Qa.App;\ninterface Use : ILimited { RUN }",
            "Qa.Shared.ILimited.Limit",
        ),
    ] {
        assert_eq!(limits_meant(code), [meant; 2], "{code}");
    }
}

/// `x is Limit` is a type wherever one of that name is in scope, and any other
/// pattern what the innermost scope has. The only class of that name in the
/// repository comes last.
#[test]
fn a_pattern_of_csharp_may_name_a_type() {
    let (class, constant) = ("Qa.Billing.Limit", "Qa.Shared.Gauge.Limit");
    for (code, meant) in [
        // A superclass is nearer than any namespace.
        (
            "=== Use.cs\nusing Qa.Shared;\nusing Qa.Billing;\nnamespace Qa.App;\nclass Use : Gauge { RUN }",
            [class, constant],
        ),
        (
            "=== Use.cs\nusing Qa.Shared;\nnamespace Qa.Billing;\nclass Use : Gauge { RUN }",
            [class, constant],
        ),
        // The own namespace is nearer than a `using static` of the file, not
        // than one of an inner namespace.
        (
            "=== Use.cs\nusing static Qa.Shared.Limits;\nnamespace Qa.Billing;\nclass Use { RUN }",
            [class, class],
        ),
        (
            "=== Use.cs\nnamespace Qa.Billing.Setup { using static Qa.Shared.Limits; class Use { RUN } }",
            [class, "Qa.Shared.Limits.Limit"],
        ),
        // An alias, also of a type that is outside the repository, or that is
        // named from the namespace around.
        (
            "=== Use.cs\nusing static Qa.Shared.Limits;\nusing Limit = Qa.Shared.Meter;\nnamespace Qa.App;\nclass Use { RUN }",
            ["Qa.Shared.Meter"; 2],
        ),
        (
            "=== Use.cs\nusing static Qa.Shared.Limits;\nnamespace Qa.Shared.App { using Limit = Meter; class Use { RUN } }",
            ["Qa.Shared.Meter"; 2],
        ),
        (
            "=== Use.cs\nusing static Qa.Shared.Limits;\nusing Limit = System.Int32;\nnamespace Qa.App;\nclass Use { RUN }",
            ["", ""],
        ),
        (
            "=== Use.cs\nusing Qa.Shared;\nusing Limit = Qa.Shared.Meter;\nnamespace Qa.App;\nclass Use : Gauge { RUN }",
            ["Qa.Shared.Meter", constant],
        ),
        // Neither a constant nor a type is in scope.
        (
            "=== Use.cs\nusing Qa.Shared;\nnamespace Qa.App;\nclass Use { RUN }",
            [class, class],
        ),
        (
            "=== Use.cs\nnamespace Qa.App;\nclass Use { RUN }\n=== Other.cs\nnamespace Qa.Other;\nclass Limit { }",
            ["", ""],
        ),
    ] {
        assert_eq!(limits_meant(code), meant, "{code}");
    }
}

/// Only a constant is meant by a pattern: whatever else is called so does not
/// stop the lookup of the type.
#[test]
fn a_pattern_of_csharp_names_no_other_member() {
    for member in [
        "protected int Limit { get; set; }",
        "protected int Limit;",
        "protected static readonly int Limit = 1;",
        "protected int Limit() { return 1; }",
    ] {
        let code = format!(
            "=== Page.cs\nnamespace Qa.App;\nclass Page {{ {member} }}\n=== Use.cs\nnamespace Qa.App;\nclass Use : Page {{ RUN }}"
        );
        assert_eq!(limits_meant(&code), ["Qa.Billing.Limit"; 2], "{member}");
    }
}

/// A type names what those nested in it do, which is read from where it is.
#[test]
fn a_pattern_of_a_nested_type_of_csharp_is_read_from_it() {
    let tree = format!(
        "{LIMITS}
=== Use.cs
using Qa.Shared;
namespace Qa.App;
public class Outer
{{
    private class Inner : Gauge
    {{
        private bool Run(int x) {{ return x is not Limit; }}
        private bool Ready => 3 is Limit;
    }}
}}
"
    );
    let mut edges = references(&tree);
    edges.retain(|edge| edge.contains("Limit"));
    assert_eq!(
        edges,
        [
            "Qa.App.Outer -> Qa.Shared.Gauge.Limit",
            "Qa.App.Outer.Inner -> Qa.Shared.Gauge.Limit",
            "Qa.App.Outer.Inner.Run -> Qa.Shared.Gauge.Limit",
        ]
    );
}

/// Each name of a pattern of C#, whatever it is in, is a constant or a type.
#[test]
fn every_name_of_a_pattern_of_csharp_is_read() {
    for body in [
        "return x is Low or High or Circle;",
        "return x is not Low and not (High or Circle);",
        "return x is Low || x is High || x is Circle;",
        "return x is Low && y && x is High && y && x is Circle && y;",
        "return x is not Low && x is not High && x is not Circle;",
        "return x is Low ? y : x is High ? y : x is Circle;",
        "switch (x) { case Low: case High when y: case Circle: return true; } return y;",
        "return x switch { Low => y, High when y => y, Circle => y, _ => y };",
        "return x is { Size: Low, Owner: { Size: not High }, Shape: Circle };",
        "return x is [Low, High, Circle];",
        "return (x, x, x) switch { (Low, High, Circle) => y, _ => y };",
        "return x is (Low, _) && x is ((High, _), Circle);",
        "return x is Circle(Low, High);",
        "return x is Circle(Low, Size: High) && y;",
        "return x is Circle(Low, High) circle;",
    ] {
        let tree = format!(
            "
=== Shared.cs
namespace Qa.Shared;
public class Gauge {{ protected const int Low = 1; protected const int High = 2; }}
public class Circle {{ }}
=== Other.cs
namespace Qa.Other;
public class Low {{ }}
public class High {{ }}
=== Use.cs
using Qa.Shared;
namespace Qa.App;
class Use : Gauge {{ bool Run(object x, bool y) {{ {body} }} }}
"
        );
        let edges = references(&tree);
        let named = edges.iter().filter_map(|edge| edge.split_once(".Run -> "));
        assert_eq!(
            named.map(|(_, target)| target).collect::<Vec<_>>(),
            [
                "Qa.Shared.Circle",
                "Qa.Shared.Gauge.High",
                "Qa.Shared.Gauge.Low"
            ],
            "{body}"
        );
    }
}

/// The base of a Python class is what its module or its import says, even one
/// of the name of the class, which that name stands for from there on.
#[test]
fn a_python_class_may_bear_the_name_of_its_base() {
    let tree = "
=== qa/models.py
class User:
    def save(self): pass
class Page:
    def load(self): pass
=== qa/admin.py
from qa import models
from qa.models import Page
class User(models.User):
    def save(self): super().save()
class Page(Page):
    def show(self): self.load()
def run(page):
    page = Page()
    page.show()
=== qa/other.py
class User:
    def save(self): pass
";
    assert_eq!(
        edges_of_tree(tree, &RelationshipType::Extends),
        ["Page -> Page", "User -> User"]
    );
    assert_eq!(
        edges_of_tree(tree, &RelationshipType::Calls),
        [
            "Page.show -> Page.load",
            "User.save -> User.save",
            "run -> Page",
            "run -> Page.show",
        ]
    );
}

/// Issue #245: a type of another language declared under the same path, as one
/// without a namespace is, hides none and is none.
#[test]
fn a_type_is_one_of_the_languages_of_its_file() {
    let declared = "
=== Usage.cs
namespace Qa;
public class Usage { public Usage(int a) { } public int Total() => 0; }
=== Reply.cs
namespace Qa;
public class Reply { public Usage Item; }
=== Other.cs
namespace Qa;
public class Other { public int Total() => 0; }
=== Use.cs
using Qa;
namespace App;
class Use {
    void Make() { new Usage(1); }
    int Go(Reply r) => r.Item.Total();
    Library Field;
}
class Sub : Usage { }
=== Bare.cs
class Plain { public int Run() => 0; }
class Asks : Plain { int Go(Plain p) => p.Run(); }
=== Motor.java
public class Motor { public static int start() { return 0; } }
=== Car.java
class Car extends Motor { Motor motor; int go(Motor m) { return Motor.start() + m.start(); } Library field; }
=== Wheel.kt
open class Wheel { fun turn() {} }
fun spin() {}
=== Bike.kt
class Bike : Wheel() { fun go(w: Wheel) { w.turn(); spin() } }
";
    let homonyms = "
=== a.ts
export class Usage { total() {} }
export class Library {}
export class Plain { Run() {} }
export class Motor { start() {} }
export function spin() {}
=== a.py
class Reply:
    pass
class Wheel:
    def turn(self): pass
def spin(): pass
=== a.h
struct Usage { int a; };
struct Motor { int b; };
";
    let of_types = |tree: &str| {
        let kinds = [
            RelationshipType::Calls,
            RelationshipType::Extends,
            RelationshipType::References,
        ];
        kinds.map(|kind| located_edges_of_tree(tree, &kind))
    };
    let alone = of_types(declared);
    let [calls, extends, references] = &alone;
    for (edges, edge) in [
        (calls, "Use.cs#App.Use.Make -> Usage.cs#Qa.Usage.Usage"),
        (calls, "Use.cs#App.Use.Go -> Usage.cs#Qa.Usage.Total"),
        (calls, "Bare.cs#Asks.Go -> Bare.cs#Plain.Run"),
        (calls, "Car.java#Car.go -> Motor.java#Motor.start"),
        (calls, "Bike.kt#Bike.go -> Wheel.kt#Wheel.turn"),
        (calls, "Bike.kt#Bike.go -> Wheel.kt#spin"),
        (extends, "Use.cs#App.Sub -> Usage.cs#Qa.Usage"),
        (extends, "Bare.cs#Asks -> Bare.cs#Plain"),
        (extends, "Car.java#Car -> Motor.java#Motor"),
        (extends, "Bike.kt#Bike -> Wheel.kt#Wheel"),
        (references, "Use.cs#App.Use.Go -> Reply.cs#Qa.Reply"),
    ] {
        assert!(edges.iter().any(|it| it == edge), "{edge}: {edges:#?}");
    }
    let beside = of_types(&format!("{homonyms}{}", declared.trim_start_matches('\n')));
    assert_eq!(beside, alone);
}
