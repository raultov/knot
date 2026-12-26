//! C and C++: what the names of a file lead to, through the scopes, the
//! headers and the macros.

use super::super::test_utils::edges_of_tree;
use crate::models::RelationshipType;

fn calls(tree: &str) -> Vec<String> {
    edges_of_tree(tree, &RelationshipType::Calls)
}

fn references(tree: &str) -> Vec<String> {
    edges_of_tree(tree, &RelationshipType::References)
}

fn extends(tree: &str) -> Vec<String> {
    edges_of_tree(tree, &RelationshipType::Extends)
}

/// A name is looked up in the class around it and in those it extends, then in
/// the namespaces around, the innermost first, and at last in the global one.
#[test]
fn a_name_is_that_of_the_nearest_scope() {
    let tree = "
=== include/motor.hpp
namespace eng {
class Base {
 public:
  void open();
  virtual void close();
  static Base *instance();
};
class Motor : public Base {
 public:
  void start();
  void start(int speed);
  void close();
  Motor &self();
};
void start();
void helper();
namespace detail { void deep(); void helper(); }
}
void helper();
=== src/motor.cpp
#include \"motor.hpp\"
namespace eng {
void Motor::start() {
  open();
  close();
  start(1);
  helper();
  detail::deep();
  detail::helper();
  ::helper();
  eng::start();
  Base::close();
  self().close();
  this->open();
}
void Base::open() { close(); start(); }
namespace detail { void deep() { helper(); start(); } }
}
=== src/main.cpp
#include \"motor.hpp\"
int main() {
  helper();
  eng::helper();
  eng::Base::instance()->open();
  std::start();
  start();
}
";
    assert_eq!(
        calls(tree),
        [
            "eng::Base::open -> eng::Base::close",
            "eng::Base::open -> eng::start",
            "eng::Motor::start -> eng::Base::close",
            "eng::Motor::start -> eng::Base::open",
            "eng::Motor::start -> eng::Motor::close",
            "eng::Motor::start -> eng::Motor::self",
            "eng::Motor::start -> eng::Motor::start",
            "eng::Motor::start -> eng::detail::deep",
            "eng::Motor::start -> eng::detail::helper",
            "eng::Motor::start -> eng::helper",
            "eng::Motor::start -> eng::start",
            "eng::Motor::start -> helper",
            "eng::detail::deep -> eng::detail::helper",
            "eng::detail::deep -> eng::start",
            "main -> eng::Base::instance",
            "main -> eng::Base::open",
            "main -> eng::helper",
            "main -> eng::start",
            "main -> helper",
        ]
    );
}

/// `using namespace eng;`, `using eng::Motor;` and `namespace m = eng;` tell
/// what a name stands for, and a method defined there is one of the class.
#[test]
fn a_file_using_a_namespace_reads_it() {
    let tree = "
=== motor.hpp
namespace eng {
struct Config { int size; };
class Motor { public: void start(); void stop(); static Motor create(Config config); };
void helper();
namespace deep { class Pump { public: void open(); }; }
}
=== motor.cpp
#include \"motor.hpp\"
using namespace eng;
void Motor::start() { stop(); helper(); }
Motor Motor::create(Config config) { Motor motor; motor.start(); return motor; }
=== main.cpp
#include \"motor.hpp\"
using eng::Motor;
namespace m = eng;
namespace d = m::deep;
void run(Motor motor, m::Config config) { motor.stop(); m::helper(); Motor::create(config); }
void pump(d::Pump pump) { pump.open(); }
void other(Config config) { helper(); }
";
    assert_eq!(
        calls(tree),
        [
            "Motor::create -> eng::Motor",
            "Motor::create -> eng::Motor::start",
            "Motor::start -> eng::Motor::stop",
            "Motor::start -> eng::helper",
            "other -> eng::helper",
            "pump -> eng::deep::Pump::open",
            "run -> eng::Motor::create",
            "run -> eng::Motor::stop",
            "run -> eng::helper",
        ]
    );
    assert_eq!(
        references(tree),
        [
            "Motor::create -> eng::Config",
            "Motor::create -> eng::Motor",
            "eng::Motor::create -> eng::Config",
            "eng::Motor::create -> eng::Motor",
            "other -> eng::Config",
            "pump -> eng::deep::Pump",
            "run -> eng::Config",
            "run -> eng::Motor",
        ]
    );
}

/// The file including the header declaring it writes no more than its name.
#[test]
fn another_name_of_a_namespace_is_read_from_its_header() {
    let tree = "
=== scan.h
namespace esp::tracker {
class Device { public: void scan(); };
void begin();
}
=== client.h
#include \"scan.h\"
namespace esp::client {
namespace ble = esp::tracker;
namespace fs = std::filesystem;
class Client { void connect(ble::Device *device); };
}
=== client.cpp
#include \"client.h\"
namespace esp::client {
void Client::connect(ble::Device *device) { ble::begin(); device->scan(); fs::begin(); }
}
=== other.cpp
#include \"client.h\"
void run() { esp::client::ble::begin(); ble::begin(); }
";
    assert_eq!(
        calls(tree),
        [
            "esp::client::Client::connect -> esp::tracker::Device::scan",
            "esp::client::Client::connect -> esp::tracker::begin",
            "run -> esp::tracker::begin",
        ]
    );
    assert_eq!(
        references(tree),
        [
            "esp::client::Client::connect -> esp::tracker::Device",
            "esp::client::Client::connect -> esp::tracker::Device",
        ]
    );
}

/// By a declaration, by `new`, by what makes a pointer to it and among what a
/// constructor initializes: the constructor taking the arguments, or the type.
#[test]
fn an_object_is_created_of_a_type() {
    let tree = "
=== motor.hpp
enum class Mode { On, Off };
struct Config { int size; };
class Base { public: Base(int n); };
class Motor : public Base {
 public:
  Motor();
  Motor(int n, Config config);
  Motor(const char *name) : Base(1), config_(Config{1}) {}
  Config config_;
};
=== main.cpp
#include \"motor.hpp\"
void value() { Motor motor; }
void sized(Config config) { Motor motor(1, config); }
void made() { auto *motor = new Motor(\"a\"); }
void owned() { auto motor = std::make_unique<Motor>(1, Config{2}); }
void three() { Motor motor(1, 2, 3); }
void none(Motor *motor, Motor &other) { Motor *copy = motor; Mode mode = Mode::On; }
";
    assert_eq!(
        calls(tree),
        [
            "Motor::Motor -> Base::Base",
            "Motor::Motor -> Config",
            "made -> Motor::Motor",
            "owned -> Config",
            "owned -> Motor::Motor",
            "sized -> Motor::Motor",
            "three -> Motor",
            "value -> Motor::Motor",
        ]
    );
}

/// A class declares in a header what a source file defines, and a definition
/// is as near as its directory.
#[test]
fn a_member_defined_elsewhere_is_one() {
    let tree = "
=== a/repo.h
class Repo { public: void save(); void load(); };
=== a/repo.cpp
#include \"repo.h\"
void Repo::save() { load(); }
void Repo::load() {}
=== b/main.cpp
#include \"../a/repo.h\"
void run(Repo &repo) { repo.save(); repo.load(); }
";
    assert_eq!(
        calls(tree),
        [
            "Repo::save -> Repo::load",
            "run -> Repo::load",
            "run -> Repo::save",
        ]
    );
}

/// Two source files may each have a `Node`, a `LIMIT` and a `static` function
/// of one name, and no other file sees them.
#[test]
fn what_a_source_file_declares_is_seen_there() {
    let tree = "
=== a.cpp
#define LIMIT 1
struct Node { void go(); };
static void local(Node *node) { node->go(); }
void run_a() { local(nullptr); int limit = LIMIT; }
=== b.cpp
#define LIMIT 2
struct Node { void go(); };
static void local(Node *node) { node->go(); }
void run_b() { local(nullptr); int limit = LIMIT; }
=== c.cpp
void run_c() { local(nullptr); int limit = LIMIT; }
";
    assert_eq!(
        calls(tree),
        [
            "local -> Node::go",
            "local -> Node::go",
            "run_a -> LIMIT",
            "run_a -> local",
            "run_b -> LIMIT",
            "run_b -> local",
        ]
    );
    assert_eq!(references(tree), ["local -> Node", "local -> Node",]);
}

/// C has neither classes nor namespaces: a call is of the function, of the
/// macro or of none of them for a variable.
#[test]
fn a_function_of_c_is_called_by_its_name() {
    let tree = "
=== list.h
#ifndef LIST_H
#define LIST_H
#define LIST_EACH(item, list) for (item = list; item; item = item->next)
#define LIST_SIZE 10
typedef struct node { struct node *next; } node_t;
void list_add(node_t *list, node_t *item);
#endif
=== list.c
#include \"list.h\"
void list_add(node_t *list, node_t *item) { item->next = list; }
int list_count(struct node *list) {
  int count = 0;
  struct node *item;
  LIST_EACH(item, list) { count++; }
  return count < LIST_SIZE ? count : LIST_SIZE;
}
=== main.c
#include \"list.h\"
int each(int (*list_count)(int)) { return list_count(1); }
int main(void) { node_t list; list_add(&list, &list); return list_count(&list); }
";
    assert_eq!(
        calls(tree),
        [
            "list_count -> LIST_EACH",
            "list_count -> LIST_SIZE",
            "main -> list_add",
            "main -> list_count",
        ]
    );
    assert_eq!(
        references(tree),
        [
            "<module> -> node_t",
            "list_add -> node_t",
            "list_count -> node",
            "main -> node_t",
            "node_t -> node",
        ]
    );
}

/// `TEST(suite, name) { … }` is a function in C as it is in C++.
#[test]
fn a_function_written_by_a_macro_makes_its_calls() {
    let tree = "
=== test.c
int run(void) { return 1; }
TEST(list, add) { run(); }
static TASK(run_all, data) { run(); }
";
    assert_eq!(calls(tree), ["TASK -> run", "TEST -> run",]);
}

/// The members of a base are called by their names, on `this` and on a value;
/// those of a library or of a type parameter are not known.
#[test]
fn a_class_inherits_what_its_bases_declare() {
    let tree = "
=== base.hpp
class Base { public: void open(); void close(); };
class Left : public Base { public: void close(); };
=== leaf.cpp
#include \"base.hpp\"
class Leaf : public Left, private other::Library {
  void run() { open(); close(); this->open(); Base::close(); missing(); }
};
template <class T> class Mixed : public T { void run() { this->open(); T::close(); } };
void outside(Leaf &leaf, Leaf *pointer) { leaf.open(); pointer->close(); }
";
    assert_eq!(
        calls(tree),
        [
            "Leaf::run -> Base::close",
            "Leaf::run -> Base::open",
            "Leaf::run -> Left::close",
            "outside -> Base::open",
            "outside -> Left::close",
        ]
    );
    assert_eq!(extends(tree), ["Leaf -> Left", "Left -> Base",]);
}

/// The type of a field is in a header, which the file does not hold: a call is
/// of the only method of its name, though a type has the name of the field.
#[test]
fn a_value_of_a_type_of_a_header_calls_its_only_method() {
    let tree = "
=== http.h
namespace http { class Client { public: void get(); }; }
=== ble.h
class BleClient { public: int connection_index(); void close(); };
class Service { BleClient *client; void run(); };
class Other { public: void close(); };
=== service.cpp
#include \"ble.h\"
void Service::run() { this->client->connection_index(); client->close(); client->get(); }
";
    assert_eq!(
        calls(tree),
        [
            "Service::run -> BleClient::connection_index",
            "Service::run -> http::Client::get",
        ]
    );
}
/// The types of what headers declare are not read: a value is taken for one of
/// the type it is named after, the longest name first, that has the method.
#[test]
fn a_value_is_of_the_type_it_is_named_after() {
    let tree = "
=== types.h
class Client { public: void send(int size); };
class Server { public: void send(int size); };
class Signal { public: void wait(int time); };
class Lock { public: void wait(int time); };
class CallbackManager { public: void add(int id); };
class Manager { public: void add(int id); void stop(); };
class Registry { public: void stop(); };
class App { public: void start(); };
class Motor { public: void start(); };
=== service.h
#include \"types.h\"
extern App App;
class Service {
  Client client_;
  Signal m_waitSignal;
  CallbackManager callback_manager_;
  Manager other_;
  void run();
};
=== service.cpp
#include \"service.h\"
void Service::run() {
  client_.send(1);
  this->client_.send(1);
  m_waitSignal.wait(2);
  callback_manager_.add(3);
  App.start();
  other_.add(4);
  callback_manager_.stop();
}
";
    assert_eq!(
        calls(tree),
        [
            "Service::run -> App::start",
            "Service::run -> CallbackManager::add",
            "Service::run -> Client::send",
            "Service::run -> Signal::wait",
        ]
    );
}

/// `RepoPtr` and `repo_ref`, whose `typedef` is in a header, point to a `Repo`.
#[test]
fn a_pointer_to_a_type_has_its_name() {
    let tree = "
=== types.h
#include <memory>
class Repo { public: void save(); void load(); };
class Store { public: void save(); void load(); };
typedef std::shared_ptr<Repo> RepoPtr;
using StoreRef = Store &;
=== main.cpp
#include \"types.h\"
void run(RepoPtr first, const StoreRef second) {
  first->save();
  second.load();
  std::unique_ptr<Store> third;
  third->save();
}
";
    assert_eq!(
        calls(tree),
        [
            "run -> Repo::save",
            "run -> Store::load",
            "run -> Store::save",
        ]
    );
}

/// Several methods of a name are those of one type when all the others
/// override its: a call on a value of unknown type is of that one.
#[test]
fn a_method_the_others_override_is_the_one_called() {
    let tree = "
=== types.h
class Device { public: virtual void transmit(int size); void shut(); };
class Disk : public Device { public: void transmit(int size) override; void shut(); };
class Tape : public Device { public: void transmit(int size) override; };
class Door { public: void shut(); };
=== main.cpp
#include \"types.h\"
void run(int x) {
  find(x)->transmit(1);
  find(x)->shut();
}
";
    assert_eq!(calls(tree), ["run -> Device::transmit",]);
}

/// What a macro stands for is not written where it is used: the calls are
/// those of the macro.
#[test]
fn a_macro_makes_the_calls_of_its_value() {
    let tree = "
=== log.h
#define LOG_ERROR(text) log_write(LEVEL, text)
#define CHECK(x) do { if (!(x)) { LOG_ERROR(#x); stop(); } } while (0)
#define LEVEL 3
#define LIST(X) X(first) X(second)
void log_write(int level, const char *text);
void stop();
=== log.cpp
#include \"log.h\"
void log_write(int level, const char *text) { }
void stop() { }
=== main.cpp
#include \"log.h\"
void run(int x) {
  CHECK(x > 1);
  LOG_ERROR(\"done\");
  int level = LEVEL;
}
";
    assert_eq!(
        calls(tree),
        [
            "CHECK -> LOG_ERROR",
            "CHECK -> stop",
            "LOG_ERROR -> LEVEL",
            "LOG_ERROR -> log_write",
            "run -> CHECK",
            "run -> LEVEL",
            "run -> LOG_ERROR",
        ]
    );
    assert_eq!(references(tree), Vec::<String>::new());
}

/// The arguments, the labels and the attributes left out of the text of a file
/// still name functions and types.
#[test]
fn what_the_grammar_is_not_given_is_read() {
    let tree = "
=== lib.h
struct point { int x; };
int size(int x);
=== lib.c
int size(int x) { return x; }
void close(int x) { }
void stop(int x) { }
int address(int x) { return x; }
=== main.c
#include \"lib.h\"
#define LIMIT 4
void run(int x) {
  CHECK(x, return stop(size(x)));
  int *all = ALLOC(struct point, 4);
  FOREVER { size(x); }
  asm(\"ld %0\" : \"=r\"(x) : POINTER(address(x)));
  if (x) goto out;
  TRY { stop(x); } CATCH(...) { close(x); }
out:
#ifdef DEBUG
  close(x);
#endif
}
int open P_((struct point *origin)) { return size(origin->x); }
static int values[4] ALIGNED(LIMIT) = {1};
";
    assert_eq!(
        calls(tree),
        [
            "<module> -> LIMIT",
            "open -> size",
            "run -> address",
            "run -> close",
            "run -> size",
            "run -> stop",
        ]
    );
    assert_eq!(references(tree), ["open -> point", "run -> point",]);
}

/// What a class with an uppercase name declares by it is a constructor, and
/// what is made with it an object.
#[test]
fn a_class_may_have_the_name_of_a_macro() {
    let tree = "
=== led.h
class Pin { public: void set(); };
class LED {
 public:
  LED() = default;
  LED(Pin *pin, int size) : pin(pin) { this->on(); }
  explicit LED(Pin *pin);
  void on();
  static LED &instance();
  Pin *pin;
};
#define MAKE(x) new LED(x)
=== led.cpp
#include \"led.h\"
LED::LED(Pin *pin) : pin(pin) { on(); }
void LED::on() { pin->set(); }
void both(Pin *pin) {
  auto led = LED(pin, 3);
  led.on();
}
void one(Pin *pin) {
  LED *led = new LED(pin);
  LED{pin}.on();
}
void shared() { LED::instance().on(); }
void none() { LED led; }
void made(Pin *pin) { MAKE(pin)->on(); }
";
    assert_eq!(
        calls(tree),
        [
            "LED::LED -> LED::on",
            "LED::LED -> LED::on",
            "LED::on -> Pin::set",
            "both -> LED::LED",
            "both -> LED::on",
            "made -> LED::on",
            "made -> MAKE",
            "none -> LED::LED",
            "one -> LED::LED",
            "one -> LED::on",
            "shared -> LED::instance",
            "shared -> LED::on",
        ]
    );
}
