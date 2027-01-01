//! Several projects of a repository that each declare a type of one FQN
//! (issue #289).

use super::super::test_utils::{lined_edges_of_tree, located_edges_of_tree};
use crate::models::RelationshipType;

/// The edges of `tree` that leave a file whose path starts with `from`, with
/// `root`, what the paths of the project hold before the names of the files,
/// left out.
fn edges_from(tree: &str, rel_type: &RelationshipType, from: &str, root: &str) -> Vec<String> {
    let edges = located_edges_of_tree(tree, rel_type).into_iter();
    let edges = edges.filter(|edge| edge.starts_with(from));
    edges.map(|edge| edge.replace(root, "")).collect()
}

/// Two modules, each with a `Service` extending a class of its own, and a page
/// using it.
const JAVA_MODULES: &str = "
=== billing/src/main/java/qa/BillingBase.java
package qa;

public class BillingBase {
    public void refresh() {}
    public void close() {}
    public void close(boolean now) {}
}
=== billing/src/main/java/qa/Named.java
package qa;

public interface Named {
    void save();
}
=== billing/src/main/java/qa/Service.java
package qa;

public class Service extends BillingBase implements Named {
    public static final int MAX = 1;
    public void save() {}
    public void save(int times, int pause) {}
    public void onlyBilling() {}
}
=== orders/src/main/java/qa/OrdersBase.java
package qa;

public class OrdersBase {
    public void refresh() {}
    public void close(boolean now) {}
}
=== orders/src/main/java/qa/Named.java
package qa;

public interface Named {
    void save();
}
=== orders/src/main/java/qa/Service.java
package qa;

public class Service extends OrdersBase implements Named {
    public static final int MAX = 2;
    public void save() { save(1); }
    public void save(int times) { this.refresh(); super.refresh(); onlyBilling(); this.onlyBilling(); }
}
=== orders/src/main/java/qa/Page.java
package qa;

public class Page {
    private Service service;
    void save() { service.save(); }
    void saveTimes() { service.save(1); }
    void refresh() { service.refresh(); }
    void close() { service.close(true); }
    void create() { new Service(); }
    int max() { return Service.MAX; }
    void missing() { service.onlyBilling(); }
}
";

#[test]
fn java_code_calls_the_class_of_its_module() {
    let calls = edges_from(
        JAVA_MODULES,
        &RelationshipType::Calls,
        "orders/",
        "/src/main/java/qa",
    );
    assert_eq!(
        calls,
        [
            "orders/Page.java#qa.Page.close -> orders/OrdersBase.java#qa.OrdersBase.close",
            "orders/Page.java#qa.Page.create -> orders/Service.java#qa.Service",
            "orders/Page.java#qa.Page.refresh -> orders/OrdersBase.java#qa.OrdersBase.refresh",
            "orders/Page.java#qa.Page.save -> orders/Service.java#qa.Service.save",
            "orders/Page.java#qa.Page.saveTimes -> orders/Service.java#qa.Service.save",
            "orders/Service.java#qa.Service.save -> orders/OrdersBase.java#qa.OrdersBase.refresh",
            "orders/Service.java#qa.Service.save -> orders/Service.java#qa.Service.save",
        ]
    );
}

#[test]
fn java_classes_extend_those_of_their_module() {
    let edges = |rel_type| edges_from(JAVA_MODULES, &rel_type, "orders/", "/src/main/java/qa");
    assert_eq!(
        edges(RelationshipType::Extends),
        ["orders/Service.java#qa.Service -> orders/OrdersBase.java#qa.OrdersBase"]
    );
    assert_eq!(
        edges(RelationshipType::Implements),
        ["orders/Service.java#qa.Service -> orders/Named.java#qa.Named"]
    );
    assert_eq!(
        edges(RelationshipType::Overrides),
        ["orders/Service.java#qa.Service.save -> orders/Named.java#qa.Named.save"]
    );
    let elsewhere: Vec<String> = edges(RelationshipType::References)
        .into_iter()
        .filter(|edge| edge.contains("-> billing"))
        .collect();
    assert!(elsewhere.is_empty(), "{elsewhere:?}");
}

/// A module declaring none has the nearest one, whose supertypes are those its
/// own module declares.
#[test]
fn java_code_calls_the_nearest_class_of_another_module() {
    let tree = "
=== shop/a/src/main/java/qa/Base.java
package qa;

public class Base {
    public void refresh() {}
}
=== shop/a/src/main/java/qa/Service.java
package qa;

public class Service {
    public void save() {}
    public Reply ask() { return null; }
}
=== shop/a/src/main/java/qa/Reply.java
package qa;

public class Reply {
    public void read() {}
}
=== store/b/src/main/java/qa/Base.java
package qa;

public class Base {
    public void refresh() {}
}
=== store/b/src/main/java/qa/Service.java
package qa;

public class Service extends Base {
    public void save() {}
    public Reply ask() { return null; }
}
=== store/b/src/main/java/qa/Reply.java
package qa;

public class Reply {
    public void read() {}
    public void onlyOfB() {}
}
=== store/c/src/main/java/qa/web/Page.java
package qa.web;

import qa.Service;

public class Page {
    private Service service;
    void save() { service.save(); }
    void refresh() { service.refresh(); }
    void read() { service.ask().read(); }
}
=== tools/src/main/java/qa/tools/Tool.java
package qa.tools;

import qa.Reply;
import qa.Service;

public class Tool {
    void refresh(Service service) { service.refresh(); }
    void read(Reply reply) { reply.onlyOfB(); }
}
";
    let calls = |from| edges_from(tree, &RelationshipType::Calls, from, "/src/main/java/qa");
    assert_eq!(
        calls("store/c"),
        [
            "store/c/web/Page.java#qa.web.Page.read -> store/b/Reply.java#qa.Reply.read",
            "store/c/web/Page.java#qa.web.Page.read -> store/b/Service.java#qa.Service.ask",
            "store/c/web/Page.java#qa.web.Page.refresh -> store/b/Base.java#qa.Base.refresh",
            "store/c/web/Page.java#qa.web.Page.save -> store/b/Service.java#qa.Service.save",
        ]
    );
    // Of two as near, the one having the method.
    assert_eq!(
        calls("tools"),
        [
            "tools/tools/Tool.java#qa.tools.Tool.read -> store/b/Reply.java#qa.Reply.onlyOfB",
            "tools/tools/Tool.java#qa.tools.Tool.refresh -> store/b/Base.java#qa.Base.refresh",
        ]
    );
}

/// The members a class inherits, and the types nested in one, are told apart
/// as it is.
#[test]
fn java_nested_types_are_those_of_the_module() {
    let module = |name: &str, base: &str| {
        format!(
            "
=== {name}/src/main/java/qa/{base}.java
package qa;

public class {base} {{
    public static class Builder {{
        public Builder url(String url) {{ return this; }}
        public Request build() {{ return null; }}
    }}
}}
=== {name}/src/main/java/qa/Request.java
package qa;

public class Request extends {base} {{
    public static Builder builder() {{ return new Builder(); }}
    public void send() {{}}
}}
=== {name}/src/main/java/qa/Client.java
package qa;

public class Client {{
    void run() {{ Request.builder().url(\"/\").build().send(); }}
    void named(Request.Builder builder) {{ builder.build(); }}
}}"
        )
    };
    let tree = module("a", "Alpha") + &module("b", "Beta");
    let calls = edges_from(&tree, &RelationshipType::Calls, "b/", "/src/main/java/qa");
    assert_eq!(
        calls,
        [
            "b/Client.java#qa.Client.named -> b/Beta.java#qa.Beta.Builder.build",
            "b/Client.java#qa.Client.run -> b/Beta.java#qa.Beta.Builder.build",
            "b/Client.java#qa.Client.run -> b/Beta.java#qa.Beta.Builder.url",
            "b/Client.java#qa.Client.run -> b/Request.java#qa.Request.builder",
            "b/Client.java#qa.Client.run -> b/Request.java#qa.Request.send",
            "b/Request.java#qa.Request.builder -> b/Beta.java#qa.Beta.Builder",
        ]
    );
}

/// Of the types that imports on demand may give, the one meant is that of the
/// module, but the package of the file comes first, as the language has it: the
/// module may use what another one adds to it.
#[test]
fn java_imports_on_demand_give_the_type_of_the_module() {
    let tree = "
=== a/src/main/java/qa/api/User.java
package qa.api;

public class User {
    public void rename() {}
}
=== a/src/main/java/qa/web/Item.java
package qa.web;

public class Item {
    public void rename() {}
}
=== b/src/main/java/qa/model/User.java
package qa.model;

public class User {
    public void rename() {}
}
=== b/src/main/java/qa/model/Item.java
package qa.model;

public class Item {
    public void rename() {}
}
=== b/src/main/java/qa/web/Page.java
package qa.web;

import qa.api.*;
import qa.model.*;

public class Page {
    void user(User user) { user.rename(); }
    void item(Item item) { item.rename(); }
}
";
    let calls = edges_from(tree, &RelationshipType::Calls, "b/", "/src/main/java/qa");
    assert_eq!(
        calls,
        [
            "b/web/Page.java#qa.web.Page.item -> a/web/Item.java#qa.web.Item.rename",
            "b/web/Page.java#qa.web.Page.user -> b/model/User.java#qa.model.User.rename",
        ]
    );
}

/// Without a `src`, the class meant is the nearest one alone.
#[test]
fn java_modules_without_src_are_told_apart() {
    let module = |name: &str, base: &str| {
        format!(
            "
=== {name}/qa/{base}.java
package qa;

public class {base} {{
    public void refresh() {{}}
    public void of{base}() {{}}
}}
=== {name}/qa/Service.java
package qa;

public class Service extends {base} {{
}}
=== {name}/qa/web/Page.java
package qa.web;

import qa.Service;

public class Page {{
    void refresh(Service service) {{ service.refresh(); service.ofAlpha(); }}
}}"
        )
    };
    let tree = module("a", "Alpha") + &module("b", "Beta");
    assert_eq!(
        edges_from(&tree, &RelationshipType::Calls, "b/", "/qa"),
        ["b/web/Page.java#qa.web.Page.refresh -> b/Beta.java#qa.Beta.refresh"]
    );
}

#[test]
fn kotlin_code_calls_what_its_module_declares() {
    let module = |name: &str, base: &str| {
        format!(
            "
=== {name}/src/main/kotlin/qa/{base}.kt
package qa

open class {base} {{
    fun refresh() {{}}
}}
=== {name}/src/main/kotlin/qa/Service.kt
package qa

class Service : {base}() {{
    fun save() {{}}
    companion object {{
        fun create(): Service = Service()
    }}
}}

fun {base}.show() {{}}

fun Service.print() {{}}

fun helper(times: Int) {{}}
=== {name}/src/main/kotlin/qa/Page.kt
package qa

class Page(private val service: Service) {{
    fun save() {{ service.save() }}
    fun refresh() {{ service.refresh() }}
    fun show() {{ service.show() }}
    fun print() {{ service.print() }}
    fun help() {{ helper(1) }}
    fun create() {{ Service.create().save() }}
}}"
        )
    };
    let tree = module("a", "Alpha")
        + &module("b", "Beta")
        + "
=== a/src/main/kotlin/qa/More.kt
package qa

fun helper(times: Int, pause: Int) {}
=== b/src/main/kotlin/qa/Other.kt
package qa

fun other() { helper(1, 2) }
";
    let calls = edges_from(&tree, &RelationshipType::Calls, "b/", "/src/main/kotlin/qa");
    assert_eq!(
        calls,
        [
            // Several modules may each add an overload of a function.
            "b/Other.kt#qa.other -> a/More.kt#qa.helper",
            "b/Page.kt#qa.Page.create -> b/Service.kt#qa.Service.create",
            "b/Page.kt#qa.Page.create -> b/Service.kt#qa.Service.save",
            "b/Page.kt#qa.Page.help -> b/Service.kt#qa.helper",
            "b/Page.kt#qa.Page.print -> b/Service.kt#qa.print",
            "b/Page.kt#qa.Page.refresh -> b/Beta.kt#qa.Beta.refresh",
            "b/Page.kt#qa.Page.save -> b/Service.kt#qa.Service.save",
            "b/Page.kt#qa.Page.show -> b/Service.kt#qa.show",
            "b/Service.kt#qa.Service.create -> b/Service.kt#qa.Service",
        ]
    );
}

/// An `expect` class and its `actual` ones are one class of a module: each
/// source set has its own, and the others both.
#[test]
fn kotlin_source_sets_declare_one_class() {
    let tree = "
=== io/src/commonMain/kotlin/qa/Store.kt
package qa

expect class Store {
    fun read()
}
=== io/src/commonMain/kotlin/qa/Common.kt
package qa

fun common(store: Store) { store.read() }
=== io/src/jvmMain/kotlin/qa/Store.kt
package qa

actual class Store {
    actual fun read() {}
    fun onlyOnJvm() {}
}
=== io/src/jvmMain/kotlin/qa/Jvm.kt
package qa

fun jvm(store: Store) { store.read() }
=== io/src/jvmTest/kotlin/qa/JvmTest.kt
package qa

fun jvmTest(store: Store) { store.onlyOnJvm() }
";
    let calls = edges_from(tree, &RelationshipType::Calls, "io/", "/kotlin/qa");
    assert_eq!(
        calls,
        [
            "io/src/commonMain/Common.kt#qa.common -> io/src/commonMain/Store.kt#qa.Store.read",
            "io/src/jvmMain/Jvm.kt#qa.jvm -> io/src/jvmMain/Store.kt#qa.Store.read",
            "io/src/jvmTest/JvmTest.kt#qa.jvmTest -> io/src/jvmMain/Store.kt#qa.Store.onlyOnJvm",
        ]
    );
}

/// The same with a `src` for each source set: a class of the common one has the
/// supertypes that the source set of the caller declares.
#[test]
fn kotlin_classes_extend_those_of_the_source_set_of_the_caller() {
    let platform = |name: &str| {
        format!(
            "
=== net/{name}/src/qa/Selectable.kt
package qa

actual abstract class Selectable {{
    fun interest() {{}}
    fun of_{name}() {{}}
}}
=== net/{name}/src/qa/SocketImpl.kt
package qa

class SocketImpl : NamedSocket() {{
    fun read() {{ interest() }}
}}
=== net/{name}/src/qa/Channel.kt
package qa

class Channel(private val socket: SocketImpl) {{
    fun send() {{ socket.interest(); socket.of_jvm(); socket.close() }}
}}"
        )
    };
    let tree = platform("jvm")
        + &platform("web")
        + "
=== net/common/src/qa/Selectable.kt
package qa

expect abstract class Selectable()
=== net/common/src/qa/SocketBase.kt
package qa

abstract class SocketBase : Selectable() {
    fun close() {}
}
=== net/common/src/qa/NamedSocket.kt
package qa

abstract class NamedSocket : SocketBase()
";
    let calls = |from| edges_from(&tree, &RelationshipType::Calls, from, "/src/qa");
    assert_eq!(
        calls("net/web"),
        [
            "net/web/Channel.kt#qa.Channel.send -> net/common/SocketBase.kt#qa.SocketBase.close",
            "net/web/Channel.kt#qa.Channel.send -> net/web/Selectable.kt#qa.Selectable.interest",
            "net/web/SocketImpl.kt#qa.SocketImpl.read -> net/web/Selectable.kt#qa.Selectable.interest",
        ]
    );
    assert_eq!(calls("net/jvm").len(), 4);
}

/// A function handing over to an overload of its file calls the one taking what
/// it gives, and not itself for taking anything.
#[test]
fn kotlin_functions_call_their_overloads() {
    let tree = "
=== net/common/src/qa/Socket.kt
package qa

expect fun socket(size: Int, name: String = \"a\"): String
=== net/jvm/src/qa/Socket.kt
package qa

fun socket(size: Int = 1): String = socket(size, \"b\")

actual fun socket(size: Int, name: String): String = name
";
    let calls = lined_edges_of_tree(tree, &RelationshipType::Calls);
    assert_eq!(
        calls,
        ["net/jvm/src/qa/Socket.kt:3#qa.socket -> net/jvm/src/qa/Socket.kt:5#qa.socket"]
    );
}

/// In C# a class has the supertypes its own project gives it, whatever the one
/// of the caller declares.
#[test]
fn csharp_classes_extend_those_of_their_own_project() {
    let project = |name: &str, member: &str| {
        format!(
            "
=== src/{name}/{name}.csproj
<Project Sdk=\"Microsoft.NET.Sdk\"></Project>
=== src/{name}/Entity.cs
namespace Qa;

public class Entity
{{
    public void {member}() {{}}
}}"
        )
    };
    let tree = project("Core", "Save")
        + &project("App", "Show")
        + "
=== src/Core/Order.cs
namespace Qa;

public class Order : Entity {}
=== src/App/Page.cs
namespace Qa;

public class Page
{
    void Run(Order order) { order.Save(); order.Show(); }
}
";
    assert_eq!(
        edges_from(&tree, &RelationshipType::Calls, "src/App", "src/"),
        ["App/Page.cs#Qa.Page.Run -> Core/Entity.cs#Qa.Entity.Save"]
    );
}

/// Issue #307: and the constants that a pattern names are those of its own
/// project, which a `using static` or a superclass brings.
#[test]
fn csharp_patterns_name_the_constants_of_their_own_project() {
    let project = |name: &str| {
        format!(
            "
=== src/{name}/{name}.csproj
<Project Sdk=\"Microsoft.NET.Sdk\"></Project>
=== src/{name}/Limits.cs
namespace Qa;

public static class Limits {{ public const int Low = 1; }}
public class Gauge {{ protected const int High = 2; }}
=== src/{name}/Page.cs
using static Qa.Limits;

namespace Qa;

public class Page : Gauge
{{
    bool Run(int x) {{ return x is Low or High; }}
}}"
        )
    };
    let tree = project("App") + &project("Core");
    let mut named = edges_from(&tree, &RelationshipType::References, "src/Core", "src/");
    named.retain(|edge| edge.contains(".Run -> "));
    assert_eq!(
        named,
        [
            "Core/Page.cs#Qa.Page.Run -> Core/Limits.cs#Qa.Gauge.High",
            "Core/Page.cs#Qa.Page.Run -> Core/Limits.cs#Qa.Limits.Low",
        ]
    );
}

#[test]
fn groovy_code_calls_the_class_of_its_module() {
    let module = |name: &str, base: &str| {
        format!(
            "
=== {name}/src/main/groovy/qa/{base}.groovy
package qa

class {base} {{
    void refresh() {{}}
}}
=== {name}/src/main/groovy/qa/Service.groovy
package qa

class Service extends {base} {{
    String title
    void save() {{ refresh() }}
}}
=== {name}/src/main/groovy/qa/Page.groovy
package qa

class Page {{
    Service service
    void save() {{ service.save() }}
    void refresh() {{ service.refresh() }}
}}"
        )
    };
    let tree = module("a", "Alpha") + &module("b", "Beta");
    let calls = edges_from(&tree, &RelationshipType::Calls, "b/", "/src/main/groovy/qa");
    assert_eq!(
        calls,
        [
            "b/Page.groovy#qa.Page.refresh -> b/Beta.groovy#qa.Beta.refresh",
            "b/Page.groovy#qa.Page.save -> b/Service.groovy#qa.Service.save",
            "b/Service.groovy#qa.Service.save -> b/Beta.groovy#qa.Beta.refresh",
        ]
    );
}

/// A project of C# is what the directory of a `.csproj` holds: the parts of a
/// class in its files are one class, and a class of another project is not.
const CSHARP_PROJECTS: &str = "
=== src/Billing/Billing.csproj
<Project Sdk=\"Microsoft.NET.Sdk\"></Project>
=== src/Billing/BillingBase.cs
namespace Qa;

public class BillingBase
{
    public void Refresh() {}
    public virtual void Close() {}
}
=== src/Billing/Service.cs
namespace Qa;

public partial class Service : BillingBase
{
    public Service(int times) {}
    public void Save() {}
    public override void Close() {}
    public void OnlyBilling() {}
}
=== src/Orders/Orders.csproj
<Project Sdk=\"Microsoft.NET.Sdk\"></Project>
=== src/Orders/OrdersBase.cs
namespace Qa;

public class OrdersBase
{
    public void Refresh() {}
    public virtual void Close() {}
}
=== src/Orders/Service.cs
namespace Qa;

public partial class Service
{
    public Service(int times) {}
    public void Save() { Load(); }
    public override void Close() {}
}
=== src/Orders/Generated/Service.g.cs
namespace Qa;

public partial class Service : OrdersBase
{
    public void Load() { Save(); Refresh(); }
}
=== src/Orders/Page.cs
namespace Qa;

public class Page
{
    private Service _service;
    void Save() { _service.Save(); }
    void Load() { _service.Load(); }
    void Refresh() { _service.Refresh(); }
    void Create() { new Service(1); }
    void Missing() { _service.OnlyBilling(); }
}
=== src/Orders/Generated/Generated.cs
namespace Qa.Generated;

public class Generated
{
    void Save(Service service) { service.Save(); }
}
=== src/Web/Web.csproj
<Project Sdk=\"Microsoft.NET.Sdk\"></Project>
=== src/Web/Controller.cs
namespace Qa.Web;

public class Controller
{
    void Load(Service service) { service.Load(); }
}
";

#[test]
fn csharp_code_calls_the_class_of_its_project() {
    let calls = edges_from(
        CSHARP_PROJECTS,
        &RelationshipType::Calls,
        "src/Orders",
        "src/",
    );
    assert_eq!(
        calls,
        [
            "Orders/Generated/Generated.cs#Qa.Generated.Generated.Save -> Orders/Service.cs#Qa.Service.Save",
            "Orders/Generated/Service.g.cs#Qa.Service.Load -> Orders/OrdersBase.cs#Qa.OrdersBase.Refresh",
            "Orders/Generated/Service.g.cs#Qa.Service.Load -> Orders/Service.cs#Qa.Service.Save",
            "Orders/Page.cs#Qa.Page.Create -> Orders/Service.cs#Qa.Service.Service",
            "Orders/Page.cs#Qa.Page.Load -> Orders/Generated/Service.g.cs#Qa.Service.Load",
            "Orders/Page.cs#Qa.Page.Refresh -> Orders/OrdersBase.cs#Qa.OrdersBase.Refresh",
            "Orders/Page.cs#Qa.Page.Save -> Orders/Service.cs#Qa.Service.Save",
            "Orders/Service.cs#Qa.Service.Save -> Orders/Generated/Service.g.cs#Qa.Service.Load",
        ]
    );
    // Of two as near, the one having the method.
    assert_eq!(
        edges_from(CSHARP_PROJECTS, &RelationshipType::Calls, "src/Web", "src/"),
        [
            "Web/Controller.cs#Qa.Web.Controller.Load -> Orders/Generated/Service.g.cs#Qa.Service.Load"
        ]
    );
}

/// An extension method is called without naming the class holding it, which
/// hides none of those that other projects declare under its name.
#[test]
fn csharp_extension_methods_are_seen_in_all_projects() {
    let project = |name: &str, methods: &str| {
        format!(
            "
=== src/{name}/{name}.csproj
<Project Sdk=\"Microsoft.NET.Sdk\"></Project>
=== src/{name}/Extensions.cs
namespace Qa;

public static class ServiceExtensions
{{
    {methods}
}}"
        )
    };
    let tree = project(
        "Core",
        "public static void AddCore(this IServices services) {}
    public static void AddAll(this IServices services) {}",
    ) + &project(
        "Web",
        "public static void AddWeb(this IServices services) {}
    public static void AddAll(this IServices services) {}",
    ) + "
=== src/Web/Startup.cs
namespace Qa.Web;

public class Startup
{
    void Configure(IServices services) { services.AddCore(); services.AddWeb(); services.AddAll(); }
}
";
    assert_eq!(
        edges_from(&tree, &RelationshipType::Calls, "src/Web", "src/"),
        [
            "Web/Startup.cs#Qa.Web.Startup.Configure -> Core/Extensions.cs#Qa.ServiceExtensions.AddCore",
            "Web/Startup.cs#Qa.Web.Startup.Configure -> Web/Extensions.cs#Qa.ServiceExtensions.AddAll",
            "Web/Startup.cs#Qa.Web.Startup.Configure -> Web/Extensions.cs#Qa.ServiceExtensions.AddWeb",
        ]
    );
}

#[test]
fn csharp_methods_override_those_of_their_project() {
    let overrides = located_edges_of_tree(CSHARP_PROJECTS, &RelationshipType::Overrides);
    assert_eq!(
        overrides,
        [
            "src/Billing/Service.cs#Qa.Service.Close -> src/Billing/BillingBase.cs#Qa.BillingBase.Close",
            "src/Orders/Service.cs#Qa.Service.Close -> src/Orders/OrdersBase.cs#Qa.OrdersBase.Close",
        ]
    );
}

/// A file under no `.csproj` may be compiled in any project that links it, so
/// what it declares is never out of sight, but comes last.
#[test]
fn csharp_files_of_no_project_are_seen_by_all() {
    let tree = "
=== samples/Service.cs
namespace Qa;

public partial class Service
{
    public void Save() {}
    public void Share() {}
}
=== src/App/App.csproj
<Project Sdk=\"Microsoft.NET.Sdk\"></Project>
=== src/App/Service.App.cs
namespace Qa;

public partial class Service
{
    public void Save() {}
}
=== src/App/Page.cs
namespace Qa;

public class Page
{
    void Run(Service service) { service.Save(); service.Share(); }
}
";
    assert_eq!(
        edges_from(tree, &RelationshipType::Calls, "src/App", "src/App/"),
        [
            "Page.cs#Qa.Page.Run -> samples/Service.cs#Qa.Service.Share",
            "Page.cs#Qa.Page.Run -> Service.App.cs#Qa.Service.Save",
        ]
    );
}

/// The part of a class in such a file has what those of the projects declare,
/// and gives them what it declares. A copy of the class is no part of it.
#[test]
fn csharp_methods_override_those_of_the_parts_in_no_project() {
    let tree = "
=== shared/Service.Shared.cs
namespace Qa;

public partial class Service : IStore
{
    public virtual void Load() {}
    public void Close() {}
}
=== copies/Service.cs
namespace Qa;

public class Service : IStore
{
    public virtual void Save() {}
}
=== src/App/App.csproj
<Project Sdk=\"Microsoft.NET.Sdk\"></Project>
=== src/App/IStore.cs
namespace Qa;

public interface IStore
{
    void Save();
}
=== src/App/IClosed.cs
namespace Qa;

public interface IClosed
{
    void Close();
}
=== src/App/Service.cs
namespace Qa;

public partial class Service : IClosed
{
    public virtual void Save() {}
}
=== src/App/Special.cs
namespace Qa;

public class Special : Service
{
    public override void Save() {}
    public override void Load() {}
}
";
    assert_eq!(
        located_edges_of_tree(tree, &RelationshipType::Overrides),
        [
            "copies/Service.cs#Qa.Service.Save -> src/App/IStore.cs#Qa.IStore.Save",
            "shared/Service.Shared.cs#Qa.Service.Close -> src/App/IClosed.cs#Qa.IClosed.Close",
            "src/App/Service.cs#Qa.Service.Save -> src/App/IStore.cs#Qa.IStore.Save",
            "src/App/Special.cs#Qa.Special.Load -> shared/Service.Shared.cs#Qa.Service.Load",
            "src/App/Special.cs#Qa.Special.Save -> src/App/Service.cs#Qa.Service.Save",
        ]
    );
}

/// Without any `.csproj`, as in Unity, the parts of a class are wherever its
/// repository has them.
#[test]
fn csharp_repositories_without_projects_are_one() {
    let tree = "
=== Assets/Scripts/Player.cs
public partial class Player : Actor
{
    void Run() { Jump(); Refresh(); }
}
=== Assets/Scripts/Actor.cs
public class Actor
{
    public void Refresh() {}
}
=== Assets/Generated/Player.g.cs
public partial class Player
{
    public void Jump() { Refresh(); }
}
";
    assert_eq!(
        located_edges_of_tree(tree, &RelationshipType::Calls),
        [
            "Assets/Generated/Player.g.cs#Player.Jump -> Assets/Scripts/Actor.cs#Actor.Refresh",
            "Assets/Scripts/Player.cs#Player.Run -> Assets/Generated/Player.g.cs#Player.Jump",
            "Assets/Scripts/Player.cs#Player.Run -> Assets/Scripts/Actor.cs#Actor.Refresh",
        ]
    );
}
