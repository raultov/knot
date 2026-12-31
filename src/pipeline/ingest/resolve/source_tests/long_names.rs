//! Names too long for the indexes of Neo4j (issue #305): one is shortened, and
//! is still one name in its declaration and in what refers to it.

use super::super::test_utils::lined_edges_of_tree;
use crate::models::RelationshipType;

/// In each language, a type `Klass` of `Scope`, its method `helper` and a
/// function `made` giving one, used in every way, beside another type with a
/// method `helper`; and how many edges there are.
const TREES: &[(usize, &str)] = &[
    (
        16,
        "
=== long.ts
export class Klass {
  helper() { return 1; }
  run() { return this.helper(); }
}
export class Child extends Klass {
  own() { return this.helper(); }
  above() { return super.helper(); }
}
export function made(): Klass { return new Klass(); }
export function typed(it: Klass) { return it.helper() + made().helper(); }
namespace Scope { export class Inner { open() {} run() { return this.open(); } } }
=== other.ts
export class Other {
  helper() { return 2; }
  run() { return this.helper(); }
  open() {}
}
=== app.ts
import { Klass, made } from './long';
export function created() { return new Klass().helper(); }
export function given(it: Klass) { return it.helper(); }
export function kept() { const it = made(); return it.helper(); }
export class Far extends Klass {
  far() { return this.helper(); }
}
",
    ),
    (
        9,
        "
=== long.js
class Klass {
  helper() { return 1; }
  run() { return this.helper(); }
}
function made() { return new Klass(); }
module.exports = { Klass, made };
=== other.js
class Other {
  helper() { return 2; }
  run() { return this.helper(); }
}
=== app.js
const { Klass, made } = require('./long');
function created() { const it = new Klass(); return it.helper(); }
function kept() { return made().helper(); }
class Far extends Klass {
  far() { return super.helper(); }
}
",
    ),
    (
        17,
        "
=== qa/Long.java
package Scope;
class Klass {
    int helper() { return 1; }
    int run() { return this.helper(); }
    int bare() { return helper(); }
    static Klass made() { return new Klass(); }
    static class Inner { int in(Klass it) { return it.helper(); } }
}
class Near extends Klass { int near() { return helper(); } }
=== qa/Other.java
package Scope;
class Other {
    int helper() { return 2; }
    int run() { return helper(); }
}
=== qa/app/App.java
package qa.app;
import Scope.Klass;
class App {
    Klass field;
    int created() { return new Klass().helper(); }
    int given(Klass it) { return it.helper(); }
    int kept() { return Klass.made().helper(); }
    int held() { return field.helper(); }
    int nested(Klass.Inner it) { return it.in(field); }
}
class Far extends Klass {
    int far() { return helper(); }
    int above() { return super.helper(); }
}
",
    ),
    (
        12,
        "
=== qa/Long.kt
package Scope
open class Klass {
    fun helper() = 1
    fun run() = this.helper()
    companion object { fun made(): Klass = Klass() }
}
=== qa/Other.kt
package Scope
class Other {
    fun helper() = 2
    fun run() = helper()
}
=== qa/app/App.kt
package qa.app
import Scope.Klass
class App(val field: Klass) {
    fun created() = Klass().helper()
    fun given(it: Klass) = it.helper()
    fun kept() = Klass.made().helper()
    fun held() = field.helper()
}
class Far : Klass() {
    fun far() = helper()
    fun above() = super.helper()
}
",
    ),
    (
        12,
        "
=== Qa/Long.cs
namespace Scope;
public class Klass {
    public int helper() { return 1; }
    int Run() { return this.helper(); }
    public static Klass made() { return new Klass(); }
}
=== Qa/Other.cs
namespace Scope;
class Other {
    int helper() { return 2; }
    int Run() { return helper(); }
}
=== App/App.cs
using Scope;
namespace Qa.App;
class App {
    Klass field;
    int Created() { return new Klass().helper(); }
    int Given(Klass it) { return it.helper(); }
    int Kept() { return Klass.made().helper(); }
    int Held() { return field.helper(); }
}
class Far : Klass {
    int Deep() { return helper(); }
    int Above() { return base.helper(); }
}
",
    ),
    (
        8,
        "
=== qa/Long.groovy
package Scope
class Klass {
    int helper() { 1 }
    int run() { this.helper() }
    static Klass made() { new Klass() }
}
=== qa/Other.groovy
package Scope
class Other {
    int helper() { 2 }
    int run() { helper() }
}
=== qa/app/App.groovy
package qa.app
import Scope.Klass
class App {
    int created() { new Klass().helper() }
    int given(Klass it) { it.helper() }
}
class Far extends Klass {
    int far() { helper() }
}
",
    ),
    (
        11,
        "
=== qa/long.py
class Klass:
    def __init__(self):
        self.size = 1

    def helper(self):
        return self.size

    def run(self):
        return self.helper()

def made() -> Klass:
    return Klass()
=== qa/other.py
class Other:
    def helper(self):
        return 2

    def run(self):
        return self.helper()
=== app.py
from qa.long import Klass, made

def created():
    it = Klass()
    return it.helper()

def given(it: Klass):
    return it.helper()

def kept():
    return made().helper()

class Far(Klass):
    def far(self):
        return self.helper()

    def above(self):
        return super().helper()
",
    ),
    (
        9,
        "
=== Cargo.toml
[package]
name = \"qa\"
=== src/lib.rs
pub mod long;
pub mod other;
use crate::long::{Klass, made};
pub fn created() -> u8 { Klass::new().helper() }
pub fn given(it: &Klass) -> u8 { it.helper() }
pub fn kept() -> Klass { made() }
pub fn path() -> Klass { crate::long::made() }
=== src/long.rs
pub struct Klass { size: u8 }
impl Klass {
    pub fn new() -> Self { Self { size: 1 } }
    pub fn helper(&self) -> u8 { self.size }
    pub fn run(&self) -> u8 { self.helper() }
}
pub fn made() -> Klass { Klass::new() }
=== src/long/more.rs
use super::Klass;
impl Klass {
    pub fn more(&self) -> u8 { self.helper() }
}
=== src/other.rs
pub struct Other;
impl Other {
    pub fn helper(&self) -> u8 { 2 }
    pub fn run(&self) -> u8 { self.helper() }
}
",
    ),
    (
        11,
        "
=== long.hpp
#pragma once
namespace Scope {
class Klass {
public:
    int helper() { return 1; }
    int run() { return this->helper(); }
    int bare() { return helper(); }
};
Klass made();
}
=== other.hpp
#pragma once
namespace Scope {
class Other {
public:
    int helper() { return 2; }
    int run() { return helper(); }
};
}
=== app.cpp
#include \"long.hpp\"
Scope::Klass Scope::made() { return Scope::Klass(); }
int created() { Scope::Klass it; return it.helper(); }
int given(Scope::Klass &it) { return it.helper(); }
int kept() { return Scope::made().helper(); }
class Far : public Scope::Klass {
    int far() { return helper(); }
    int above() { return Klass::helper(); }
};
",
    ),
    (
        4,
        "
=== Long.h
@interface Klass : NSObject
- (int)helper;
- (int)run;
@end
=== Long.m
#import \"Long.h\"
@implementation Klass
- (int)helper { return 1; }
- (int)run { return [self helper]; }
@end
=== Other.m
@implementation Other
- (int)helper { return 2; }
- (int)run { return [self helper]; }
@end
=== App.m
#import \"Long.h\"
int given(Klass *it) { return [it helper]; }
int created(void) { return [[Klass new] helper]; }
",
    ),
];

const NAMES: [&str; 3] = ["Klass", "helper", "made"];

/// The calls and the supertypes of `tree` as `<file>:<line> -> <file>:<line>`:
/// where they are, whatever its names are.
fn places(tree: &str) -> Vec<String> {
    let types = [RelationshipType::Calls, RelationshipType::Extends];
    let edges = types.iter().flat_map(|rel| lined_edges_of_tree(tree, rel));
    let place = |end: &str| end.split('#').next().map(str::to_string);
    let places = edges.map(|edge| edge.split(" -> ").filter_map(place).collect::<Vec<_>>());
    places.map(|ends| ends.join(" -> ")).collect()
}

/// `tree` with `names` made `bytes` long.
fn with_names(tree: &str, names: &[&str], bytes: usize) -> String {
    names.iter().fold(tree.to_string(), |tree, name| {
        tree.replace(name, &format!("{name}{}", "x".repeat(bytes - name.len())))
    })
}

/// `tree` with `Scope` made a path of `bytes`, of short names.
fn with_path(tree: &str, bytes: usize) -> String {
    let separator = if tree.contains("Scope::") { "::" } else { "." };
    let names: Vec<String> = (0..bytes / 100)
        .map(|name| format!("s{name:095}"))
        .collect();
    tree.replace("Scope", &names.join(separator))
}

#[test]
fn a_long_name_is_one_name_everywhere() {
    for (edges, tree) in TREES {
        let expected = places(tree);
        assert_eq!(expected.len(), *edges, "{expected:?} in {tree}");
        for name in &NAMES {
            let long = with_names(tree, &[*name], 7_990);
            assert_eq!(places(&long), expected, "{name} in {tree}");
        }
        for bytes in [2_001, 33_000] {
            let long = with_names(tree, &NAMES, bytes);
            assert_eq!(places(&long), expected, "{bytes} bytes in {tree}");
        }
    }
}

/// An FQN may be too long with short names alone.
#[test]
fn a_type_of_a_long_path_keeps_its_members() {
    for (_, tree) in TREES.iter().filter(|(_, tree)| tree.contains("Scope")) {
        let expected = places(tree);
        for bytes in [5_600, 7_990, 9_000, 20_000] {
            let long = with_path(tree, bytes);
            assert_eq!(places(&long), expected, "{bytes} bytes in {tree}");
        }
    }
}
