//! The entities of small C and C++ files, and the references they make.

use crate::models::{EntityKind, ParsedEntity, ReferenceIntent};
use crate::pipeline::parser::extractor::extract_entities;

fn entities(file: &str, source: &str) -> Vec<ParsedEntity> {
    let (language, query, lang_name) = if file.ends_with(".c") {
        let query = include_str!("../../../../../queries/c.scm");
        (tree_sitter_c::LANGUAGE, query, "c")
    } else {
        let query = include_str!("../../../../../queries/cpp.scm");
        (tree_sitter_cpp::LANGUAGE, query, "cpp")
    };
    extract_entities(source, language.into(), query, lang_name, file, "repo").unwrap()
}

/// The entities of `source`, as `kind fqn`, in its order.
fn declared(file: &str, source: &str) -> Vec<String> {
    let mut entities = entities(file, source);
    entities.sort_by_key(|entity| entity.start_line);
    let of_code = entities.iter().filter(|entity| entity.name != "<module>");
    of_code
        .map(|entity| format!("{} {}", entity.kind, entity.fqn))
        .collect()
}

/// What `reference` refers to: `eng:: start/1` is a call with an argument.
fn described(reference: &ReferenceIntent) -> String {
    match reference {
        ReferenceIntent::Call {
            method,
            receiver,
            arg_count,
            ..
        } => {
            let receiver = receiver.as_ref().map(|receiver| format!("{receiver} "));
            let count = arg_count.map(|count| format!("/{count}"));
            format!(
                "{}{method}{}",
                receiver.unwrap_or_default(),
                count.unwrap_or_default()
            )
        }
        ReferenceIntent::TypeReference { type_name, .. } => format!(": {type_name}"),
        ReferenceIntent::Extends { parent, .. } => format!("extends {parent}"),
        ReferenceIntent::PassedFunction { call } => format!("&{}", described(call)),
        other => format!("{other:?}"),
    }
}

/// The references of the entity `name` of `source`.
fn references(file: &str, source: &str, name: &str) -> Vec<String> {
    let entities = entities(file, source);
    let entity = entities.iter().find(|entity| entity.name == name);
    let entity = entity.unwrap_or_else(|| panic!("no {name}"));
    entity.reference_intents.iter().map(described).collect()
}

#[test]
fn a_type_is_declared_where_it_is_defined() {
    let source = "\
class Later;
struct point *origin;
struct point { int x; };
class API Repo : public Base { struct Row { int id; }; enum Mode { On, Off }; };
union Value { int number; char *text; };
enum class Mode { On, Off };
enum Kind : int;
namespace eng { class Motor { }; }
namespace a::b { struct Deep { }; }
namespace { struct Hidden { }; }
class eng::Motor::Part { };
template <typename T> struct Stack { };
template <> struct Stack<int> { };
void run(struct point p) { struct local { int x; }; }
";
    assert_eq!(
        declared("a.cpp", source),
        [
            "c_struct point",
            "enum Repo::Mode",
            "cpp_class Repo",
            "c_struct Repo::Row",
            "c_struct Value",
            "enum Mode",
            "cpp_class eng::Motor",
            "cpp_namespace eng",
            "c_struct a::b::Deep",
            "cpp_namespace a::b",
            "c_struct Hidden",
            "cpp_class eng::Motor::Part",
            "c_struct Stack",
            "c_struct Stack",
            "c_struct local",
            "cpp_method run",
        ]
    );
    let source = "\
struct point { int x; };
typedef struct { int x; } size;
typedef struct node { struct node *next; } node_t;
typedef struct list { int x; } list;
typedef enum { ON, OFF } mode;
union value { int number; };
struct point *make(void) { return 0; }
int count(struct point *p) { return p->x; }
";
    assert_eq!(
        declared("a.c", source),
        [
            "c_struct point",
            "c_struct size",
            "c_struct node",
            "c_struct node_t",
            "c_struct list",
            "enum mode",
            "c_struct value",
            "c_function make",
            "c_function count",
        ]
    );
}

/// Issues #110, #157: whatever a function returns, and wherever it is
/// declared. A variable, a parameter and a pointer to a function are none, nor
/// is the prototype of one of C.
#[test]
fn a_function_is_declared_whatever_it_returns() {
    let source = "\
class Repo {
 public:
  explicit Repo(int size) : size_(size) {}
  ~Repo();
  Repo *next();
  const std::string &name() const { return name_; }
  char **lines();
  Repo &operator=(const Repo &other);
  bool operator()(int x);
  operator bool() const { return true; }
  static void (*handler(int signal))(int);
  friend void swap(Repo &a, Repo &b) {}
  friend class Other;
  friend int peek(const Repo &repo);
  void (*callback)(int);
  int size_;
};
Repo::~Repo() {}
char **Repo::lines() { return nullptr; }
int (max)(int a, int b) { return a; }
int run(int (*visit)(int), Repo repo) {
  Repo other(path);
  Repo third();
  return visit(1);
}
extern int open(const char *path);
TEST(Suite, Name) { run(); }
#define LIMIT 10
#define SQUARE(x) ((x) * (x))
";
    assert_eq!(
        declared("a.cpp", source),
        [
            "cpp_class Repo",
            "cpp_method Repo::Repo",
            "cpp_method Repo::~Repo",
            "cpp_method Repo::next",
            "cpp_method Repo::name",
            "cpp_method Repo::lines",
            "cpp_method Repo::operator=",
            "cpp_method Repo::operator()",
            "cpp_method Repo::operator bool",
            "cpp_method Repo::handler",
            "cpp_method swap",
            "cpp_method Repo::~Repo",
            "cpp_method Repo::lines",
            "cpp_method max",
            "cpp_method run",
            "cpp_method open",
            "cpp_method TEST",
            "macro_definition LIMIT",
            "macro_definition SQUARE",
        ]
    );
    let source = "\
int open(const char *path);
static int scale(int x) { return x; }
char **split(const char *text) { return 0; }
char ***deeper(void) { return 0; }
void (*handler(int signal))(int) { return 0; }
int (*callback)(int);
int old(size, name) int size; char *name; { return size; }
TEST(suite, name) { scale(1); }
static TASK(blink, data) { scale(2); }
int API_CALL sized(void) { return 1; }
";
    assert_eq!(
        declared("a.c", source),
        [
            "c_function scale",
            "c_function split",
            "c_function deeper",
            "c_function handler",
            "c_function old",
            "c_function TEST",
            "c_function TASK",
            "c_function sized",
        ]
    );
    let entities = entities("a.c", source);
    let signatures: Vec<_> = entities
        .iter()
        .filter(|entity| matches!(entity.name.as_str(), "TEST" | "old" | "handler"))
        .filter_map(|entity| entity.signature.as_deref())
        .collect();
    assert_eq!(
        signatures,
        [
            "TEST(suite, name)",
            "handler(int signal)",
            "old(size, name)"
        ]
    );
}

/// Issue #111: the scopes of a function are those around it and those its own
/// name is written with, never those of its return type or of its body.
#[test]
fn the_fqn_of_a_function_has_its_own_scopes() {
    let source = "\
namespace eng {
struct Motor { void start(); int stop(); std::string label() const; };
void Motor::start() {}
}
int eng::Motor::stop() { return 1; }
std::string eng::Motor::label() const { return \"m\"; }
int run_motor() { eng::Motor motor; return 0; }
template <typename T> struct Stack { void push(T); };
template <typename T> void Stack<T>::push(T value) {}
void a::b::C::D::run() {}
int *a::b::C::D::E::ptr() { return 0; }
eng::Gauge::~Gauge() {}
void ::open() {}
";
    assert_eq!(
        declared("a.cpp", source),
        [
            "cpp_namespace eng",
            "c_struct eng::Motor",
            "cpp_method eng::Motor::label",
            "cpp_method eng::Motor::start",
            "cpp_method eng::Motor::stop",
            "cpp_method eng::Motor::start",
            "cpp_method eng::Motor::stop",
            "cpp_method eng::Motor::label",
            "cpp_method run_motor",
            "c_struct Stack",
            "cpp_method Stack::push",
            "cpp_method Stack::push",
            "cpp_method a::b::C::D::run",
            "cpp_method a::b::C::D::E::ptr",
            "cpp_method eng::Gauge::~Gauge",
            "cpp_method open",
        ]
    );
    let entities = entities("a.cpp", source);
    let scopes: Vec<_> = entities
        .iter()
        .filter(|entity| matches!(entity.name.as_str(), "stop" | "ptr" | "run_motor"))
        .map(|entity| {
            (
                entity.enclosing_class.as_deref(),
                entity.enclosing_class_fqn.as_deref(),
            )
        })
        .collect();
    assert_eq!(
        scopes,
        [
            (Some("a::b::C::D::E"), Some("a::b::C::D::E")),
            (None, None),
            (Some("eng::Motor"), Some("eng::Motor")),
            (Some("eng::Motor"), Some("eng::Motor")),
        ]
    );
}

/// Issues #38, #156: the arguments of a call are counted without comments, and
/// its template arguments hide nothing.
#[test]
fn a_call_has_the_scope_or_the_object_it_is_made_on() {
    let source = "\
#define LIMIT 10
void f() {
  open();
  repo.draw(1, /* width */ 2);
  ptr->reset();
  make<Shape>();
  qa::clamp_to<int>(5, 0, 3);
  ptr->peek<long, 2>();
  std::vector<int>::size();
  ::global_fn();
  this->compute();
  Mode::parse(LIMIT);
  repo.Base::close();
  this->operator()(1);
}
";
    assert_eq!(
        references("a.cpp", source, "f"),
        [
            "open/0",
            "repo draw/2",
            "ptr reset/0",
            ": Shape",
            "make/0",
            "qa:: clamp_to/3",
            "ptr peek/0",
            "std::vector:: size/0",
            ":: global_fn/0",
            "this compute/0",
            ": Mode",
            "Mode:: parse/1",
            "#define LIMIT",
            "Base:: close/0",
            "this operator()/1",
        ]
    );
}

#[test]
fn a_type_named_is_created_or_not() {
    let source = "\
void g(const Repo &repo, struct point p) {
  auto made = new eng::Motor(1);
  Shape shape(1, 2), other{3}, plain;
  Shape *pointer = nullptr;
  auto kept = std::make_unique<Circle>(1, 2, 3);
  auto value = Point{1, 2};
  Mode mode = Mode::On;
  auto size = static_cast<Size>(repo.size());
}
void h() {
  auto count = [](Item item) { return item.count(); };
  for (Item item : items) { item.close(); }
  std::vector<Repo> repos;
  repos[0].open();
}
struct Widget : public eng::Base<Key>, Other {
  Widget() : Base(1), size_(2), shape(3) {}
  Shape shape;
  std::map<Key, Value *> values;
  int size_;
  void draw(Path path) { shape.draw(); }
};
";
    assert_eq!(
        references("a.cpp", source, "g"),
        [
            ": Repo",
            ": point",
            "new eng Motor/1",
            ": eng::Motor",
            "new Shape/2",
            "new Shape/1",
            "new Shape/0",
            ": Shape",
            ": Shape",
            ": Circle",
            "new Circle/3",
            "std:: make_unique/3",
            "new Point/2",
            ": Point",
            ": Mode",
            "&Mode:: On",
            ": Mode",
            ": Size",
            "Repo size/0",
        ]
    );
    assert_eq!(
        references("a.cpp", source, "h"),
        [
            ": Item",
            "Item count/0",
            ": Item",
            "Item close/0",
            "new std vector/0",
            ": Repo",
            ": std::vector",
            "Repo open/0",
        ]
    );
    let widgets: Vec<Vec<String>> = entities("a.cpp", source)
        .iter()
        .filter(|entity| entity.name == "Widget")
        .map(|entity| entity.reference_intents.iter().map(described).collect())
        .collect();
    let class = [
        "extends eng::Base",
        "extends Other",
        ": Key",
        ": Shape",
        ": Key",
        ": Value",
        ": std::map",
    ];
    assert_eq!(widgets, [class.to_vec(), vec!["new Base/1"]]);
}

/// `Repo repo(path(dir));` reads as the declaration of a function, taking
/// what makes the object as its parameters.
#[test]
fn what_makes_an_object_is_called() {
    let source = "\
void f() {
  std::ifstream in(path_of(dir, name));
  Repo repo(eng::find(key)(size), last(first()), key);
  Repo made(int size);
}
";
    let calls: Vec<String> = references("a.cpp", source, "f")
        .into_iter()
        .filter(|reference| !reference.starts_with(':'))
        .collect();
    assert_eq!(
        calls,
        [
            "path_of/2",
            "new std ifstream/1",
            "eng:: find/1",
            "first/0",
            "last/1",
            "new Repo/3"
        ]
    );
}

/// C declares no object by naming its type.
#[test]
fn a_variable_of_c_creates_nothing() {
    let source = "void f(void) { point p; size s = {1, 2}; run((point){1}); }\n";
    assert_eq!(
        references("a.c", source, "f"),
        [": point", ": size", "run/1", ": point"]
    );
}

#[test]
fn a_macro_is_used_by_its_name() {
    let source = "\
int f(int LIMIT_2) { return LIMIT + LIMIT_2 + SQUARE(LIMIT); }
#if VERSION > 2
int g() { return 1; }
#endif
";
    assert_eq!(
        references("a.cpp", source, "f"),
        ["#define LIMIT", "SQUARE/1", "#define LIMIT"]
    );
    assert_eq!(references("a.cpp", source, "<module>"), ["#define VERSION"]);
}

/// The grammars know no `#define` in a list nor in a statement.
#[test]
fn a_macro_is_defined_anywhere() {
    let source = "\
static const char *names[] = {
// The name of `x`.
#define NAME_OF(x) #x,
  KINDS(NAME_OF)
#undef NAME_OF
};
enum mode {
  ON,
#define ON ON
  OFF
};
int run(void) {
  return size(
#define WIDE 1
    WIDE);
}
";
    let expected = [
        "macro_definition NAME_OF",
        "enum mode",
        "macro_definition ON",
        "c_function run",
        "macro_definition WIDE",
    ];
    assert_eq!(declared("a.c", source), expected);
    let entities = entities("a.c", source);
    let name_of = entities
        .iter()
        .find(|entity| entity.name == "NAME_OF")
        .unwrap();
    assert_eq!(name_of.docstring.as_deref(), Some("The name of `x`."));
    assert_eq!((name_of.start_line, name_of.end_line), (3, 3));
}

/// What the grammar is not given is on what it is written on: a macro on its
/// function, a branch on the function around it.
#[test]
fn the_code_left_out_is_read_apart() {
    let source = "\
API int open(void) { return 1; }

DEPRECATED(\"use open\")
int old(void) { return 1; }

STACK_OF(X509) *chain(void) { return 0; }

static int run(int x) {
  char *name = va_arg(list, struct point *);
  log(\"%\" PRIu32, x);
#ifdef FAST
  if (is_fast(x)) {
#else
  Repo *repo = eng::find(x->next(), 1);
  if (is_slow()) {
#endif
    return 1;
  }
  return 0;
}
";
    let entities = entities("a.c", source);
    let found: Vec<_> = entities
        .iter()
        .filter(|entity| entity.kind == EntityKind::CFunction)
        .map(|entity| {
            let references: Vec<_> = entity.reference_intents.iter().map(described).collect();
            (
                entity.name.as_str(),
                entity.decorators.join(" "),
                references,
            )
        })
        .collect();
    let on_run = [
        "va_arg/1",
        "&list",
        "log/2",
        "is_fast/1",
        ": point",
        "#define FAST",
        ": Repo",
        "eng:: find/2",
        "() next/0",
        "is_slow/0",
    ];
    let on_chain = ["#define STACK_OF", ": STACK_OF", "#define X509", ": X509"];
    let expected = [
        ("chain", "(X509)", on_chain.to_vec()),
        (
            "old",
            "DEPRECATED(\"use open\")",
            vec!["#define DEPRECATED"],
        ),
        ("open", "API", vec!["#define API"]),
        ("run", "", on_run.to_vec()),
    ];
    assert_eq!(found.len(), expected.len());
    for (found, (name, decorators, references)) in found.iter().zip(expected) {
        assert_eq!((found.0, found.1.as_str()), (name, decorators));
        assert_eq!(found.2, references, "{name}");
    }
}

/// Issue #200: the functions of a source file no other file can call, and the
/// source files compiled with it.
#[test]
fn a_static_function_has_internal_linkage() {
    let c = "\
#include \"util.h\"
#include \"parts/rt.c\"
#ifdef EXTRA
#include <extra.c>
#endif
static int scale(int x) { return x; }
inline static char **names(void) { return 0; }
static TEST(suite, name) { return 0; }
int run(void) { static int count = 0; return count; }
";
    let cpp = "\
static int proto(int x);
template <typename T> static T twice(T x) { return x + x; }
namespace { int hidden() { return 1; } }
namespace shop { static int local() { return 1; } int open() { return 2; } }
struct Motor { static int count(); static int make() { return 1; } };
int Motor::count() { return 0; }
";
    let internal = |file: &str, source: &str| -> Vec<String> {
        let internal = entities(file, source)
            .into_iter()
            .filter(|entity| entity.internal_linkage);
        internal.map(|entity| entity.name).collect()
    };
    let mut names = internal("src/a.c", c);
    names.sort();
    assert_eq!(names, ["TEST", "names", "scale"]);
    let mut names = internal("src/a.cpp", cpp);
    names.sort();
    assert_eq!(names, ["hidden", "local", "proto", "twice"]);
    // The files including a header can call what it defines.
    assert!(internal("src/a.h", c).is_empty());
    assert!(internal("src/a.hpp", cpp).is_empty());

    let included = |file: &str, source: &str| -> Vec<String> {
        let entities = entities(file, source).into_iter();
        entities
            .flat_map(|entity| entity.included_sources)
            .collect()
    };
    assert_eq!(included("src/a.c", c), ["rt.c", "extra.c"]);
    // A file of `#include`s only, compiling the others as one.
    let unity = "#include \"rt.c\"\n#include \"dl.c\"\n";
    assert_eq!(included("src/all.c", unity), ["rt.c", "dl.c"]);
}

/// The macro that keeps a header from being read twice is defined there, and
/// used by nothing.
#[test]
fn an_include_guard_is_no_use_of_a_macro() {
    let guarded = |start: &str| format!("{start}\nint size();\n#endif\n");
    for (start, used) in [
        ("#ifndef REPO_H\n#define REPO_H", ""),
        ("#ifndef REPO_H // once\n/* it */\n#define REPO_H", ""),
        ("#if !defined(REPO_H)\n#define REPO_H", ""),
        ("#if ! defined REPO_H\n#define REPO_H", ""),
        // A default value, and conditions.
        ("#ifndef LIMIT\n#define LIMIT 10", "LIMIT"),
        ("#ifndef LIMIT\n#define OTHER", "LIMIT"),
        ("#ifdef LIMIT\n#define LIMIT", "LIMIT"),
        ("#if defined(LIMIT)\n#define LIMIT", "LIMIT"),
        ("#if !defined(LIMIT) && WIDE\n#define LIMIT", "LIMIT WIDE"),
    ] {
        let source = guarded(start);
        let entities = entities("a.h", &source);
        let module = entities.iter().find(|entity| entity.name == "<module>");
        let references = module
            .into_iter()
            .flat_map(|module| &module.reference_intents);
        let found: Vec<String> = references.map(described).collect();
        let expected = used
            .split_whitespace()
            .map(|name| format!("#define {name}"));
        assert_eq!(found, expected.collect::<Vec<_>>(), "{start}");
    }
}

/// `namespace fs = std::filesystem;` declares a name whose signature is the
/// path of the namespace.
#[test]
fn another_name_of_a_namespace_is_declared() {
    let source = "\
namespace fs = std::filesystem;
namespace eng { namespace m = eng::motors; }
namespace g = ::eng;
";
    let entities = entities("a.cpp", source);
    let mut aliases: Vec<(&str, Option<&str>)> = entities
        .iter()
        .map(|entity| (entity.fqn.as_str(), entity.signature.as_deref()))
        .collect();
    aliases.sort_unstable();
    assert_eq!(
        aliases,
        [
            ("eng", None),
            ("eng::m", Some("eng::motors")),
            ("fs", Some("std::filesystem")),
            ("g", Some("::eng")),
        ]
    );
}

/// The value of a macro is that of its uses: what it calls is called through
/// it. Its parameters are no functions, no types and no macros.
#[test]
fn a_macro_refers_to_what_its_value_does() {
    for (definition, expected) in [
        ("LIMIT 10", vec![]),
        ("WIDE (LIMIT * 2)", vec!["#define LIMIT", ": LIMIT"]),
        (
            "ABORT(...) do_abort(__FILE__, __VA_ARGS__)",
            vec!["do_abort/2"],
        ),
        ("CHECK(x) if (!(x)) ABORT(#x)", vec!["#define ABORT"]),
        ("APPLY(f, x) f(x)", vec![]),
        ("MAKE(T) T::create(1)", vec![]),
        (
            "ADD(T, x) eng::add<T>(new Node(), (T *) x)",
            vec!["eng:: add/2", "Node/0"],
        ),
        (
            "LONG(x) do { \\\n one(x); \\\n two(); } while (0)",
            vec!["one/1", "two/0"],
        ),
    ] {
        let name = definition.split(['(', ' ']).next().unwrap();
        let mut found = references("a.h", &format!("#define {definition}\n"), name);
        found.sort();
        let mut expected: Vec<String> = expected.into_iter().map(str::to_string).collect();
        expected.sort();
        assert_eq!(found, expected, "{definition}");
    }
    let source = "#define LONG(x) do { \\\n one(x); \\\n two(); } while (0)\n";
    let entities = entities("a.h", source);
    let calls = entities.iter().flat_map(|entity| &entity.reference_intents);
    let lines: Vec<usize> = calls
        .filter_map(|intent| match intent {
            ReferenceIntent::Call { line, .. } => Some(*line),
            _ => None,
        })
        .collect();
    assert_eq!(lines, [2, 3]);
}
/// Issue #240: K&R C leaves out the type of a function, which is `int`.
#[test]
fn a_function_is_declared_without_a_type() {
    let source = "\
int before(void) { return 1; }
main() { before(); after(); }
static helper(x) int x; { before(x); }
usage(msg, count)
char *msg; /* what { to say */
unsigned count[];
{
  printf(msg);
}
start(void) { stop(1); }
run(int (*each)(int), char *name) { each(name); }
int after(a, b) int a, b; { return a; }
LIMIT(3)
declared(int a);
";
    let mut functions = entities("old.c", source);
    functions.retain(|entity| entity.name != "<module>");
    functions.sort_by_key(|entity| entity.start_line);
    let functions: Vec<String> = functions
        .iter()
        .map(|entity| {
            let calls = entity.reference_intents.iter().map(described);
            format!(
                "{} {}-{} {} {:?}",
                entity.kind,
                entity.start_line,
                entity.end_line,
                entity.signature.as_deref().unwrap_or_default(),
                calls.collect::<Vec<_>>()
            )
        })
        .collect();
    assert_eq!(
        functions,
        [
            r#"c_function 1-1 before(void) []"#,
            r#"c_function 2-2 main() [": main", "before/0", "after/0"]"#,
            r#"c_function 3-3 helper(x) [": helper", "before/1"]"#,
            r#"c_function 4-9 usage(msg, count) [": usage", "printf/1"]"#,
            r#"c_function 10-10 start(void) [": start", "stop/1"]"#,
            r#"c_function 11-11 run(int (*each)(int), char *name) [": run"]"#,
            r#"c_function 12-12 after(a, b) []"#,
        ]
    );
    let helper = entities("old.c", source);
    assert!(
        helper
            .iter()
            .any(|e| e.name == "helper" && e.internal_linkage)
    );
}

/// Issue #240: a header files of assembler include too.
#[test]
fn the_assembler_of_a_header_is_no_code() {
    let source = "\
#ifndef __ASSEMBLY__
struct first { int a; };
#else
  ldr x0, [x1], #16 // it's {
#endif
#ifdef __ASSEMBLER__
#define SAVE 1
.macro kernel_ventry el:req
#ifdef FAST
  sub sp, sp, #16
#endif
  mrs x0, { tpidr_el1
.endm
#elif defined(OTHER)
int other(void);
#else
static inline int second(void) { return third(); }
#endif
.macro ventry, el
  mov x0, x1 ; {
.endm
int third(void);
";
    let expected = [
        "c_struct first",
        "macro_definition SAVE",
        "cpp_method other",
        "cpp_method second",
        "cpp_method third",
    ];
    assert_eq!(declared("a.h", source), expected);
    let module = references("a.h", &format!("{source}int last = third();"), "<module>");
    assert_eq!(module, ["#define FAST", "#define OTHER", "third/0"]);
}
