use super::*;

/// The words the grammar is given, for the tests to read.
fn parsed(source: &str) -> String {
    given(source, "cpp")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn given(source: &str, lang_name: &str) -> String {
    let text = text_to_parse(source, lang_name == "cpp").text;
    assert_eq!(text.len(), source.len());
    text.into_owned()
}

/// Checks what the grammar of `lang_name` is given for each source, white
/// space aside, and that it reads it.
#[track_caller]
fn assert_given(lang_name: &str, cases: &[(&str, &str)]) {
    let language = match lang_name {
        "cpp" => tree_sitter_cpp::LANGUAGE,
        _ => tree_sitter_c::LANGUAGE,
    };
    let mut parser = tree_sitter::Parser::new();
    parser.set_language(&language.into()).unwrap();
    let words = |text: &str| text.split_whitespace().collect::<Vec<_>>().join(" ");
    for (source, expected) in cases {
        let text = given(source, lang_name);
        assert_eq!(words(&text), words(expected));
        let tree = parser.parse(&text, None).unwrap();
        assert!(!tree.root_node().has_error(), "{source}");
    }
}

#[test]
fn macros_before_the_name_of_a_class_are_blanked() {
    for (source, given) in [
        (
            "class API Repo : public Base { };",
            "class Repo : public Base { };",
        ),
        ("struct API Repo final { };", "struct Repo final { };"),
        ("class DLL(core) Repo { };", "class Repo { };"),
        ("class API DEPRECATED Repo { };", "class Repo { };"),
        (
            "template <> struct API Hash<Key *> { };",
            "template <> struct Hash<Key *> { };",
        ),
        ("class API Outer::Inner { };", "class Outer::Inner { };"),
        (
            "enum class API Mode : int { A };",
            "enum class Mode : int { A };",
        ),
        ("union API Value { int a; };", "union Value { int a; };"),
        (
            "class [[nodiscard]] API Repo { };",
            "class [[nodiscard]] Repo { };",
        ),
        (
            "class API\n  // Kept.\n  Repo {\n};",
            "class // Kept. Repo { };",
        ),
    ] {
        assert_eq!(parsed(source), given);
    }
}

#[test]
fn everything_else_is_left_as_it_is() {
    for source in [
        "class Repo { };",
        "class Repo final : Base { };",
        "class API Repo;",
        "struct point make(int x) { return p; }",
        "struct point *make(void) { return p; }",
        "struct point p = { 1, 2 };",
        "void f(struct point p) { }",
        "for (struct point p : points) { }",
        "template <class T> T f() { }",
        "template <class T, class U> struct Pair { };",
        "struct __attribute__((packed)) Gamma { };",
        "struct alignas(16) Delta { };",
        "class __declspec(dllexport) Repo { };",
        "// class API Repo {",
        "/* class API Repo { */",
        "const char *s = \"class API Repo {\";",
        "const char *s = R\"x(\" class API Repo { )x\";",
        "#define DECLARE(x) class API x {",
        "#define DECLARE(x) \\\n  class API x {",
        "class A < b",
        "class (",
        "class [",
        "class API(",
        "class",
    ] {
        assert_eq!(text_to_parse(source, true).text, source);
    }
}

#[test]
fn a_header_is_cpp_by_its_code() {
    for source in [
        "class Foo {};",
        "namespace Engine {}",
        "virtual size_t write(uint8_t) = 0;",
        "template <typename T> T f();",
        "struct A { public: int a; };",
        "struct A { public : int a; };",
        "size_t p() { return Print::println(); }",
        "int f() noexcept;",
        "enum class Mode { On };",
        "using Id = int;",
        "void *p = nullptr;",
        "int run() const override;",
        "extern \"C++\" {}",
        "struct point { int x; int size() { return x; } };",
        "void run(const struct point &origin);",
        "point &operator+=(point &a, point b);",
        "inline int size(long a) { return static_cast<int>(a); }",
    ] {
        assert!(is_cpp_header(source), "{source}");
    }
    for source in [
        "",
        "#include <stdint.h>\nint add(int a, int b);",
        "/* The class of a::b, a template for the final one. */\nint a;",
        "// using namespace std\nint a;",
        "const char *s = \"class Foo\";",
        "int f(struct dev *d) { return d->class + d->final; }",
        "struct flags { unsigned public_key : 1, public : 1; };",
        "struct class { struct class *class; char *namespace, *template; };",
        "int final, override; void bind(int using, int virtual);",
        "int run(int a, int b) { return (a & b) + run(a & b, a && b); }",
        "struct point { int x : A & B; int values[A & B]; void (*run)(int a); };",
        "struct list { struct node { int x; } first; enum { A, B } kind; };",
        "REGISTER(a & b)\nint size(void) { struct point p = { .x = 1 }; return p.x; }",
        "int operator; int size(void) { return operator(1) + operator + 1; }",
        "void run(void) { asm volatile(\"\" ::: \"memory\"); asm(\"x\" :: \"r\"(1)); }",
        "#define NS(x) lib::x\nint a;",
    ] {
        assert!(!is_cpp_header(source), "{source}");
    }
}

/// Every byte of a text is read once.
#[test]
fn a_long_text_is_read_in_one_go() {
    let source = "class API<".repeat(50_000);
    assert_eq!(text_to_parse(&source, true).text, source);
    let source = "class (".repeat(50_000);
    assert_eq!(text_to_parse(&source, true).text, source);
    let source = "class API API ".repeat(50_000);
    assert_eq!(text_to_parse(&source, true).text.len(), source.len());
}

#[test]
fn macros_before_a_declaration_are_left_out() {
    assert_given(
        "cpp",
        &[
            ("API int open(int size);", "int open(int size);"),
            (
                "API void IRAM_ATTR run(void) { stop(); }",
                "void run(void) { stop(); }",
            ),
            (
                "static ALWAYS_INLINE int size(void) { return 1; }",
                "static int size(void) { return 1; }",
            ),
            (
                "void IRAM_ATTR HOT Repo::run() { stop(); }",
                "void Repo::run() { stop(); }",
            ),
            (
                "API Repo *open(const char *path);",
                "Repo *open(const char *path);",
            ),
            ("STACK_OF(X509) *chain(void);", "STACK_OF *chain(void);"),
            (
                "BOOL WINAPI DllMain(HINSTANCE instance) { return TRUE; }",
                "BOOL DllMain(HINSTANCE instance) { return TRUE; }",
            ),
            (
                r#"extern "C" API int open(int size);"#,
                r#"extern "C" int open(int size);"#,
            ),
            (
                "API Repo(int size) : size_(size) { }",
                "Repo(int size) : size_(size) { }",
            ),
            (
                "int __size() NOEXCEPT { return size_; }",
                "int __size() { return size_; }",
            ),
            (
                "template <typename T> inline T *__addressof(T &r) NOEXCEPT { return &r; }",
                "template <typename T> inline T *__addressof(T &r) { return &r; }",
            ),
            (
                "extern __printf(1, 2) void log(const char *format, ...);",
                "extern void log(const char *format, ...);",
            ),
        ],
    );
}

#[test]
fn macros_before_a_type_are_left_out() {
    assert_given(
        "cpp",
        &[
            (
                "struct point __init make(void) { return p; }",
                "struct point make(void) { return p; }",
            ),
            (r#"DEPRECATED("use open") void close();"#, "void close();"),
            (
                r#"DEPRECATED("use open")

void close();"#,
                "void close();",
            ),
            (
                "struct point PACKED { int x; };",
                "struct point { int x; };",
            ),
            (
                "struct { int x; } PACKED origin;",
                "struct { int x; } origin;",
            ),
            (
                "FIELD_ATTR typedef int size_type;",
                "typedef int size_type;",
            ),
            ("typedef list_of(item) items;", "typedef list_of items;"),
            (
                "class Repo { list_of(item) items; LIST_HEAD(item) last; };",
                "class Repo { list_of items; LIST_HEAD last; };",
            ),
        ],
    );
}

#[test]
fn macros_around_the_name_of_a_namespace_are_left_out() {
    assert_given(
        "cpp",
        &[
            (
                "namespace eng VISIBLE(default) { int open(); }",
                "namespace eng { int open(); }",
            ),
            (
                "namespace VISIBLE eng { int open(); }",
                "namespace eng { int open(); }",
            ),
            (
                "inline namespace API V1 { int open(); }",
                "inline namespace V1 { int open(); }",
            ),
            (
                r#"namespace __attribute__((visibility("default"))) eng { int open(); }"#,
                "namespace eng { int open(); }",
            ),
            (
                "namespace [[deprecated]] eng::core { int open(); }",
                "namespace [[deprecated]] eng::core { int open(); }",
            ),
            ("namespace core = eng::core;", "namespace core = eng::core;"),
        ],
    );
}

#[test]
fn macros_after_a_declaration_are_left_out() {
    assert_given(
        "cpp",
        &[
            ("void run() NOEXCEPT;", "void run() ;"),
            (
                "int size() const NOTHROW override;",
                "int size() const override;",
            ),
            (
                "int run(const char *format, ...) PRINTF_LIKE(1, 2);",
                "int run(const char *format, ...) ;",
            ),
            (
                "struct point make(int x) NOTHROW { return p; }",
                "struct point make(int x) { return p; }",
            ),
            (
                "int values[4] ALIGNED(16) = {1, 2};",
                "int values[4] = {1, 2};",
            ),
            (
                r#"bool open(void) NOT_REACHED
bool close(void) NOT_REACHED"#,
                "bool open(void) {} bool close(void) {}",
            ),
            ("int values[] = { 1 } PACKED;", "int values[] = { 1 } ;"),
            (
                "Repo &set(int size) & NOEXCEPT { return *this; }",
                "Repo &set(int size) & { return *this; }",
            ),
            (
                "class Repo { int size() const & NOEXCEPT; };",
                "class Repo { int size() const & ; };",
            ),
            (
                r#"extern API(int) size(int preset)
    lib_nothrow lib_pure;"#,
                "extern API size(int preset) ;",
            ),
            ("int a, b UNUSED;", "int a, b ;"),
            (
                "struct Repo { int mode : 4 PACKED; int a PACKED, b ALIGNED(8); };",
                "struct Repo { int mode : 4 ; int a , b ; };",
            ),
            ("int size ALIGNED((8)) = 3;", "int size = 3;"),
        ],
    );
}

#[test]
fn the_parameters_a_macro_holds_are_kept() {
    assert_given(
        "c",
        &[
            (
                "int open P_((const char *path, int flags));",
                "int open (const char *path, int flags) ;",
            ),
            (
                "int main P_((int argc, char **argv)) { return stop(argc); }",
                "int main (int argc, char **argv) { return stop(argc); }",
            ),
            (
                "extern int open P_((int)), close P_((void));",
                "extern int open (int) , close ;",
            ),
            (
                "DECLARE(open, (void *data, struct point **origin));",
                "DECLARE(open );",
            ),
            ("DECLARE(stop, ());", "DECLARE(stop );"),
        ],
    );
}

#[test]
fn a_call_without_semicolon_ends() {
    assert_given(
        "c",
        &[
            (
                r#"void run(void) {
  list_for_each(node, head) {
    use(node);
  }
  CHECK(node) 
  stop();
}"#,
                "void run(void) { list_for_each(node, head);{ use(node); } CHECK(node) ;stop(); }",
            ),
            (
                r#"rb_gen(static, tree_)
static int open(void) { return 1; }"#,
                "static int open(void) { return 1; }",
            ),
            (
                "void run(void) { for (int i = 0; i < 4; i++) LOOP(i < 4) { use(i); } }",
                "void run(void) { for (int i = 0; i < 4; i++) { use(i); } }",
            ),
            (
                "void run(void) { do LOOP(i < 4) { use(i); } while (0); }",
                "void run(void) { do { use(i); } while (0); }",
            ),
        ],
    );
    assert_given(
        "cpp",
        &[
            (
                r#"class Repo : public Base {
  Q_OBJECT
  DECLARE(Repo)
 public slots:
  void open();
 signals:
  void changed();
};"#,
                "class Repo : public Base { public : void open(); void changed(); };",
            ),
            (
                "void run() { emit changed(1); }",
                "void run() { changed(1); }",
            ),
            (
                "void run() { FOR_EACH(x) run(x); }",
                "void run() { FOR_EACH(x);run(x); }",
            ),
            (
                "struct Repo { fields(name) int size; };",
                "struct Repo { int size; };",
            ),
            ("namespace eng { DECLARE(open) }", "namespace eng { }"),
        ],
    );
}

#[test]
fn macros_given_values_declare_nothing() {
    assert_given(
        "cpp",
        &[
            (
                r#"class Repo { CASTER(Repo, name("repo") + 1); int size; };"#,
                "class Repo { ; int size; };",
            ),
            (
                "class Repo { FIELD(int, size) = 3; int last; };",
                "class Repo { ; int last; };",
            ),
            (
                "class SHA256 { SHA256() = default; SHA256(int size) = delete; SHA256(const char *data) : data(data) { } };",
                "class SHA256 { SHA256() = default; SHA256(int size) = delete; SHA256(const char *data) : data(data) { } };",
            ),
            (
                "enum Mode { FIELD(size, 0, 6), FIELD(Kind) = 2, Last };",
                "enum Mode { FIELD = 2, Last };",
            ),
        ],
    );
}

#[test]
fn macros_before_a_block_are_left_out() {
    assert_given(
        "cpp",
        &[
            (
                "void run() { FOREVER { stop(); } }",
                "void run() { { stop(); } }",
            ),
            ("void run() { FOREVER { } }", "void run() { ; }"),
            (
                "void run() { ONCE { if (ready) { stop(); } } }",
                "void run() { { if (ready) { stop(); } } }",
            ),
            (
                "void run() { TRY { open(); } CATCH(...) { close(); } stop(); }",
                "void run() { { open(); } { close(); } stop(); }",
            ),
            (
                "void run() { TRY { open(); } CATCH(Error, e) { close(); } CATCH_END stop(); }",
                "void run() { { open(); } CATCH(Error, e);{ close(); } CATCH_END stop(); }",
            ),
            (
                "void run() { try { open(); } CATCH(const Error &e) { close(); } stop(); }",
                "void run() { { open(); } CATCH( );{ close(); } stop(); }",
            ),
            (
                "void run() { try { open(); } catch (...) { close(); } stop(); }",
                "void run() { try { open(); } catch (...) { close(); } stop(); }",
            ),
            (
                "void run() { if LIKELY(ready) { open(); } while UNLIKELY(ready) stop(); }",
                "void run() { if (ready) { open(); } while (ready) stop(); }",
            ),
            (
                "void run() { if CONSTEXPR (sizeof(int) != 1) return; }",
                "void run() { if (sizeof(int) != 1) return; }",
            ),
            (
                "void run() { TARGET(HOST, (return open(1);)); }",
                "void run() { TARGET(HOST ); }",
            ),
            (
                "void run() { if UNLIKELY(ready) stop(); }",
                "void run() { if (ready) stop(); }",
            ),
            ("void run() { { { } } }", "void run() { { ; } }"),
            ("void run() { Repo { 1 }; }", "void run() { Repo { 1 }; }"),
        ],
    );
}

#[test]
fn arguments_that_are_no_expressions_are_left_out() {
    assert_given(
        "c",
        &[
            (
                "void run(void) { char *name = va_arg(list, char *); }",
                "void run(void) { char *name = va_arg(list ); }",
            ),
            (
                "void run(void) { REDUCE(a, b, +); }",
                "void run(void) { REDUCE(a, b ); }",
            ),
            (
                "void run(void) { LIST(FIRST, , SECOND); }",
                "void run(void) { LIST(FIRST, SECOND); }",
            ),
            (
                "void run(void) { CHECK(ptr, return); }",
                "void run(void) { CHECK(ptr ); }",
            ),
            (
                "void run(void) { CHECK(ptr, return -1); use(1); }",
                "void run(void) { CHECK(ptr ); use(1); }",
            ),
            (
                "void run(void) { int *all = ALLOC(struct point, 4); }",
                "void run(void) { int *all = ALLOC( 4); }",
            ),
            (
                "void run(void) { FIND(list, .size, 4); }",
                "void run(void) { FIND(list, 4); }",
            ),
            (
                "void run(void) { int at = offsetof(struct point, first.size); }",
                "void run(void) { int at = offsetof(struct point, first ); }",
            ),
            ("MODULE(name, struct point, 1);", "MODULE(name, 1);"),
        ],
    );
    assert_given(
        "cpp",
        &[
            (
                "void run() { encode(pos DEBUG_ARG, 1); }",
                "void run() { encode(pos , 1); }",
            ),
            (
                "void run() { auto x = (STACK_OF(X509) *)find(1); }",
                "void run() { auto x = (STACK_OF *)find(1); }",
            ),
            (
                "void run() { auto x = const_cast<STACK_OF(X509) *>(find(1)); }",
                "void run() { auto x = const_cast<STACK_OF *>(find(1)); }",
            ),
        ],
    );
}

#[test]
fn a_function_is_named_after_its_macro() {
    assert_given(
        "c",
        &[
            ("TEST(suite, name) { run(); }", "TEST(suite ) { run(); }"),
            (
                "static TASK(run, data) { stop(); }",
                "static TASK(run ) { stop(); }",
            ),
            ("static TASK(run, data);", "static TASK(run );"),
            (
                "TABLE(point, names) = { FIELD(x), FIELD(y), } TABLE_END(point)",
                "TABLE(point ) = { FIELD(x), FIELD(y), } ;",
            ),
            (
                "int main(argc, argv) int argc; char **argv; { return argc; }",
                "int main(argc, argv) int argc; char **argv; { return argc; }",
            ),
        ],
    );
    assert_given(
        "cpp",
        &[
            (
                "TEST(Suite, Name) { run(); }",
                "TEST(Suite, Name) { run(); }",
            ),
            (
                "TEST_F(Suite<int, long>, Name) { run(); }",
                "TEST_F(Suite<int, long>, Name) { run(); }",
            ),
        ],
    );
}

#[test]
fn macros_among_strings_are_left_out() {
    assert_given(
        "cpp",
        &[
            (
                r#"void run() { log("%" PRIu32 "\n", size); }"#,
                r#"void run() { log("%" "\n", size); }"#,
            ),
            (
                r#"void run() { log(TAG "ready" SUFFIX, size); }"#,
                r#"void run() { log(TAG "ready" , size); }"#,
            ),
            (
                r#"void run() { auto s = "text"s; }"#,
                r#"void run() { auto s = "text"s; }"#,
            ),
            (
                r#"const char *names = STR(x) "\n";"#,
                r#"const char *names = "\n";"#,
            ),
            (
                r#"extern "C" { int open(); }"#,
                r#"extern "C" { int open(); }"#,
            ),
        ],
    );
}

#[test]
fn values_among_declarations_are_left_out() {
    assert_given(
        "c",
        &[
            (
                r#"const char *const names[] = { COUNTERS
  {"end", 0} };"#,
                r#"const char *const names[] = { {"end", 0} };"#,
            ),
            (
                r#"1, 2, 3,
4, 5"#,
                "",
            ),
            ("{1, 2}, {3, 4},", ""),
            ("-1, -2,", ""),
        ],
    );
}

#[test]
fn attributes_where_the_grammars_know_none_are_left_out() {
    assert_given(
        "c",
        &[(
            "void run(int x) { switch (x) { case 1: stop(); __attribute__((fallthrough)); case 2: open(); } }",
            "void run(int x) { switch (x) { case 1: stop(); ; case 2: open(); } }",
        )],
    );
    assert_given(
        "cpp",
        &[
            (
                "int next(int x) { if (x > 4) [[unlikely]] x = 0; return x; }",
                "int next(int x) { if (x > 4) [[unlikely]] x = 0; return x; }",
            ),
            (
                "enum Mode { On [[deprecated]] = 1, Off };",
                "enum Mode { On = 1, Off };",
            ),
            (
                "class Repo { [[nodiscard]] friend bool same(const Repo &a, const Repo &b) { return true; } };",
                "class Repo { friend bool same(const Repo &a, const Repo &b) { return true; } };",
            ),
            (
                r#"using Same DEPRECATED("Repo") = Repo;"#,
                "using Same = Repo;",
            ),
        ],
    );
}

#[test]
fn assembly_the_grammars_cannot_read_is_left_out() {
    assert_given(
        "c",
        &[
            (
                r#"void run(void) { asm volatile("ld %0" : "=l"(size) : POINTER(path) : "memory"); stop(); }"#,
                r#"void run(void) { asm volatile("ld %0" ); stop(); }"#,
            ),
            (
                r#"void run(void) { asm("st %0" :: POINTER(path)); asm("ld %0" : "=r"(size)); }"#,
                r#"void run(void) { asm("st %0" ); asm("ld %0" : "=r"(size)); }"#,
            ),
            (
                r#"void run(void) { asm_inline volatile("ld %0" : [size] "=r"(size)); stop(); }"#,
                "void run(void) { ; stop(); }",
            ),
            (
                "int run(int x) { if (x) __asm { nop } else __asm { mov eax, 1 } return x; }",
                "int run(int x) { if (x) ; else ; return x; }",
            ),
            (
                r#"void run(void) {
  __asm mov eax, 1
  __asm int 3
  stop();
}"#,
                "void run(void) { ; ; stop(); }",
            ),
            ("extern int __cdecl abs(int a);", "extern int abs(int a);"),
            (
                "void apply(void (__stdcall *run)(int));",
                "void apply(void ( *run)(int));",
            ),
        ],
    );
}

#[test]
fn types_the_grammars_cannot_read_are_replaced() {
    assert_given(
        "cpp",
        &[
            (
                "struct Bits { int first : 1 {0}; int second : 2 = 1; int third {0}; };",
                "struct Bits { int first {0}; int second = 1; int third {0}; };",
            ),
            (
                "void run() { decltype(values)().swap(values); }",
                "void run() { (values)().swap(values); }",
            ),
            (
                "auto size() -> decltype(run()) { return run(); }",
                "auto size() -> decltype(run()) { return run(); }",
            ),
            (
                "void run() { auto a = new const char *[4]; auto b = new char[4]; auto c = new Repo *(x); }",
                "void run() { auto a = new char [4]; auto b = new char[4]; auto c = new Repo *(x); }",
            ),
            ("enum : unsigned { On = 1 };", "enum { On = 1 };"),
            ("enum : std::uint8_t { On = 1 };", "enum { On = 1 };"),
            (
                "typedef enum : int { On = 1 } mode_t;",
                "typedef enum { On = 1 } mode_t;",
            ),
            (
                "void run() { x = (unsigned(a) << 2) + long(b) + short(); }",
                "void run() { x = ( (a) << 2) + (b) + 0 ; }",
            ),
            (
                "void run() { long(x); unsigned y = size; }",
                "void run() { long(x); unsigned y = size; }",
            ),
            (
                "auto size(Repo *p) -> decltype(run<int, Repo>(*p), std::true_type());",
                "auto size(Repo *p) -> decltype( std::true_type());",
            ),
            (
                "void run() { typename T::type x = make(typename T::value_type(), 1); }",
                "void run() { typename T::type x = make( T::value_type(), 1); }",
            ),
        ],
    );
}

#[test]
fn what_the_grammars_lack_is_replaced() {
    assert_given(
        "cpp",
        &[
            ("int x __attribute__((unused)) = 3;", "int x = 3;"),
            (
                r#"static struct data { int x; } saved __attribute__((section("noinit")));"#,
                "static struct data { int x; } saved ;",
            ),
            (
                "typedef int __attribute__((may_alias)) word;",
                "typedef int word;",
            ),
            (
                "typedef struct { int x; } __attribute__((packed)) point;",
                "typedef struct { int x; } __attribute__((packed)) point;",
            ),
            (
                "void run(int size __attribute__((unused))) { }",
                "void run(int size __attribute__((unused))) { }",
            ),
            (
                "enum { A __attribute__((deprecated)) = 1, B };",
                "enum { A = 1, B };",
            ),
            ("int sum(int values[static 4]);", "int sum(int values[ 4]);"),
            (
                "struct flags { int first : 1; int : 3; };",
                "struct flags { int first : 1; };",
            ),
            (
                "struct events { void (*on)(int, void (^)(int)); };",
                "struct events { void (*on)(int, void (*)(int)); };",
            ),
            (r#"__declspec(allocate("name")) int x;"#, "int x;"),
            (
                "typedef void (WINAPI *Handler)(int code);",
                "typedef void ( *Handler)(int code);",
            ),
            (
                r#"void run(void) { __asm volatile ("nop"); __ASM volatile ("nop"); }"#,
                r#"void run(void) { __asm volatile ("nop"); ; }"#,
            ),
            (
                "void apply(void (Repo::*run)(int), int Repo::*size);",
                "void apply(void ( *run)(int), int *size);",
            ),
            (
                "void apply() { (object->*run)(1); (object.*run)(1); }",
                "void apply() { (object *run)(1); (object *run)(1); }",
            ),
            (
                "Point point{.first{1}, .second = 2};",
                "Point point{ {1}, .second = 2};",
            ),
            (
                "int Repo::operator()(int x) { return this->operator()(x, 1) + (*this).operator[](x); }",
                "int Repo::operator()(int x) { return this->operator__(x, 1) + (*this).operator__(x); }",
            ),
            (
                "void run(int * = nullptr, char **= 0);",
                "void run(int = nullptr, char = 0);",
            ),
            (
                "void run() { while ((size = read(), size > 0)) { } CHECK((x = open(), x)); }",
                "void run() { while ((size + read(), size > 0)) { } CHECK((x + open(), x)); }",
            ),
            (
                "typedef void (Repo::*Run)() const;",
                "typedef void ( *Run)() ;",
            ),
        ],
    );
}

#[test]
fn a_function_may_have_no_body() {
    assert_given(
        "cpp",
        &[
            ("void run() = delete;", "void run() ;"),
            (
                "template <typename T> const T *address(const T &&) = delete;",
                "template <typename T> const T *address(const T &&) ;",
            ),
            (
                "class Repo { operator Type() = delete; explicit operator bool() const = delete; };",
                "class Repo { operator Type() ; explicit operator bool() const ; };",
            ),
            (
                "class Repo { Repo(const Repo &) = delete; Repo &operator=(const Repo &) = delete; };",
                "class Repo { Repo(const Repo &) = delete; Repo &operator=(const Repo &) = delete; };",
            ),
            (
                "Repo::Repo(const Repo &) = delete;",
                "Repo::Repo(const Repo &) = delete;",
            ),
            ("Repo::~Repo() = default;", "Repo::~Repo() = default;"),
            (
                "bool operator==(const Repo &, const Repo &) = default;",
                "bool operator==(const Repo &, const Repo &) = default;",
            ),
            (
                "INLINE Repo::operator int() const { return 1; }",
                "Repo::operator int() const { return 1; }",
            ),
            (
                "inline Repo::operator Other *() const { return other; }",
                "inline Repo::operator Other *() const { return other; }",
            ),
        ],
    );
}

#[test]
fn templates_the_grammar_cannot_read_are_replaced() {
    assert_given(
        "cpp",
        &[
            (
                "template <typename... Args> void run(Args *... args);",
                "template <typename... Args> void run(Args ... args);",
            ),
            (
                "template <typename T = int *, ENABLE_IF(!is_enum<T>::value)> void run(T value) { }",
                "template <typename T = int > void run(T value) { }",
            ),
            (
                "template <ENABLE_IF(!is_enum<int>::value), typename T> void run(T value) { }",
                "template < typename T> void run(T value) { }",
            ),
            (
                "std::enable_if_t<size >= 2> run() { }",
                "std::enable_if_t<size == 2> run() { }",
            ),
            (
                "template <typename T, int * = nullptr> void run(T value) { }",
                "template <typename T, int = nullptr> void run(T value) { }",
            ),
            (
                "template <typename T, Enable<T> * = nullptr> void run(T value) { }",
                "template <typename T, Enable<T> = nullptr> void run(T value) { }",
            ),
            ("extern template class API Stack<int>;", ";"),
            ("template class Stack<int, Repo *>;", ";"),
            (
                "extern template void run<int>(int size);",
                "template void run<int>(int size);",
            ),
            (
                "template void run<int>(int size);",
                "template void run<int>(int size);",
            ),
            (
                "template <typename... T> class Repo { Repo(T... a) : args{{n, N}, a...} { } };",
                "template <typename... T> class Repo { Repo(T... a) : args{{n, N}, a...} { } };",
            ),
        ],
    );
}

#[test]
fn values_the_grammar_cannot_read_are_left_out() {
    assert_given(
        "cpp",
        &[
            (
                "void run(Options options = {});",
                "void run(Options options );",
            ),
            (
                "void run(Options options = {}, int b = 2, Options c = {1, {2}}) { }",
                "void run(Options options , int b = 2, Options c ) { }",
            ),
            (
                "static_assert(!is_enum<Repo>::value, MESSAGE);",
                "static_assert(!is_enum<Repo>::value );",
            ),
            (
                r#"void run() { static_assert(size > 1, "small"); static_assert(size); }"#,
                r#"void run() { static_assert(size > 1, "small"); static_assert(size); }"#,
            ),
        ],
    );
}

#[test]
fn a_label_before_nothing_is_left_out() {
    assert_given(
        "c",
        &[
            (
                r#"int run(int x) {
  if (x) goto out;
  stop();
out:
#ifdef DEBUG
  log(x);
#endif
  return x;
}"#,
                "int run(int x) { if (x) goto out; stop(); #ifdef DEBUG log(x); #endif return x; }",
            ),
            (
                "void run(int x) { if (x) goto out; stop(); out: }",
                "void run(int x) { if (x) goto out; stop(); }",
            ),
            (
                "void run(int x) { if (x) goto out; stop(); out: ; }",
                "void run(int x) { if (x) goto out; stop(); out: ; }",
            ),
            (
                "int run(int x) { switch (x) { case 1: stop(); default: break; } out: return x; }",
                "int run(int x) { switch (x) { case 1: stop(); default: break; } out: return x; }",
            ),
        ],
    );
}

#[test]
fn directives_are_written_as_the_grammars_read_them() {
    assert_given(
        "cpp",
        &[
            (
                r#"#if defined(A) or defined(B) and not defined(C)
int x;
#endif"#,
                "#if defined(A) || defined(B) && ! defined(C) int x; #endif",
            ),
            (
                r#"#if __has_include(<optional>) && __has_attribute(unused)
int x;
#elif __has_include("a.h")
int y;
#endif"#,
                "#if __has_include( ) && __has_attribute( ) int x; #elif __has_include( ) int y; #endif",
            ),
            (
                r#"#define LIST(x) \
  /* first */ x, \
  "/*" x /* last */
int x;"#,
                r#"#define LIST(x) \ x, \ " *" x /* last */ int x;"#,
            ),
        ],
    );
}

#[test]
fn conditionals_inside_a_statement_are_read_as_one_branch() {
    assert_given(
        "c",
        &[
            (
                r#"#if A
int x;
#else
int y;
#endif"#,
                r#"#if A
int x;
#else
int y;
#endif"#,
            ),
            (
                r#"void run(int x) {
#ifdef FAST
  if (is_fast(x)) {
#else
  if (x) {
#endif
    stop();
  }
}"#,
                "void run(int x) { if (is_fast(x)) { stop(); } }",
            ),
            (
                r#"void run(int x) {
#if 0
  if (is_fast(x)) {
#elif defined(B)
  if (x) {
#endif
    stop();
  }
}"#,
                "void run(int x) { if (x) { stop(); } }",
            ),
            (
                r#"int open(void)
#if A
{ return 1; }
#else
{ return 2; }
#endif"#,
                "int open(void) { return 1; } { return 2; }",
            ),
            (
                r#"int values[] = {
  1,
#if A
  2,
#else
  3,
#endif
  4 };"#,
                "int values[] = { 1, 2, 3, 4 };",
            ),
            (
                r#"void run(void) {
  log("a"
#ifdef B
      "b"
#endif
      );
}"#,
                r#"void run(void) { log("a" "b" ); }"#,
            ),
        ],
    );
    assert_given(
        "cpp",
        &[(
            r#"class Repo
#if A
  : public Base
#endif
{ };"#,
            "class Repo : public Base { };",
        )],
    );
}

#[test]
fn conditionals_between_statements_are_kept() {
    assert_given(
        "c",
        &[
            (
                r#"void run(int x) {
  if (x) { open(); }
#if B
  else { stop(); }
#endif
}"#,
                "void run(int x) { if (x) { open(); } else { stop(); } }",
            ),
            (
                r#"void run(int x) {
#if A
  if (x)
#endif
  stop();
#if B
  open();
#else
  close();
#endif
}"#,
                "void run(int x) { if (x) stop(); #if B open(); #else close(); #endif }",
            ),
            (
                r#"#ifndef THREADS
bool open(void) NOT_REACHED
bool close(void) NOT_REACHED
#else
bool open(void) { return true; }
#endif"#,
                "#ifndef THREADS bool open(void) {} bool close(void) {} #else bool open(void) { return true; } #endif",
            ),
            (
                r#"void run(void) {
  CHECK(1)
#ifdef B
  open();
#endif
}"#,
                "void run(void) { #ifdef B open(); #endif }",
            ),
            (
                r#"enum {
  FIRST,
#define LIMIT FIRST
  SECOND
};"#,
                "enum { FIRST, SECOND };",
            ),
            (
                r#"static int
#if A
__attribute__((format(printf, 1, 2)))
#endif
run(const char *format, ...);"#,
                "static int __attribute__((format(printf, 1, 2))) run(const char *format, ...);",
            ),
        ],
    );
    assert_given(
        "cpp",
        &[
            (
                r#"template <typename T> inline
#if A
  typename Enable<T>::type
#else
  void
#endif
  swap(T &a, T &b) { stop(); }"#,
                "template <typename T> inline typename Enable<T>::type swap(T &a, T &b) { stop(); }",
            ),
            (
                r#"#if A
int a;
#elif B
API int b() { return 1; }
#endif"#,
                "#if A int a; #elif B int b() { return 1; } #endif",
            ),
        ],
    );
}
