//! The receivers of the calls of small files, by language.

use super::DeclaredTypes;
use crate::models::{CallIntent, ReferenceIntent};
use crate::pipeline::parser::languages::cpp::extract_reference_intents_cpp;
use crate::pipeline::parser::languages::csharp::extract_reference_intents_csharp;
use crate::pipeline::parser::languages::java::extract_call_intents_java;
use crate::pipeline::parser::languages::javascript::extract_call_intents_javascript;
use crate::pipeline::parser::languages::kotlin::{
    extract_call_intents_kotlin, file_text, text_to_parse,
};
use crate::pipeline::parser::languages::python::extract_call_intents_python;

/// `receiver.method` of every call of `code`, in its order; `method` for one
/// without a receiver.
fn calls(lang: &str, code: &str) -> Vec<String> {
    // As the extractor does.
    let (code, text) = match lang {
        "kotlin" => {
            let code = file_text(code.to_string());
            let text = text_to_parse(&code).into_owned();
            (code, text)
        }
        _ => (code.to_string(), code.to_string()),
    };
    let code = code.as_str();
    let grammar: tree_sitter::Language = match lang {
        "java" => tree_sitter_java::LANGUAGE.into(),
        "kotlin" => tree_sitter_kotlin_ng::LANGUAGE.into(),
        "csharp" => tree_sitter_c_sharp::LANGUAGE.into(),
        "javascript" => tree_sitter_javascript::LANGUAGE.into(),
        "typescript" => tree_sitter_typescript::LANGUAGE_TYPESCRIPT.into(),
        "python" => tree_sitter_python::LANGUAGE.into(),
        "cpp" => tree_sitter_cpp::LANGUAGE.into(),
        other => panic!("no grammar for {other}"),
    };
    let mut parser = tree_sitter::Parser::new();
    parser.set_language(&grammar).unwrap();
    let tree = parser.parse(&text, None).unwrap();
    let (root, source) = (tree.root_node(), code.as_bytes());
    assert!(!root.has_error(), "{code}\n{}", root.to_sexp());
    let types = DeclaredTypes::of(lang, root, source);
    let mut calls: Vec<CallIntent> = Vec::new();
    match lang {
        "java" => extract_call_intents_java(root, source, &types, &mut calls),
        "kotlin" => extract_call_intents_kotlin(root, source, &types, &mut calls),
        "javascript" | "typescript" => {
            extract_call_intents_javascript(root, source, &types, &mut calls);
        }
        "python" => extract_call_intents_python(root, source, &types, &mut calls),
        _ => {
            let mut intents = Vec::new();
            if lang == "cpp" {
                extract_reference_intents_cpp(root, source, lang, &types, &mut intents);
            } else {
                extract_reference_intents_csharp(root, source, &types, &mut intents);
            }
            calls.extend(intents.into_iter().filter_map(|intent| match intent {
                ReferenceIntent::Call {
                    method,
                    receiver,
                    line,
                    arg_count,
                } => Some(CallIntent {
                    method,
                    receiver,
                    line,
                    arg_count,
                }),
                _ => None,
            }));
        }
    }
    calls.sort_by_key(|call| call.line);
    calls
        .into_iter()
        .map(|call| match call.receiver {
            Some(receiver) => format!("{receiver}.{}", call.method),
            None => call.method,
        })
        .collect()
}

/// Checks the calls to `go` of each snippet, the one thing it is about.
fn check(lang: &str, cases: &[(&str, &[&str])]) {
    let mut wrong = Vec::new();
    for (code, expected) in cases {
        let found: Vec<String> = calls(lang, code)
            .into_iter()
            .filter_map(|call| call.strip_suffix(".go").map(str::to_string))
            .collect();
        if &found != expected {
            wrong.push(format!("{code}\n  found {found:?}, not {expected:?}"));
        }
    }
    assert!(wrong.is_empty(), "{lang}\n{}", wrong.join("\n"));
}

#[test]
fn java_receivers() {
    check(
        "java",
        &[
            (
                "class A { Repo r; void m() { r.go(); this.r.go(); } }",
                &["Repo", "Repo"],
            ),
            (
                "class A { void m(Repo r) { r.go(); } void n() { r.go(); } }",
                &["Repo", "r=this.r"],
            ),
            (
                "class A { void m() { var r = new Repo(); r.go(); } }",
                &["Repo"],
            ),
            (
                "class A { void m() { var r = (Repo) f(); r.go(); } }",
                &["Repo"],
            ),
            ("class A { void m() { var r = f(); r.go(); } }", &["r=f()"]),
            (
                "class A { Repo f() { var r = f(); r.go(); var s = r; s.go(); } }",
                &["Repo", "Repo"],
            ),
            (
                "class A { Repo f() { f().go(); this.f().go(); g().go(); } }",
                &["Repo", "Repo", "g()"],
            ),
            (
                "class A { void m(Repo r) { r.next().go(); r.f.go(); } }",
                &["Repo.next()", "Repo.f"],
            ),
            // The members of the types of the file, those of `B` alone.
            (
                "class A { void m(B b) { b.next().go(); b.next().r.go(); b.f.go(); b.n.go(); } } \
                 class B { B next() {} Repo r; class C { Repo f; } int[] n; }",
                &["B", "Repo", "B.f", "<builtin>"],
            ),
            (
                "class A { void m() { A.make().go(); C.make().go(); } static Repo make() {} } \
                 class B { class C { Repo make() {} } } class D { class C { Repo make() {} } }",
                &["Repo", "C.make()"],
            ),
            (
                "class A<T> { T get() {} void m(A<Repo> a) { a.get().go(); } }",
                &["A.get()"],
            ),
            // A builder, by the class declaring it.
            (
                "class A { static Builder of() {} void m() { of().add().go(); A.of().add().r.go(); } \
                 static class Builder { Repo r; Builder add() { return this; } } } \
                 class B { static Builder of() {} void m(A.Builder a) { of().go(); a.add().go(); } \
                 class Builder {} }",
                &["A.Builder", "Repo", "B.Builder", "A.Builder"],
            ),
            (
                "class A { void m(int[] n, String s) { n.go(); \"a\".go(); s.go(); } }",
                &["<builtin>", "<builtin>", "String"],
            ),
            (
                "class A { void m(List<Repo> l) { l.get(0).go(); } }",
                &["Repo"],
            ),
            (
                "class A { void m(Repo[] rs) { rs[0].go(); for (Repo r : rs) r.go(); } }",
                &["Repo", "Repo"],
            ),
            (
                "class A<T extends Repo> { T t; void m() { t.go(); } }",
                &["Repo"],
            ),
            ("class A<T> { T t; void m() { t.go(); } }", &["t"]),
            (
                "class A { void m(boolean b, Repo x) { (b ? x : null).go(); } }",
                &["()"],
            ),
            (
                "class A { class B { void m() { A.this.go(); this.go(); } } }",
                &["A", "this"],
            ),
            ("class A { void m() { super.f().go(); } }", &["().f()"]),
            (
                "class A { void m() { run(x -> x.go()); run((Repo x) -> x.go()); } }",
                &["x", "Repo"],
            ),
        ],
    );
}

#[test]
fn kotlin_receivers() {
    check(
        "kotlin",
        &[
            (
                "class A(val r: Repo) { fun m() { r.go(); this.r.go() } }",
                &["Repo", "Repo"],
            ),
            ("class A { val r = Repo(); fun m() { r.go() } }", &["Repo"]),
            (
                "class A { val r by lazy { Repo() }\n fun m() { r.go() } }",
                &["Repo"],
            ),
            (
                "class A { val r: Repo? = null\n fun m() { r!!.go(); r?.go() } }",
                &["Repo", "Repo"],
            ),
            ("fun m() { val r = make(); r.go() }", &["r=make()"]),
            (
                "fun make(): Repo = Repo()\nfun m() { make().go() }",
                &["Repo"],
            ),
            ("fun Repo.m() { this.go() }", &["Repo"]),
            (
                "class A { fun Repo.m() { this@A.go(); this.go() } }",
                &["A", "Repo"],
            ),
            (
                "fun m(x: Any) { if (x is Repo) { x.go() }\n x.go() }",
                &["Repo", "Any"],
            ),
            (
                "fun m(x: Any) { when (x) { is Repo -> x.go()\n else -> x.go() } }",
                &["Repo", "Any"],
            ),
            (
                "fun m(x: Any) { if (x !is Repo) return\n x.go() }",
                &["Repo"],
            ),
            (
                "fun m(xs: List<Repo>) { xs.forEach { it.go() }\n for (x in xs) { x.go() } }",
                &["Repo", "Repo"],
            ),
            ("fun m(vararg xs: Repo) { xs.go() }", &["<builtin>"]),
            (
                "fun m() { \"a\".go(); 1.go() }",
                &["<builtin>", "<builtin>"],
            ),
            (
                "fun m(r: Repo) { r.next().go(); r.f.go() }",
                &["Repo.next()", "Repo.f"],
            ),
            ("fun <T : Repo> m(t: T) { t.go() }", &["Repo"]),
            ("typealias R = Repo\nfun m(r: R) { r.go() }", &["Repo"]),
            (
                "class B(val r: Repo) { fun next(): B = this }\nfun m(b: B) { b.next().r.go() }",
                &["Repo"],
            ),
            (
                "fun make() = Repo()\nclass B { fun next() = this\n fun own() { next().next().go() } }\n\
                 fun m(b: B) { make().go(); b.next().next().go() }",
                &["this", "Repo", "B"],
            ),
            (
                "class A { class Builder { fun add(): Builder = this }\n fun m() { Builder().add().go() } }\n\
                 fun m(a: A.Builder, b: Builder) { a.add().go(); b.add().go() }",
                &["A.Builder", "A.Builder", "Builder.add()"],
            ),
            (
                "class A { companion object { fun of(): Repo = r\n val r = Repo()\n fun own() { of().go() } }\n\
                 fun m() { of().go(); r.go() } }\nfun m() { A.of().go(); A.r.go() }",
                &["Repo"; 5],
            ),
            (
                "context(r: Repo, m: Map<Int, Repo>)\nfun m() { r.go(); m.go() }\nfun n() { r.go() }",
                &["Repo", "Map", "r=this.r"],
            ),
            (
                "fun m(x: Any) { when (x) { is Repo if x.open -> x.go()\n else -> x.go() } }",
                &["Repo", "Any"],
            ),
        ],
    );
}

#[test]
fn csharp_receivers() {
    check(
        "csharp",
        &[
            (
                "class A { void m(B b) { b.next().R.go(); } } class B { B next() {} Repo R { get; } }",
                &["Repo"],
            ),
            (
                "class A { Repo r; void m() { r.go(); this.r.go(); r?.go(); } }",
                &["Repo", "Repo", "Repo"],
            ),
            (
                "class A { Repo R { get; } void m() { R.go(); } }",
                &["Repo"],
            ),
            ("class A(Repo r) { void m() { r.go(); } }", &["Repo"]),
            (
                "class A { void m() { var r = new Repo(); r.go(); } }",
                &["Repo"],
            ),
            (
                "class A { void m() { var r = x as Repo; r.go(); } }",
                &["Repo"],
            ),
            (
                "class A { async Task<Repo> f() { (await f()).go(); } }",
                &["Repo"],
            ),
            (
                "class A { void m() { f().go(); g(1).f().go(); } }",
                &["f()", "g().f()"],
            ),
            (
                "class A { void m(string s) { s.go(); \"a\".go(); } }",
                &["<builtin>", "<builtin>"],
            ),
            (
                "class A { void m(object x) { if (x is Repo r) r.go(); } }",
                &["Repo"],
            ),
            (
                "class A { void m() { if (t(out Repo r)) { } r.go(); } }",
                &["Repo"],
            ),
            (
                "class A { void m() { foreach (Repo r in rs) r.go(); foreach (var x in rs) x.go(); } }",
                &["Repo", "x=this.rs.[]"],
            ),
            (
                "class A<T> where T : Repo { T t; void m() { t.go(); } }",
                &["Repo"],
            ),
            (
                "class A { void m() { xs.Select(x => x.go()); } }",
                &["x=this.xs.[]"],
            ),
            ("class A { void m(Ns.Repo r) { r.go(); } }", &["Ns.Repo"]),
            (
                "class A { void m() { base.go(); base.f().go(); } }",
                &["super", "().f()"],
            ),
        ],
    );
}

#[test]
fn javascript_receivers() {
    check(
        "javascript",
        &[
            (
                "class A { m() { const b = new B(); b.r.go(); } } \
                 class B { constructor() { this.r = new Repo(); } }",
                &["Repo"],
            ),
            ("console.go()", &["<console>"]),
            ("const r = new Repo(); r.go()", &["Repo"]),
            ("const r = make(); r.go()", &["r=make()"]),
            (
                "const r = await db.open(), s = r; s.go(); r.next().go(); make().go()",
                &["s=db.open()", "r.next()", "<make>()"],
            ),
            (
                "function make() { return { go() {} } } const r = make(); r.go(); make().go()",
                &["<builtin>=make()"; 2],
            ),
            (
                "function make() { return open() } make().go(); f(make()).go()",
                &["make()=open()", "<f>()"],
            ),
            (
                "class A { r = make(); m() { this.r.go(); this.open().go() } }",
                &["this.r=make()", "this.open()"],
            ),
            (
                "class A { m() { const that = this; f(function () { that.go() }) } }",
                &["this"],
            ),
            (
                "class A { m() { const that = this; return class { n() { that.go() } } } }",
                &["that"],
            ),
            (
                "let r = new Repo(); const s = r; s.go(); r = f(); r.go()",
                &["Repo", "Repo"],
            ),
            ("function f(r) { r.go() } r.go()", &["r", "<r>"]),
            ("function f({ r, s: [t] }) { r.go(); t.go() }", &["r", "t"]),
            (
                "import { r } from './r'; r.go(); r.f().go()",
                &["r", "r.f()"],
            ),
            ("import * as r from './r'; r.go()", &["r"]),
            (
                "class A { r = new Repo(); m() { this.r.go(); this.s.go() } }",
                &["Repo", "this.s"],
            ),
            (
                "class A { constructor(x) { this.r = new Repo(); this.x = x } m() { this.r.go(); this.x.go() } }",
                &["Repo", "this.x"],
            ),
            (
                "'a'.go(); [1].go(); /a/.go(); `b`.go(); ({}).go()",
                &["<builtin>"; 5],
            ),
            ("[1].map(f).go()", &["().map()"]),
            ("rs[0].go(); (a || b).go()", &["()=rs.[]", "()"]),
            ("r = 1; r.go()", &["r"]),
            (
                "function f(x) { if (x instanceof Repo) { x.go() } x.go() }",
                &["Repo", "x"],
            ),
            ("for (const x of xs) x.go()", &["x=xs.[]"]),
            ("try {} catch (e) { e.go() }", &["e"]),
            (
                "document.getElementById('a').go()",
                &["<document>.getElementById()"],
            ),
            (
                "class A { m() { super.go(); super.f().go() } }",
                &["super", "().f()"],
            ),
            // The type of what a function returns.
            (
                "function f() { if (a) return null; return new Repo() } f().go(); \
                 const g = () => new Repo(); g().go(); const h = () => { return f() }; h().go()",
                &["Repo"; 3],
            ),
            (
                "function f() { return new Repo() } function f2() { return a ? b : c } \
                 function f3(a) { if (a) return new A(); return new B() } \
                 function f4() { [].map(function () { return new Repo() }) } \
                 f2().go(); f3().go(); f4().go()",
                &["f2()", "f3()", "f4()"],
            ),
            (
                "class A { m() { this.f().f().go(); this.r.go(); new B().add().add().go() } \
                 f() { return this } get r() { return new Repo() } } \
                 class B { add() { return this } }",
                &["this", "Repo", "B"],
            ),
        ],
    );
}

#[test]
fn typescript_receivers() {
    check(
        "typescript",
        &[
            (
                "class A { m(b: B) { b.next().r.go(); } } class B { r: Repo; next(): B {} }",
                &["Repo"],
            ),
            (
                "class A { constructor(private r: Repo) {} m() { this.r.go() } }",
                &["Repo"],
            ),
            (
                "class A { private r?: Repo; m() { this.r!.go(); this.r?.go() } }",
                &["Repo", "Repo"],
            ),
            ("function f(r: Repo | null) { r.go() }", &["Repo"]),
            ("function f(r: A | B) { r.go() }", &["r"]),
            ("function f(r: any) { r.go() }", &["r"]),
            (
                "function f(r: string, s: Repo[]) { r.go(); s.go(); s[0].go() }",
                &["<builtin>", "<builtin>", "Repo"],
            ),
            (
                "function f(): Repo { return f() } f().go(); const r = f(); r.go()",
                &["Repo", "Repo"],
            ),
            (
                "class A { constructor(r: Repo) { this.r = r } m() { this.r.go() } }",
                &["Repo"],
            ),
            (
                "async function f(): Promise<Repo> { (await f()).go() }",
                &["Repo"],
            ),
            (
                "(x as Repo).go(); (<Repo>x).go(); (x as any).go()",
                &["Repo", "Repo", "()"],
            ),
            ("function f<T extends Repo>(t: T) { t.go() }", &["Repo"]),
            ("type R = Repo; function f(r: R) { r.go() }", &["Repo"]),
            ("function f(r: ns.Repo) { r.go() }", &["ns.Repo"]),
            ("class A { f(): Repo { return this.f().go() } }", &["Repo"]),
            (
                "function f(r: Array<Repo>, m: Map<string, Repo>) { r.go(); m.get('a').go() }",
                &["Array", "Repo"],
            ),
        ],
    );
}

#[test]
fn python_receivers() {
    check(
        "python",
        &[
            (
                "def m(b: B):\n    b.next().r.go()\nclass B:\n    r: Repo\n    def next(self) -> B: pass\n",
                &["Repo"],
            ),
            ("r = Repo()\nr.go()", &["Repo"]),
            ("r = make()\nr.go()", &["r=make()"]),
            ("os.go()", &["<os>"]),
            ("import os\nos.go()\nos.path.go()", &["os", "os.path"]),
            (
                "def f(r: Repo, s: 'Repo', t: Repo | None = None, u: Optional[Repo] = None):\n    r.go(); s.go(); t.go(); u.go()",
                &["Repo"; 4],
            ),
            (
                "class A:\n    r: Repo\n    def f(self):\n        self.r.go()",
                &["Repo"],
            ),
            (
                "class A:\n    def __init__(self, r: Repo):\n        self.r = r\n    def f(self):\n        self.r.go()",
                &["Repo"],
            ),
            (
                "class A:\n    def __init__(self):\n        self.r = Repo()\n        self.s = None\n    def f(self):\n        self.r.go()\n        self.s.go()",
                &["Repo", "self.s"],
            ),
            ("'a'.go()\n[1].go()\n{}.go()\n1.0.go()", &["<builtin>"; 4]),
            ("Repo().go()\nRepo().f().go()", &["Repo", "Repo.f()"]),
            (
                "class repo:\n    pass\nr = repo()\nr.go()\nrepo().go()",
                &["<repo>", "<repo>"],
            ),
            ("with open(p) as f:\n    f.go()", &["f=open()"]),
            (
                "def f(x):\n    if isinstance(x, Repo):\n        x.go()\n    x.go()",
                &["Repo", "x"],
            ),
            ("for x in xs:\n    x.go()", &["x=xs.[]"]),
            ("[x.go() for x in xs]", &["x=xs.[]"]),
            (
                "def f(self):\n    self.go()\n    super().f().go()",
                &["self", "().f()"],
            ),
            (
                "def f() -> Repo: ...\nr = f()\nr.go()\ndef g(self):\n    self.r = f()\n    s = self.r\n    s.go()",
                &["Repo", "s=this.r"],
            ),
            (
                "class A:\n    def f(self):\n        self.r = Repo()\n        s = self.r\n        s.go()",
                &["Repo"],
            ),
            (
                "def f(*args, **kw):\n    args.go()\n    kw.go()",
                &["<builtin>", "<builtin>"],
            ),
            // The type of what a function returns.
            (
                "class A:\n    def f(self):\n        if a: return None\n        r = Repo()\n        return r\n    \
                 def g(self):\n        self.f().go()\n        self.r.go()\n        self.h().g2().go()\n    \
                 @property\n    def r(self):\n        return self.f()\n    def h(self):\n        return B()\n\
                 class B:\n    def g2(self):\n        return self\n",
                &["Repo", "Repo", "B"],
            ),
            (
                "def f():\n    def g():\n        return Repo()\n    g().go()\n    return 1\nf().go()\n\
                 def h(a):\n    if a: return A()\n    return B()\nh().go()",
                &["Repo", "<builtin>", "h()"],
            ),
            // `Self` is the class of the object, a subclass included.
            (
                "class A:\n  def me(self) -> Self: ...\n  def all(self) -> list[Self]: ...\n  \
                 def m(self, other: 'Self'):\n    self.me().go()\n    other.go()\n\
                 class B(A): pass\ndef f(b: B):\n  b.me().go()\n  b.all()[0].go()",
                &["this", "this", "B", "B"],
            ),
            // An object of the class given, not of the one with the method.
            (
                "class A(Base):\n  def __new__(cls, *args):\n    a = Base.__new__(cls, *args)\n    \
                 a.go()\n    super().__new__(cls).go()\n    Base.__new__(Other).go()\n    \
                 Base.__new__(kind).go()\n    Base.create(cls).go()",
                &["this", "cls", "Other", "Base.__new__()", "Base.create()"],
            ),
        ],
    );
}

/// Issue #269: what a function imports has a name of its own in the file.
#[test]
fn python_imports_of_functions() {
    check(
        "python",
        &[
            (
                "def f():\n  from a import make, db, Repo\n  make().go()\n  db.go()\n  db.s.go()\n  \
                 Repo().go()\n  r = make()\n  r.go()\n  s = db.s\n  s.go()",
                &[
                    "make$a$make()",
                    "db$a$db",
                    "db$a$db.s",
                    "Repo$a$Repo",
                    "r=make$a$make()",
                    "s=db$a$db.s",
                ],
            ),
            (
                "def f():\n  import a.b\n  from ..c import Repo as R\n  a.b.go()\n  a.b.Repo().go()\n  R().go()",
                &["a$a.b", "a$a.b.Repo", "R$$$c$Repo"],
            ),
            // Seen by what is written in the function, and by nothing else.
            (
                "from b import db\ndef f():\n  from a import db\n  g(lambda: db.go())\n  \
                 def h(db):\n    db.go()\ndb.go()\ndef k(): db.go()",
                &["db$a$db", "()", "db", "db"],
            ),
            // The type a function writes may be one its body imports.
            (
                "def f() -> 'Repo':\n  from a import Repo\n  return Repo()\nf().go()\n\
                 class A:\n  def __init__(self):\n    from a import Repo\n    self.r: Repo = None\n  \
                 def m(self): self.r.go()",
                &["Repo$a$Repo", "Repo$a$Repo"],
            ),
            (
                "def f():\n  try: import json\n  except ImportError: from a import json\n  json.go()",
                &["json$json$a$json"],
            ),
            // Names of the module, or given to something else.
            (
                "def f():\n  global db\n  from a import db\n  db.go()",
                &["db"],
            ),
            (
                "def f():\n  from a import db, Repo\n  db = Pool()\n  db.go()\n  \
                 class Repo: pass\n  Repo().go()",
                &["Pool", "Repo"],
            ),
        ],
    );
}

/// Issue #262: `with` gives what the generator of a context manager yields.
#[test]
fn python_context_managers() {
    check(
        "python",
        &[
            (
                "@contextmanager\ndef f() -> Iterator[Repo]: yield Repo()\nwith f() as r: r.go()",
                &["Repo"],
            ),
            (
                "@contextlib.contextmanager\n@traced('x')\n\
                 def f() -> 'Generator[Repo, None, None]': yield Repo()\nwith f() as r: r.go()",
                &["Repo"],
            ),
            (
                "class A:\n  @traced\n  @asynccontextmanager\n  \
                 async def f(self) -> AsyncIterator[Repo | None]: yield Repo()\n  \
                 async def g(self):\n    async with self.f() as r: r.go()",
                &["Repo"],
            ),
            (
                "@contextmanager\ndef f() -> Iterator[list[Repo]]: yield []\n\
                 with f() as all:\n  for r in all: r.go()",
                &["Repo"],
            ),
            (
                "def f() -> ContextManager[Repo]: ...\nwith f() as r: r.go()",
                &["Repo"],
            ),
            // It yields nothing of a type that is told.
            (
                "@contextmanager\ndef f() -> Iterator[Any]: yield 1\nwith f() as r: r.go()",
                &["r=f()"],
            ),
            (
                "@contextmanager\ndef f() -> Iterator: yield 1\nwith f() as r: r.go()",
                &["r=f()"],
            ),
            // No context manager.
            (
                "@cached\ndef f() -> Iterator[Repo]: yield Repo()\nf().go()\nfor r in f(): r.go()",
                &["<builtin>=f()", "Repo"],
            ),
        ],
    );
}

#[test]
fn cpp_receivers() {
    check(
        "cpp",
        &[
            (
                "struct B { B next(); Repo r; }; void m(B b) { b.next().r.go(); }",
                &["Repo"],
            ),
            (
                "void f(Repo r, Repo *p, const Repo &q) { r.go(); p->go(); q.go(); (*p).go(); }",
                &["Repo"; 4],
            ),
            (
                "void f() { Repo r; r.go(); auto s = Repo(); s.go(); auto t = make(); t.go(); }",
                &["Repo", "s=Repo()", "t=make()"],
            ),
            (
                "struct A { Repo r; void m() { r.go(); this->r.go(); this->go(); } };",
                &["Repo", "Repo", "this"],
            ),
            (
                "void f(std::unique_ptr<Repo> p) { p->go(); p.go(); (*p).go(); }",
                &["Repo", "<builtin>", "Repo"],
            ),
            (
                "void f(std::vector<Repo> v, std::string s) { v.go(); s.go(); v[0].go(); }",
                &["<std::vector>", "<std::string>", "Repo"],
            ),
            (
                "void f(int n, char c) { static_cast<Repo *>(p)->go(); \"a\"s.go(); }",
                &["Repo", "<builtin>"],
            ),
            (
                "void f() { auto p = std::make_unique<Repo>(); p->go(); auto q = new Repo(); q->go(); }",
                &["Repo", "Repo"],
            ),
            ("void f(motor_t *m) { m->go(); }", &["<motor_t>"]),
            (
                "Repo *f(); void g() { f()->go(); h().go(); }",
                &["Repo", "h()"],
            ),
            ("using R = Repo; void f(R r) { r.go(); }", &["Repo"]),
            ("template <typename T> void f(T t) { t.go(); }", &["t"]),
            (
                "void f(ns::Repo r) { r.go(); for (auto &x : r) x.go(); }",
                &["ns::Repo", "x=ns::Repo.[]"],
            ),
        ],
    );
}

/// What the supertypes a class has in its file declare is read as its own.
#[test]
fn inherited_members_have_their_type() {
    check(
        "java",
        &[
            (
                "class A { Repo r; Repo f() {} Zeta z; } class B extends A { \
                 void m() { r.go(); this.r.go(); f().go(); this.f().go(); z.go(); } Yeta z; }",
                &["Repo", "Repo", "Repo", "Repo", "Yeta"],
            ),
            // One a variable hides, and one of a class two steps up.
            (
                "interface I { Repo R = f(); } class A implements I {} class B extends A { \
                 void m(Zeta r) { R.go(); } } class C { void m() { R.go(); } }",
                &["Repo", "R"],
            ),
            (
                "class A { Repo r; } class B { Zeta r; void m() { new A() { void n() { r.go(); } }; } }",
                &["Repo"],
            ),
            // A type is named as where it is written.
            (
                "class A { static class Key {} Key k; } class B extends A { void m() { k.go(); } }",
                &["A.Key"],
            ),
            (
                "class A { Repo r; } class B { void m(A a) { a.r.go(); } }",
                &["Repo"],
            ),
            (
                "class A { Repo r; } class C extends A {} class B { void m(C c) { c.r.go(); } }",
                &["Repo"],
            ),
        ],
    );
    check(
        "kotlin",
        &[(
            "open class A(val r: Repo) { fun f() = Repo() }\n\
             class B : A(Repo()) { fun m() { r.go(); this.f().go() } }",
            &["Repo", "Repo"],
        )],
    );
    check(
        "csharp",
        &[(
            "class A { protected Repo r; Repo F() {} } class B : A, I { void M() { r.go(); F().go(); } }",
            &["Repo", "Repo"],
        )],
    );
    check(
        "typescript",
        &[
            (
                "class A { r: Repo; f(): Repo {} } class B extends A { m() { this.r.go(); this.f().go(); } }",
                &["Repo", "Repo"],
            ),
            // No member is visible by its name alone.
            (
                "class A { r: Repo } class B extends A { m() { r.go(); } }",
                &["<r>"],
            ),
        ],
    );
    check(
        "javascript",
        &[(
            "class A { constructor() { this.r = new Repo(); } } \
             class B extends A { m() { this.r.go(); } }",
            &["Repo"],
        )],
    );
    check(
        "python",
        &[(
            "class A:\n  def __init__(self):\n    self.r = Repo()\n  def me(self):\n    return self\n\
             class B(A, Generic[T]):\n  def m(self):\n    self.r.go()\n    self.me().go()\n\
             def f(b: B):\n  b.r.go()\n  b.me().go()\n",
            &["Repo", "this", "Repo", "B"],
        )],
    );
}

/// A function defined outside its class reads the members of the class the
/// file declares, and what the others defined so return.
#[test]
fn cpp_functions_defined_outside_their_class() {
    check(
        "cpp",
        &[
            (
                "class A { Repo r; Repo *f(); void m(); void n(Zeta r); }; \
                 void A::m() { r.go(); this->r.go(); f()->go(); this->f()->go(); } \
                 void A::n(Zeta r) { r.go(); this->r.go(); }",
                &["Repo", "Repo", "Repo", "Repo", "Zeta", "Repo"],
            ),
            // Of a class of a header.
            (
                "Call &Call::with(int n) { return *this; } \
                 Call &Call::set(int n) { return this->with(n).go(); } \
                 void f(Call c) { c.with(1).go(); } Other &Other::m() { with(1).go(); }",
                &["Call", "Call", "with()"],
            ),
            (
                "namespace eng { class A { Repo r; void m(); }; } \
                 void eng::A::m() { r.go(); } void f(eng::A a) { a.r.go(); }",
                &["Repo", "Repo"],
            ),
            (
                "struct A { Repo r; }; struct B : public A { void m() { r.go(); } void n(); }; \
                 void B::n() { r.go(); this->r.go(); }",
                &["Repo", "Repo", "Repo"],
            ),
            // Of another class.
            (
                "class A { Repo r; }; class B { void m(); }; void B::m() { r.go(); this->r.go(); }",
                &["r=this.r", "this.r"],
            ),
            (
                "class A { Repo r; void m(); }; void A::m() { struct L { Zeta z; void n() { \
                 z.go(); this->z.go(); this->r.go(); } }; }",
                &["Zeta", "Zeta", "this.r"],
            ),
        ],
    );
}

/// An alias is a member of the class or of the namespace declaring it.
#[test]
fn cpp_aliases_have_a_path() {
    check(
        "cpp",
        &[
            (
                "namespace eng::hw { using Mask = Set<Mode>; class A { eng::hw::Mask a; hw::Mask b; \
                 Mask c; other::Mask d; void m() { a.go(); b.go(); c.go(); d.go(); } }; }",
                &["Set", "Set", "Set", "other::Mask"],
            ),
            (
                "class Repo { public: using Ptr = std::shared_ptr<Repo>; void m(); }; \
                 void f(Repo::Ptr p, Ptr q) { p->go(); q->go(); } \
                 void Repo::m() { Ptr p; p->go(); } class Sub : Repo { Ptr p; void n() { p->go(); } };",
                &["Repo", "Ptr", "Repo", "Repo"],
            ),
            (
                "namespace a { typedef Repo R; } namespace b { void f(a::R r) { r.go(); } }",
                &["Repo"],
            ),
        ],
    );
}
