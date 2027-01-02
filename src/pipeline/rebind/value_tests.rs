//! Issue #313: the calls on the values whose type only their name tells, once
//! the class of that name inherits from another one, or is added or deleted.

use std::collections::BTreeSet;

use super::test_utils::{Tree, rerun};

/// The files of `tree`, each one after a line `=== <path>`, with `supertype`
/// for `$S` and, in lower case, for `$s`, or without what is written between
/// `<|` and `|>` when there is none.
fn tree_with(tree: &str, supertype: Option<&str>) -> Tree {
    let files = tree.split("\n=== ").filter_map(|it| it.split_once('\n'));
    let files = files.filter(|(path, _)| !path.is_empty());
    let text = |text: &str| {
        let parts = text.split("<|").map(|part| match part.split_once("|>") {
            Some((written, rest)) if supertype.is_some() => format!("{written}{rest}"),
            Some((_, rest)) => rest.to_string(),
            None => part.to_string(),
        });
        let name = supertype.unwrap_or("Load");
        let text = parts.collect::<String>().replace("$S", name);
        text.replace("$s", &name.to_lowercase())
    };
    files
        .map(|(path, content)| (path.to_string(), text(content)))
        .collect()
}

/// How `bigDisk`, whose type no file writes, has the `fetch` of `$S`, by
/// language.
const FORMS: &[(&str, &str)] = &[
    (
        "TypeScript",
        r#"
=== Load.ts
export class Load { fetch() {} }
=== Save.ts
export class Save { fetch() {} }
=== BigDisk.ts
import { Load } from "./Load";
import { Save } from "./Save";
export class BigDisk<| extends $S|> {}
=== App.ts
export function run(c: any) { const bigDisk = c.get(); bigDisk.fetch(); }
export class Page { private big_disk: any; open() { this.big_disk.fetch(); } }
"#,
    ),
    (
        "TypeScript, a class higher",
        r#"
=== Load.ts
export class Load { fetch() {} }
=== Save.ts
export class Save { fetch() {} }
=== Mid.ts
import { Load } from "./Load";
import { Save } from "./Save";
export class Mid<| extends $S|> {}
=== BigDisk.ts
import { Mid } from "./Mid";
export class BigDisk extends Mid {}
=== App.ts
export function run(c: any) { const bigDisk = c.get(); bigDisk.fetch(); }
"#,
    ),
    (
        "TypeScript, a superclass by another name",
        r#"
=== Load.ts
export class Load { fetch() {} }
=== Save.ts
export class Save { fetch() {} }
=== kinds.ts
<|export { $S as Base } from "./$S";|>
=== BigDisk.ts
import { Base } from "./kinds";
export class BigDisk extends Base {}
=== App.ts
export function run(c: any) { const bigDisk = c.get(); bigDisk.fetch(); }
"#,
    ),
    (
        "TypeScript, a superclass of a namespace",
        r#"
=== Load.ts
export class Load { fetch() {} }
=== Save.ts
export class Save { fetch() {} }
=== kinds.ts
<|export { $S as Base } from "./$S";|>
=== BigDisk.ts
import * as kinds from "./kinds";
export class BigDisk extends kinds.Base {}
=== App.ts
export function run(c: any) { const bigDisk = c.get(); bigDisk.fetch(); }
"#,
    ),
    (
        "JavaScript, a superclass exported by default",
        r#"
=== Load.js
export default class Load { fetch() {} }
=== Save.js
export default class Save { fetch() {} }
=== kinds.js
<|export { default } from "./$S";|>
=== BigDisk.js
import Base from "./kinds";
export default class BigDisk extends Base {}
=== App.js
export function run(c) { const bigDisk = c.get(); bigDisk.fetch(); }
"#,
    ),
    (
        "JavaScript, a class higher by another name",
        r#"
=== Load.js
export class Load { fetch() {} }
=== Save.js
export class Save { fetch() {} }
=== Mid.js
import { Load } from "./Load"; import { Save } from "./Save";
export default class Mid<| extends $S|> {}
=== BigDisk.js
import Other from "./Mid";
export class BigDisk extends Other {}
=== App.js
export function run(c) { const bigDisk = c.get(); bigDisk.fetch(); }
"#,
    ),
    (
        "JavaScript, CommonJS",
        r#"
=== Load.js
class Load { fetch() {} }
module.exports = { Load };
=== Save.js
class Save { fetch() {} }
module.exports = { Save };
=== BigDisk.js
const { Load } = require("./Load");
const { Save } = require("./Save");
class BigDisk<| extends $S|> {}
module.exports = BigDisk;
=== App.js
module.exports = function run(c) { const bigDisk = c.get(); bigDisk.fetch(); };
"#,
    ),
    (
        "Python",
        r#"
=== load.py
class Load:
    def fetch(self): pass
=== save.py
class Save:
    def fetch(self): pass
=== big_disk.py
from load import Load
from save import Save
class BigDisk<|($S)|>:
    pass
=== app.py
def run(c):
    big_disk = c.get()
    big_disk.fetch()
class Page:
    def open(self):
        self._big_disk.fetch()
"#,
    ),
    (
        "Python, a class higher by another name",
        r#"
=== shop/__init__.py
=== shop/load.py
class Load:
    def fetch(self): pass
=== shop/save.py
class Save:
    def fetch(self): pass
=== shop/kinds.py
<|from shop.$s import $S as Base|>
=== shop/mid.py
from shop.kinds import Base
class Mid(Base):
    pass
=== shop/big_disk.py
from shop import mid
class BigDisk(mid.Mid):
    pass
=== app.py
def run(c):
    big_disk = c.get()
    big_disk.fetch()
"#,
    ),
    (
        "Java",
        r#"
=== q/Load.java
package q; public class Load { public void fetch() {} }
=== q/Save.java
package q; public class Save { public void fetch() {} }
=== q/BigDisk.java
package q; public class BigDisk<| extends $S|> { }
=== q/App.java
package q; public class App { Object bigDisk; void run(Ctx c) { var bigDisk = c.get(); bigDisk.fetch(); } }
"#,
    ),
    (
        "Java, a class of the same name in another module",
        r#"
=== bills/src/main/java/q/BigDisk.java
package q; public class BigDisk { public void fetch() {} }
=== orders/src/main/java/q/BigDisk.java
package q; <|public class BigDisk { }|>
=== orders/src/main/java/q/App.java
package q; public class App { void run(Ctx c) { var bigDisk = c.get(); bigDisk.fetch(); } }
"#,
    ),
    (
        "Java, a class without the method",
        r#"
=== q/Load.java
package q; public class Load { public void fetch() {} }
=== q/BigDisk.java
package q; <|public class BigDisk { }|>
=== q/App.java
package q; public class App { void run(Ctx c) { var bigDisk = c.get(); bigDisk.fetch(); } }
"#,
    ),
    (
        "Java, an interface of a class higher",
        r#"
=== q/Load.java
package q; public interface Load { default void fetch() {} }
=== q/Save.java
package q; public interface Save { default void fetch() {} }
=== q/Mid.java
package q; public class Mid<| implements $S|> { }
=== q/BigDisk.java
package q; public class BigDisk extends Mid { }
=== q/App.java
package q; public class App { void run(Ctx c) { var bigDisk = c.get(); bigDisk.fetch(); } }
"#,
    ),
    (
        "Kotlin",
        r#"
=== q/Load.kt
package q
open class Load { fun fetch() {} }
=== q/Save.kt
package q
open class Save { fun fetch() {} }
=== q/BigDisk.kt
package q
class BigDisk<| : $S()|>
=== q/App.kt
package q
fun run(c: Ctx) { val bigDisk = c.get(); bigDisk.fetch() }
"#,
    ),
    (
        "Kotlin, an extension of an interface",
        r#"
=== q/Load.kt
package q
interface Load
fun Load.fetch() {}
=== q/Save.kt
package q
interface Save
fun Save.fetch() {}
=== q/BigDisk.kt
package q
class BigDisk<| : $S|>
=== q/App.kt
package q
fun run(c: Ctx) { val bigDisk = c.get(); bigDisk.fetch() }
"#,
    ),
    (
        "Kotlin, a class of Java",
        r#"
=== q/Load.java
package q; public class Load { public void fetch() {} }
=== q/Save.java
package q; public class Save { public void fetch() {} }
=== q/BigDisk.java
package q; public class BigDisk<| extends $S|> { }
=== q/App.kt
package q
fun run(c: Ctx) { val bigDisk = c.get(); bigDisk.fetch() }
"#,
    ),
    (
        "Groovy",
        r#"
=== q/Load.groovy
package q
class Load { void fetch() {} }
=== q/Save.groovy
package q
class Save { void fetch() {} }
=== q/BigDisk.groovy
package q
class BigDisk<| extends $S|> { }
=== q/App.groovy
package q
class App { void run(c) { def bigDisk = c.get(); bigDisk.fetch() } }
"#,
    ),
    (
        "C#",
        r#"
=== Load.cs
namespace Q; public class Load { public void Fetch() {} }
=== Save.cs
namespace Q; public class Save { public void Fetch() {} }
=== BigDisk.cs
namespace Q; public class BigDisk<| : $S|> { }
=== App.cs
namespace Q; public class App { object _bigDisk; void Run(Ctx c) { var bigDisk = c.Get(); bigDisk.Fetch(); } }
"#,
    ),
    (
        "C#, a part of the class",
        r#"
=== Load.cs
namespace Q; public class Load { public void Fetch() {} }
=== Save.cs
namespace Q; public class Save { public void Fetch() {} }
=== BigDisk.cs
namespace Q; public partial class BigDisk { }
=== BigDisk.part.cs
namespace Q; public partial class BigDisk<| : $S|> { }
=== App.cs
namespace Q; public class App { void Run(Ctx c) { var bigDisk = c.Get(); bigDisk.Fetch(); } }
"#,
    ),
    (
        "C#, an extension of an interface",
        r#"
=== Load.cs
namespace Q; public interface ILoad { } public static class L { public static void Fetch(this ILoad it) {} }
=== Save.cs
namespace Q; public interface ISave { } public static class S { public static void Fetch(this ISave it) {} }
=== BigDisk.cs
namespace Q; public class BigDisk<| : I$S|> { }
=== App.cs
namespace Q; public class App { void Run(Ctx c) { var bigDisk = c.Get(); bigDisk.Fetch(); } }
"#,
    ),
    (
        "C++",
        r#"
=== Load.h
class Load { public: void fetch() {} };
=== Save.h
class Save { public: void fetch() {} };
=== disk.h
#include "Load.h"
#include "Save.h"
class BigDisk<| : public $S|> { };
=== App.cpp
#include "disk.h"
void run(Ctx *c) { auto bigDisk = c->get(); bigDisk->fetch(); }
void of_member(Ctx *c) { auto m_big_disk = c->get(); m_big_disk->fetch(); }
void of_last_words(Ctx *c) { auto mainBigDisk = c->get(); mainBigDisk->fetch(); }
"#,
    ),
    (
        "C++, another name of a class higher",
        r#"
=== Load.h
class Load { public: void fetch() {} };
=== Save.h
class Save { public: void fetch() {} };
=== kinds.h
<|typedef $S Base;|>
=== mid.h
#include "kinds.h"
class Mid : public Base { };
=== disk.h
#include "mid.h"
typedef Mid BigDisk;
=== App.cpp
#include "disk.h"
void run(Ctx *c) { auto bigDisk = c->get(); bigDisk->fetch(); }
"#,
    ),
    (
        "C++, a name after the last words of the value",
        r#"
=== disk.h
class BigDisk { public: void fetch() {} };
class Other { public: void fetch() {} };
=== main.h
<|class MainBigDisk { };|>
=== App.cpp
#include "disk.h"
void run(Ctx *c) { auto mainBigDisk = c->get(); mainBigDisk->fetch(); }
"#,
    ),
    (
        "Objective-C",
        r#"
=== Load.m
@interface Load : NSObject
- (void)fetch;
@end
@implementation Load
- (void)fetch {}
@end
=== Save.m
@interface Save : NSObject
- (void)fetch;
@end
@implementation Save
- (void)fetch {}
@end
=== BigDisk.m
@interface BigDisk<| : $S|>
@end
=== App.m
@interface App : NSObject
@end
@implementation App
- (void)run:(id)c { id bigDisk = [c get]; [bigDisk fetch]; }
@end
"#,
    ),
    (
        "Objective-C, a protocol of a part of a class higher",
        r#"
=== Load.h
@protocol Load
- (void)fetch;
@end
=== Save.h
@protocol Save
- (void)fetch;
@end
=== Mid.h
@interface Mid : NSObject
@end
=== Mid+Extra.h
@interface Mid (Extra)<| <$S>|>
@end
=== BigDisk.h
@interface BigDisk : Mid
@end
=== App.m
@interface App : NSObject
@end
@implementation App
- (void)run:(id)c { id bigDisk = [c get]; [bigDisk fetch]; }
@end
"#,
    ),
    (
        "Objective-C, a property of a class with a protocol",
        r#"
=== Load.h
@protocol Load
- (void)fetch;
@end
=== Save.h
@protocol Save
- (void)fetch;
@end
=== BigDisk.h
@interface BigDisk : NSObject<| <$S>|>
@end
=== App.m
@interface App : NSObject
@property id bigDisk;
@end
@implementation App
- (void)run { [self.bigDisk fetch]; [_bigDisk fetch]; }
@end
"#,
    ),
];

/// How a class has the `fetch` of `$S` through what its module takes from
/// others, or through a class without a name, `Sub` naming the class, and how
/// that `fetch` is the one that others override.
const THROUGH_OTHERS: &[(&str, &str)] = &[
    (
        "TypeScript, everything of a module",
        r#"
=== Load.ts
export class Base { fetch() {} }
=== Save.ts
export class Base { fetch() {} }
=== kinds.ts
<|export * from "./$S";|>
=== index.ts
export * from "./kinds";
=== BigDisk.ts
import { Base } from "./index";
export class BigDisk extends Base {}
=== Sub.ts
import { BigDisk } from "./BigDisk";
export class Sub extends BigDisk { own() { this.fetch(); } }
=== App.ts
export function run(c: any) { const bigDisk = c.get(); bigDisk.fetch(); }
"#,
    ),
    (
        "TypeScript, a namespace",
        r#"
=== Load.ts
export class Base { fetch() {} }
=== Save.ts
export class Base { fetch() {} }
=== kinds.ts
<|export * from "./$S";|>
=== BigDisk.ts
import * as kinds from "./kinds";
export class BigDisk extends kinds.Base {}
=== Sub.ts
import { BigDisk } from "./BigDisk";
export class Sub extends BigDisk { own() { this.fetch(); } }
"#,
    ),
    (
        "JavaScript, a class without a name",
        r#"
=== Load.js
export class Load { fetch() {} }
=== Save.js
export class Save { fetch() {} }
=== Mid.js
import { Load } from "./Load";
import { Save } from "./Save";
export default class<| extends $S|> {}
=== BigDisk.js
import Mid from "./Mid";
export class BigDisk extends Mid { own() { this.fetch(); } }
=== App.js
export function run(c) { const bigDisk = c.get(); bigDisk.fetch(); }
"#,
    ),
    (
        "JavaScript, a class without a name higher",
        r#"
=== Load.js
export class Load { fetch() {} }
=== Save.js
export class Save { fetch() {} }
=== Top.js
import { Load } from "./Load";
import { Save } from "./Save";
export class Top<| extends $S|> {}
=== Mid.js
import { Top } from "./Top";
module.exports = class extends Top {};
=== BigDisk.js
const Mid = require("./Mid");
class BigDisk extends Mid { own() { this.fetch(); } }
module.exports = BigDisk;
"#,
    ),
    (
        "Python, everything of a module",
        r#"
=== load.py
class Base:
    def fetch(self): pass
=== save.py
class Base:
    def fetch(self): pass
=== kinds.py
<|from $s import *|>
=== big_disk.py
from kinds import *
class BigDisk(Base):
    pass
=== sub.py
from big_disk import BigDisk
class Sub(BigDisk):
    def own(self): self.fetch()
"#,
    ),
    (
        "Python, a package",
        r#"
=== shop/__init__.py
<|from .$s import *|>
=== shop/load.py
class Base:
    def fetch(self): pass
=== shop/save.py
class Base:
    def fetch(self): pass
=== disks.py
import shop
class BigDisk(shop.Base):
    pass
=== sub.py
from disks import BigDisk
class Sub(BigDisk):
    def own(self): self.fetch()
=== app.py
def run(c):
    big_disk = c.get()
    big_disk.fetch()
"#,
    ),
    (
        "Python, the package around",
        r#"
=== shop/__init__.py
=== shop/load.py
class Base:
    def fetch(self): pass
=== shop/save.py
class Base:
    def fetch(self): pass
=== shop/kinds/__init__.py
<|from ..$s import *|>
=== shop/disks.py
from . import kinds
class BigDisk(kinds.Base):
    pass
=== sub.py
from shop.disks import BigDisk
class Sub(BigDisk):
    def own(self): self.fetch()
"#,
    ),
    (
        "C++, the methods of the class",
        r#"
=== Load.h
class Load { public: virtual void fetch() = 0; };
=== Save.h
class Save { public: virtual void stop() = 0; };
=== Disk.h
#include "Load.h"
#include "Save.h"
class Disk<| : public $S|> { public: void fetch() {} };
=== App.cpp
#include "Load.h"
void run(Ctx *c) { auto thing = c->get(); thing->fetch(); }
"#,
    ),
    (
        "C++, the methods of a class below",
        r#"
=== Load.h
class Load { public: virtual void fetch() = 0; };
=== Save.h
class Save { public: virtual void stop() = 0; };
=== Mid.h
#include "Load.h"
#include "Save.h"
class Mid<| : public $S|> { };
=== Disk.h
#include "Mid.h"
class Disk : public Mid { public: void fetch() {} };
=== App.cpp
#include "Load.h"
void run(Ctx *c) { auto thing = c->get(); thing->fetch(); }
"#,
    ),
    (
        "Kotlin, an object without a name",
        r#"
=== q/Load.kt
package q
open class Load { fun fetch() {} }
=== q/Save.kt
package q
open class Save { fun fetch() {} }
=== q/Holder.kt
package q
object Holder { val thing = object<| : $S()|> {} }
=== q/App.kt
package q
fun run() { Holder.thing.fetch() }
"#,
    ),
];

/// How a class extends one `Base` or another, which has the `fetch` of `$S`:
/// `App` has a value named after the class, and `Typed` names it.
const SAME_NAME: &[(&str, &str)] = &[
    (
        "TypeScript",
        r#"
=== Load.ts
export class Base { fetch() {} }
=== Save.ts
export class Base { fetch() {} }
=== BigDisk.ts
import { Base } from "./$S";
export class BigDisk<| extends Base|> {}
=== Sub.ts
import { BigDisk } from "./BigDisk";
export class Sub extends BigDisk {}
=== Typed.ts
import { Sub } from "./Sub";
export function typed(d: Sub) { d.fetch(); }
=== App.ts
export function run(c: any) { const bigDisk = c.get(); bigDisk.fetch(); }
"#,
    ),
    (
        "JavaScript, a class without a name",
        r#"
=== Load.js
export class Base { fetch() {} }
=== Save.js
export class Base { fetch() {} }
=== Mid.js
import { Base } from "./$S";
export default class<| extends Base|> {}
=== Typed.js
import Mid from "./Mid";
export class Typed extends Mid { own() { this.fetch(); } }
"#,
    ),
    (
        "Python",
        r#"
=== load.py
class Base:
    def fetch(self): pass
=== save.py
class Base:
    def fetch(self): pass
=== big_disk.py
from $s import Base
class BigDisk<|(Base)|>:
    pass
=== app.py
def run(c):
    big_disk = c.get()
    big_disk.fetch()
"#,
    ),
    (
        "Java, an import",
        r#"
=== load/Base.java
package load; public class Base { public void fetch() {} }
=== save/Base.java
package save; public class Base { public void fetch() {} }
=== q/BigDisk.java
package q; import $s.Base; public class BigDisk<| extends Base|> { }
=== q/Typed.java
package q; public class Typed { void typed(BigDisk d) { d.fetch(); } }
=== q/App.java
package q; public class App { void run(Ctx c) { var bigDisk = c.get(); bigDisk.fetch(); } }
"#,
    ),
    (
        "Java, a package and a path",
        r#"
=== load/Base.java
package load; public class Base { public void fetch() {} }
=== save/Base.java
package save; public class Base { public void fetch() {} }
=== q/BigDisk.java
package q; import $s.*; public class BigDisk<| extends Base|> { }
=== q/Other.java
package q; public class Other<| extends $s.Base|> { }
=== q/App.java
package q; public class App { void run(Ctx c) { var bigDisk = c.get(); bigDisk.fetch(); var other = c.get(); other.fetch(); } }
"#,
    ),
    (
        "Kotlin",
        r#"
=== load/Base.kt
package load
open class Base { fun fetch() {} }
=== save/Base.kt
package save
open class Base { fun fetch() {} }
=== q/BigDisk.kt
package q
import $s.Base
class BigDisk<| : Base()|>
=== q/App.kt
package q
fun run(c: Ctx) { val bigDisk = c.get(); bigDisk.fetch() }
"#,
    ),
    (
        "Groovy",
        r#"
=== load/Base.groovy
package load
class Base { void fetch() {} }
=== save/Base.groovy
package save
class Base { void fetch() {} }
=== q/BigDisk.groovy
package q
import $s.Base
class BigDisk<| extends Base|> { }
=== q/App.groovy
package q
class App { void run(c) { def bigDisk = c.get(); bigDisk.fetch() } }
"#,
    ),
    (
        "C#",
        r#"
=== Load.cs
namespace Load { public class Base { public void Fetch() {} } }
=== Save.cs
namespace Save { public class Base { public void Fetch() {} } }
=== BigDisk.cs
using $S;
namespace Q { public class BigDisk<| : Base|> { } }
=== App.cs
namespace Q { public class App { void Run(Ctx c) { var bigDisk = c.Get(); bigDisk.Fetch(); } } }
"#,
    ),
    (
        "C++",
        r#"
=== Load.h
namespace Load { class Base { public: void fetch() {} }; }
=== Save.h
namespace Save { class Base { public: void fetch() {} }; }
=== disk.h
#include "Load.h"
#include "Save.h"
class BigDisk<| : public $S::Base|> {};
=== App.cpp
#include "disk.h"
void run(Ctx *c) { auto bigDisk = c->get(); bigDisk->fetch(); }
"#,
    ),
    (
        "Java, one of no repository",
        r#"
=== load/Base.java
package load; public class Base { public void fetch() {} }
=== q/BigDisk.java
package q; import $s.Base; public class BigDisk<| extends Base|> { }
=== q/App.java
package q; public class App { void run(Ctx c) { var bigDisk = c.get(); bigDisk.fetch(); } }
"#,
    ),
];

/// What the edits of each of `forms` leave aside: the calls of an unchanged file
/// that a full index takes to another `fetch`, or to none.
fn left_by_edits(forms: &[(&str, &str)]) -> Vec<String> {
    let mut wrong = Vec::new();
    for (form, files) in forms {
        let [load, save, none] =
            [Some("Load"), Some("Save"), None].map(|supertype| tree_with(files, supertype));
        let mut without = load.clone();
        without.retain(|file, _| !file.contains("BigDisk") && !file.contains("big_disk"));
        let mut edits = vec![
            ("another supertype", &load, &save),
            ("no supertype", &load, &none),
            ("a supertype", &none, &load),
        ];
        if without.len() < load.len() {
            edits.push(("the class deleted", &load, &without));
            edits.push(("the class added", &without, &load));
        }
        let mut is_bound = false;
        for (edit, before, after) in edits {
            let [bound, other, left] = rerun(before, after);
            is_bound |= !other.is_empty();
            if !left.is_empty() {
                wrong.push(format!("{form}, {edit}: {left:?} left, {bound:?} bound"));
            }
        }
        if !is_bound {
            wrong.push(format!("{form}: no edit changes a call"));
        }
    }
    wrong
}

#[test]
fn a_value_is_bound_as_by_a_full_index() {
    let wrong = left_by_edits(FORMS);
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

#[test]
fn a_supertype_is_followed_through_others() {
    let wrong = left_by_edits(THROUGH_OTHERS);
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// A supertype written as before is another one once its import names another
/// module, which only its binding tells.
#[test]
fn a_supertype_is_told_from_one_of_the_same_name() {
    let wrong = left_by_edits(SAME_NAME);
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// A class without a name, known by the module it is the export of, and a file
/// that has the word which stands for its name.
const WITHOUT_NAME: &str = r#"
=== Load.js
export class Load { fetch() {} }
=== Save.js
export class Save { fetch() {} }
=== Mid.js
import { Load } from "./Load";
import { Save } from "./Save";
export default class<| extends $S|> {}
=== Sub.js
import Mid from "./Mid";
export class Sub extends Mid { own() { this.fetch(); } }
=== Page.js
export default function page(kind) { switch (kind) { default: return kind.fetch(); } }
"#;

/// Objects without a name, in a function whose body is edited.
const OBJECTS: &str = r#"
=== Load.kt
package q
open class Load { fun fetch() {} }
=== Setup.kt
package q
fun setup(c: Ctx) {
<|    c.start()
|>    c.put(object : Token<List<String>>() {})
    c.put(object : Load() {})
}
=== App.kt
package q
// Not anonymous.
fun run(c: Ctx) { c.fetch() }
"#;

/// What has no name is not told by a word: those importing its module are bound
/// again, not every file with a `default`.
#[test]
fn a_class_without_a_name_binds_the_files_importing_it_alone() {
    let [load, save, none] =
        [Some("Load"), Some("Save"), None].map(|supertype| tree_with(WITHOUT_NAME, supertype));
    let mut without = load.clone();
    without.remove("Mid.js");
    for (edit, before, after) in [
        ("another supertype", &load, &save),
        ("no supertype", &load, &none),
        ("the class deleted", &load, &without),
        ("the class added", &without, &load),
    ] {
        let [bound, _, left] = rerun(before, after);
        assert_eq!(bound, BTreeSet::from(["Sub.js".to_string()]), "{edit}");
        assert_eq!(left, BTreeSet::new(), "{edit}");
    }
}

#[test]
fn an_object_on_another_line_binds_no_file() {
    let [longer, shorter] = [Some("Load"), None].map(|lines| tree_with(OBJECTS, lines));
    let [bound, ..] = rerun(&shorter, &longer);
    assert_eq!(bound, BTreeSet::new());
}
