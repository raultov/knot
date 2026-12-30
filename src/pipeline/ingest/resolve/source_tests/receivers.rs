//! The calls on a value, in every language but Rust: the method is that of the
//! type its file tells, or else the only one it may be.

use super::super::test_utils::edges_of_tree;
use crate::models::RelationshipType;

fn calls(tree: &str) -> Vec<String> {
    edges_of_tree(tree, &RelationshipType::Calls)
}

/// Java: the type of a field, of a parameter, of a variable, of what a method
/// returns and of an outer class.
#[test]
fn a_java_method_is_that_of_its_receiver() {
    let tree = "
=== qa/Link.java
package qa;
public class Link {
    void close() {}
    Conn open() { return null; }
}
=== qa/Conn.java
package qa;
public class Conn { void close() {} }
=== qa/Pool.java
package qa;
public class Pool {
    private Link link;
    void close() { link.close(); }
    void field() { this.link.close(); }
    void param(Link given) { given.close(); }
    void local() { var made = make(); made.close(); }
    void created() { var made = new Link(); made.close(); }
    void chained() { make().open().close(); }
    void peer(Pool other) { other.close(); other.make().close(); }
    void outside(java.io.Closeable other) { other.close(); }
    Link make() { return null; }
    class Inner {
        void close() {}
        void outer() { Pool.this.close(); }
        void own() { this.close(); close(); }
    }
}
";
    assert_eq!(
        calls(tree),
        [
            "qa.Pool.Inner.outer -> qa.Pool.close",
            "qa.Pool.Inner.own -> qa.Pool.Inner.close",
            "qa.Pool.chained -> qa.Conn.close",
            "qa.Pool.chained -> qa.Link.open",
            "qa.Pool.chained -> qa.Pool.make",
            "qa.Pool.close -> qa.Link.close",
            "qa.Pool.created -> qa.Link",
            "qa.Pool.created -> qa.Link.close",
            "qa.Pool.field -> qa.Link.close",
            "qa.Pool.local -> qa.Link.close",
            "qa.Pool.local -> qa.Pool.make",
            "qa.Pool.param -> qa.Link.close",
            "qa.Pool.peer -> qa.Link.close",
            "qa.Pool.peer -> qa.Pool.close",
            "qa.Pool.peer -> qa.Pool.make",
        ]
    );
}

/// Kotlin: the same, with properties, inferred types and labels.
#[test]
fn a_kotlin_method_is_that_of_its_receiver() {
    let tree = "
=== qa/Link.kt
package qa
class Conn { fun close() {} }
class Link { fun close() {}
  fun open(): Conn = TODO() }
=== qa/Pool.kt
package qa
class Pool(private val link: Link) {
    private val other: Link = link
    private val made = Link()
    val later by lazy { Link() }
    fun close() { link.close() }
    fun field() { other.close() }
    fun inferred() { made.close() }
    fun param(given: Link) { given.close() }
    fun nullable(given: Link?) { given?.close(); given!!.close() }
    fun local() { val here = Link(); here.close() }
    fun chained() { make().open().close() }
    fun cast(given: Any) { (given as Link).close(); if (given is Link) given.close() }
    fun outside(other: java.io.Closeable) { other.close() }
    fun lambda(given: Link) { given.apply { open() } }
    fun make(): Link = link
    inner class Inner {
        fun close() {}
        fun outer() { this@Pool.close() }
        fun own() { this@Inner.close() }
    }
}
";
    assert_eq!(
        calls(tree),
        [
            "qa.Pool.Inner.outer -> qa.Pool.close",
            "qa.Pool.Inner.own -> qa.Pool.Inner.close",
            "qa.Pool.cast -> qa.Link.close",
            "qa.Pool.chained -> qa.Conn.close",
            "qa.Pool.chained -> qa.Link.open",
            "qa.Pool.chained -> qa.Pool.make",
            "qa.Pool.close -> qa.Link.close",
            "qa.Pool.field -> qa.Link.close",
            "qa.Pool.inferred -> qa.Link.close",
            "qa.Pool.later -> qa.Link",
            "qa.Pool.local -> qa.Link",
            "qa.Pool.local -> qa.Link.close",
            "qa.Pool.made -> qa.Link",
            "qa.Pool.nullable -> qa.Link.close",
            "qa.Pool.param -> qa.Link.close",
        ]
    );
}

/// C#: the same, with properties.
#[test]
fn a_csharp_method_is_that_of_its_receiver() {
    let tree = "
=== Link.cs
namespace Qa;
public class Conn { public void Close() {} }
public class Link
{
    public void Close() {}
    public Conn Open() => null;
}
=== Pool.cs
namespace Qa;
public class Pool
{
    private Link link;
    public Link Prop { get; set; }
    void Close() { link.Close(); }
    void Property() { Prop.Close(); this.Prop.Close(); }
    void Param(Link given) { given.Close(); given?.Close(); }
    void Local() { var here = new Link(); here.Close(); }
    void Chained() { Make().Open().Close(); }
    void Outside(System.IDisposable other) { other.Close(); }
    void Pattern(object other) { if (other is Link told) told.Close(); }
    void Each(List<Link> all) { foreach (var one in all) one.Close(); }
    Link Make() => link;
}
";
    assert_eq!(
        calls(tree),
        [
            "Qa.Pool.Chained -> Qa.Conn.Close",
            "Qa.Pool.Chained -> Qa.Link.Open",
            "Qa.Pool.Chained -> Qa.Pool.Make",
            "Qa.Pool.Close -> Qa.Link.Close",
            "Qa.Pool.Each -> Qa.Link.Close",
            "Qa.Pool.Local -> Qa.Link",
            "Qa.Pool.Local -> Qa.Link.Close",
            "Qa.Pool.Param -> Qa.Link.Close",
            "Qa.Pool.Pattern -> Qa.Link.Close",
            "Qa.Pool.Property -> Qa.Link.Close",
        ]
    );
}

/// Groovy: the same, a value declared with `def` having the type of what it is
/// given.
#[test]
fn a_groovy_method_is_that_of_its_receiver() {
    let tree = "
=== qa/Link.groovy
package qa
class Conn { void close() {} }
class Link {
    void close() {}
    Conn open() { null }
}
=== qa/Pool.groovy
package qa
class Pool {
    Link link
    void close() { link.close() }
    void field() { this.link.close() }
    void param(Link given) { given.close() }
    void local() { def here = new Link(); here.close() }
    void typed() { Conn here = make().open(); here.close() }
    void chained() { make().open().close() }
    void outside(Closeable other) { other.close() }
    Link make() { link }
}
";
    assert_eq!(
        calls(tree),
        [
            "qa.Pool.chained -> qa.Conn.close",
            "qa.Pool.chained -> qa.Link.open",
            "qa.Pool.chained -> qa.Pool.make",
            "qa.Pool.close -> qa.Link.close",
            "qa.Pool.field -> qa.Link.close",
            "qa.Pool.local -> qa.Link",
            "qa.Pool.local -> qa.Link.close",
            "qa.Pool.param -> qa.Link.close",
            "qa.Pool.typed -> qa.Conn.close",
            "qa.Pool.typed -> qa.Link.open",
            "qa.Pool.typed -> qa.Pool.make",
        ]
    );
}

/// C++: the same, through a pointer or a reference.
#[test]
fn a_cpp_method_is_that_of_its_receiver() {
    let tree = "
=== link.hpp
class Conn {
public:
    void close() {}
};
class Link {
public:
    void close() {}
    Conn open() { return Conn(); }
};
=== pool.hpp
#include \"link.hpp\"
class Pool {
public:
    Link link;
    Link* ptr;
    void close() { link.close(); }
    void pointer() { ptr->close(); }
    void field() { this->link.close(); }
    void param(Link& given) { given.close(); }
    void local() { Link here; here.close(); }
    void inferred() { auto here = make(); here.close(); }
    void chained() { make().open().close(); }
    void outside(std::fstream& other) { other.close(); }
    Link make() { return link; }
};
";
    assert_eq!(
        calls(tree),
        [
            "Link::open -> Conn",
            "Pool::chained -> Conn::close",
            "Pool::chained -> Link::open",
            "Pool::chained -> Pool::make",
            "Pool::close -> Link::close",
            "Pool::field -> Link::close",
            "Pool::inferred -> Link::close",
            "Pool::inferred -> Pool::make",
            "Pool::local -> Link",
            "Pool::local -> Link::close",
            "Pool::param -> Link::close",
            "Pool::pointer -> Link::close",
        ]
    );
}

/// TypeScript: the same, with parameter properties.
#[test]
fn a_typescript_method_is_that_of_its_receiver() {
    let tree = "
=== src/link.ts
export class Conn { close() {} }
export class Link {
  close() {}
  open(): Conn { return new Conn(); }
}
=== src/pool.ts
import { Link } from './link';
export class Pool {
  private other: Link;
  constructor(private link: Link) {}
  close() { this.link.close(); }
  field() { this.other.close(); }
  param(given: Link) { given.close(); }
  optional(given?: Link | null) { given?.close(); given!.close(); }
  local() { const here = new Link(); here.close(); }
  chained() { this.make().open().close(); }
  self(peer: Pool) { peer.close(); }
  cast(given: unknown) { (given as Link).close(); }
  outside(other: WebSocket) { other.close(); }
  make(): Link { return this.link; }
}
";
    assert_eq!(
        calls(tree),
        [
            "Link.open -> Conn",
            "Pool.cast -> Link.close",
            "Pool.chained -> Conn.close",
            "Pool.chained -> Link.open",
            "Pool.chained -> Pool.make",
            "Pool.close -> Link.close",
            "Pool.field -> Link.close",
            "Pool.local -> Link",
            "Pool.local -> Link.close",
            "Pool.optional -> Link.close",
            "Pool.param -> Link.close",
            "Pool.self -> Pool.close",
        ]
    );
}

/// JavaScript, which writes no type: what is created tells it.
#[test]
fn a_javascript_method_is_that_of_its_receiver() {
    let tree = "
=== src/link.js
export class Link { close() {} }
=== src/pool.js
import { Link } from './link';
export class Pool {
  constructor(link) {
    this.link = link;
    this.made = new Link();
  }
  close() { this.link.close(); }
  field() { this.made.close(); }
  local() { const here = new Link(); here.close(); }
  self() { const me = this; me.close(); }
  chained() { this.open().close(); }
  open() { return new Link(); }
}
";
    assert_eq!(
        calls(tree),
        [
            "Pool.chained -> Link.close",
            "Pool.chained -> Pool.open",
            "Pool.close -> Link.close",
            "Pool.constructor -> Link",
            "Pool.field -> Link.close",
            "Pool.local -> Link",
            "Pool.local -> Link.close",
            "Pool.open -> Link",
            "Pool.self -> Pool.close",
        ]
    );
}

/// Python: annotations, creations and what `with` gives.
#[test]
fn a_python_method_is_that_of_its_receiver() {
    let tree = "
=== qa/link.py
class Link:
    def close(self): pass
=== qa/pool.py
from qa.link import Link
class Pool:
    def __init__(self, link: \"Link\"):
        self.link = link
        self.made = Link()
    def close(self): self.link.close()
    def field(self): self.made.close()
    def param(self, given: \"Link\"): given.close()
    def optional(self, given: Link | None): given.close()
    def local(self):
        here = Link()
        here.close()
    def managed(self):
        with Link() as here:
            here.close()
    def outside(self, path: Path):
        path.close()
";
    assert_eq!(
        calls(tree),
        [
            "Pool.__init__ -> Link",
            "Pool.close -> Link.close",
            "Pool.field -> Link.close",
            "Pool.local -> Link",
            "Pool.local -> Link.close",
            "Pool.managed -> Link",
            "Pool.managed -> Link.close",
            "Pool.optional -> Link.close",
            "Pool.param -> Link.close",
        ]
    );
}

/// The methods of a builder give it back, `build` gives what it builds: as a
/// type nested in it or beside it, inherited methods included.
#[test]
fn a_chain_of_a_builder_is_followed() {
    let tree = "
=== qa/Request.java
package qa;
public class Request {
    public static Builder builder() { return null; }
    public Builder mutate() { return null; }
    public String url() { return \"\"; }
    public abstract static class AbstractBuilder<B> { public B url(String url) { return null; } }
    public static class Builder extends AbstractBuilder<Builder> {
        public Builder header(String name) { return this; }
        public String getName() { return \"\"; }
        public Request build() { return null; }
    }
}
=== qa/Page.java
package qa;
public class Page { public static PageBuilder newBuilder() { return null; } public void show() {} }
=== qa/PageBuilder.java
package qa;
public class PageBuilder {
    public PageBuilder size(int n) { return this; }
    public Page build() { return null; }
    public void show() {}
}
=== qa/Use.java
package qa;
public class Use {
    void nested() { Request.builder().url(\"a\").header(\"b\").build().url(); }
    void instance(Request request) { request.mutate().url(\"a\").build(); }
    void beside() { Page.newBuilder().size(1).build().show(); }
    void other() { Request.builder().getName().url(\"c\"); Request.of().url(\"d\"); }
    void outside() { Other.builder().url(\"a\").header(\"b\").build(); }
    static class Builder {
        public Builder url(String url) { return this; }
        public Use build() { return null; }
    }
}
";
    assert_eq!(
        calls(tree),
        [
            "qa.Use.beside -> qa.Page.newBuilder",
            "qa.Use.beside -> qa.Page.show",
            "qa.Use.beside -> qa.PageBuilder.build",
            "qa.Use.beside -> qa.PageBuilder.size",
            "qa.Use.instance -> qa.Request.AbstractBuilder.url",
            "qa.Use.instance -> qa.Request.Builder.build",
            "qa.Use.instance -> qa.Request.mutate",
            "qa.Use.nested -> qa.Request.AbstractBuilder.url",
            "qa.Use.nested -> qa.Request.Builder.build",
            "qa.Use.nested -> qa.Request.Builder.header",
            "qa.Use.nested -> qa.Request.builder",
            "qa.Use.nested -> qa.Request.url",
            "qa.Use.other -> qa.Request.Builder.getName",
            "qa.Use.other -> qa.Request.builder",
        ]
    );
}

/// Kotlin: a method hides the functions extending its type, but for those
/// taking other arguments; a property of its name is not called.
#[test]
fn an_extension_takes_what_a_method_does_not() {
    let tree = "
=== qa/Response.kt
package qa
class Response {
    class Builder {
        var body: Any? = null
        fun head(name: String): Builder = this
        fun body(text: String): Builder = this
        fun build(): Response = Response()
    }
}
=== qa/a/Use.kt
package qa.a
import qa.Response
class Use {
    fun own() { Response.Builder().head(\"a\").body(\"b\").build() }
    fun extended() { Response.Builder().head(\"a\").apply { }.body(1, \"b\").build() }
    fun other() { load().wrap().trimmed() }
    private fun Response.Builder.body(size: Int, text: String) = apply { }
}
fun Response.wrap(): Int = 1
=== qa/b/Other.kt
package qa.b
import qa.Response
fun Response.wrap(): Int = 2
";
    assert_eq!(
        calls(tree),
        [
            "qa.Response.Builder.build -> qa.Response",
            "qa.a.Use.extended -> qa.Response.Builder",
            "qa.a.Use.extended -> qa.Response.Builder.build",
            "qa.a.Use.extended -> qa.Response.Builder.head",
            "qa.a.Use.extended -> qa.a.Use.body",
            "qa.a.Use.other -> qa.a.wrap",
            "qa.a.Use.own -> qa.Response.Builder",
            "qa.a.Use.own -> qa.Response.Builder.body",
            "qa.a.Use.own -> qa.Response.Builder.build",
            "qa.a.Use.own -> qa.Response.Builder.head",
        ]
    );
}

/// Kotlin: a value named like a type that has no such method is of another one,
/// which the only function of that name in sight extends.
#[test]
fn a_value_named_after_another_type_takes_an_extension() {
    let tree = "
=== qa/client/HttpResponse.kt
package qa.client
class HttpResponse
fun HttpResponse.bodyAsText(): String = \"\"
fun HttpResponse.hidden(): String = \"\"
fun HttpResponse.close() {}
class Fixture { fun HttpResponse.dump() {} }
=== qa/api/Response.kt
package qa.api
class Response { fun code(): Int = 1 }
=== qa/test/PageTest.kt
package qa.test
import qa.api.*
import qa.client.*
class PageTest {
    fun load() {
        val response = client.get(\"/\")
        response.bodyAsText()
        response.code()
        response.close()
        response.dump()
    }
}
=== qa/test/OtherTest.kt
package qa.test
import qa.api.*
class OtherTest {
    fun load() {
        val response = client.get(\"/\")
        response.hidden()
    }
}
";
    assert_eq!(
        calls(tree),
        [
            "qa.test.PageTest.load -> qa.api.Response.code",
            "qa.test.PageTest.load -> qa.client.bodyAsText",
        ]
    );
}

/// What a file declares says what its values are where few types have the
/// method, or where types are written, and never of a name of the standard
/// library nor of what a call gives.
#[test]
fn a_value_is_of_a_type_of_its_file_when_little_else_is() {
    let tree = "
=== src/a.ts
export class Lamp { dim() {} close() {} glow() {} }
export function few(lamps) { for (const one of lamps) one.dim(); }
export function many(lamps) { for (const one of lamps) one.glow(); }
export function standard(lamps) { for (const one of lamps) one.close(); }
export function result(lamps) { lamps.first().dim(); }
export const made = {
  list() { return [] },
  all() { return this.list(); },
};
=== src/b.ts
export class B1 { dim() {} glow() {} list() {} }
export class B2 { glow() {} list() {} }
export class B3 { glow() {} list() {} }
export class B4 { list() {} }
=== qa/Lamp.java
package qa;
class Lamp { void glow() {} void close() {} }
class Hall {
    void many(java.util.List lamps) { for (var one : lamps) one.glow(); }
    void standard(java.util.List lamps) { for (var one : lamps) one.close(); }
    void result(java.util.List lamps) { lamps.get(0).glow(); }
}
class A1 { void close() {} }
=== qa/Other.java
package qa;
class O1 { void glow() {} } class O2 { void glow() {} } class O3 { void glow() {} } class O4 { void glow() {} }
";
    assert_eq!(
        calls(tree),
        [
            "all -> list",
            "few -> Lamp.dim",
            "qa.Hall.many -> qa.Lamp.glow",
        ]
    );
}

/// C++: `Repo()` makes an object, unless it is a function.
#[test]
fn a_cpp_object_is_made_by_naming_its_class() {
    let tree = "
=== repo.hpp
class Repo {
public:
    void save();
    static Repo* get_instance();
};
class Other { public: void save(); };
Other* GetOther();
=== use.cpp
#include \"repo.hpp\"
void made() { Repo().save(); }
void shared() { Repo::get_instance()->save(); }
void given() { GetOther()->save(); }
";
    assert_eq!(
        calls(tree),
        [
            "given -> GetOther",
            "given -> Other::save",
            "made -> Repo",
            "made -> Repo::save",
            "shared -> Repo::get_instance",
            "shared -> Repo::save",
        ]
    );
}
