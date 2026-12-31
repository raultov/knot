//! Rust: the crates of one package, whose entities may share an FQN (issue
//! #297).

use super::super::test_utils::located_edges_of_tree;
use crate::models::RelationshipType;

const MANIFEST: &str = "[package]\nname = \"demo\"\nversion = \"0.1.0\"\n";

/// The edges of the files of `tree` in the package `manifest` declares, as
/// `<file>#<name> -> <file>#<name>`, without what every path starts with.
fn edges_with(manifest: &str, tree: &str, rel_type: &RelationshipType) -> Vec<String> {
    let tree = format!("\n=== Cargo.toml\n{manifest}{tree}");
    let edges = located_edges_of_tree(&tree, rel_type).into_iter();
    let short = |edge: String| edge.replace("#demo::", "#").replace("src/", "");
    let mut edges: Vec<String> = edges.map(short).collect();
    edges.sort();
    edges
}

fn calls(tree: &str) -> Vec<String> {
    edges_with(MANIFEST, tree, &RelationshipType::Calls)
}

/// The issue: a function of each root, called by a bare name, by a keyword
/// path, through a glob import and in a macro.
#[test]
fn a_crate_calls_its_own_function() {
    let tree = "
=== src/lib.rs
pub mod store;
pub fn helper() {}
=== src/store.rs
pub fn open() { crate::helper(); super::helper(); }
=== src/main.rs
mod cli;
fn helper() {}
fn main() { helper(); }
fn by_keyword() { self::helper(); crate::helper(); }
fn in_macro() { assert!(helper()); }
=== src/cli.rs
use super::*;
pub fn by_crate() { crate::helper(); }
fn by_super() { super::helper(); }
fn by_glob() { helper(); }
";
    assert_eq!(
        calls(tree),
        [
            "cli.rs#cli::by_crate -> main.rs#helper",
            "cli.rs#cli::by_glob -> main.rs#helper",
            "cli.rs#cli::by_super -> main.rs#helper",
            "main.rs#by_keyword -> main.rs#helper",
            "main.rs#in_macro -> main.rs#helper",
            "main.rs#main -> main.rs#helper",
            "store.rs#store::open -> lib.rs#helper",
        ]
    );
}

/// The name of the package's library means it from the binary too, whatever
/// the binary declares under the same names.
#[test]
fn the_name_of_the_library_means_the_library() {
    let tree = "
=== src/lib.rs
pub fn helper() {}
pub mod util { pub fn warm() {} }
=== src/main.rs
mod cli;
mod util { pub fn warm() {} }
use demo::helper as of_lib;
use demo::util as lib_util;
fn helper() {}
fn by_name() { demo::helper(); demo::util::warm(); }
fn renamed() { of_lib(); lib_util::warm(); }
fn own() { util::warm(); }
=== src/cli.rs
use demo::helper;
pub fn imported() { helper(); }
fn through_the_root() { crate::of_lib(); }
=== tests/it.rs
use demo::util;
fn checks() { demo::helper(); util::warm(); }
=== src/bin/tool.rs
fn helper() {}
fn main() { demo::helper(); helper(); demo::util::warm(); }
";
    assert_eq!(
        calls(tree),
        [
            "bin/tool.rs#bin::tool::main -> bin/tool.rs#bin::tool::helper",
            "bin/tool.rs#bin::tool::main -> lib.rs#helper",
            "bin/tool.rs#bin::tool::main -> lib.rs#util::warm",
            "cli.rs#cli::imported -> lib.rs#helper",
            "cli.rs#cli::through_the_root -> lib.rs#helper",
            "main.rs#by_name -> lib.rs#helper",
            "main.rs#by_name -> lib.rs#util::warm",
            "main.rs#own -> main.rs#util::warm",
            "main.rs#renamed -> lib.rs#helper",
            "main.rs#renamed -> lib.rs#util::warm",
            "tests/it.rs#__fixture::tests::it::checks -> lib.rs#helper",
            "tests/it.rs#__fixture::tests::it::checks -> lib.rs#util::warm",
        ]
    );
}

/// Nobody calls what a binary declares, by a path or by a name alone.
#[test]
fn what_a_binary_declares_is_its_own() {
    let tree = "
=== src/lib.rs
pub mod store;
pub struct Draft;
=== src/store.rs
use super::*;
pub fn by_path() { crate::only_main(); super::only_main(); }
fn by_glob() { only_main(); }
fn by_method() { let x = make(); x.parse_all(); x.start_tool(); }
fn by_namesake(it: Holder) { it.args.parse_all(); it.tool.start_tool(); }
=== src/main.rs
mod cli;
struct Args;
impl Args { pub fn parse_all(&self) {} }
pub fn only_main() {}
=== src/cli.rs
fn by_method() { let x = make(); x.parse_all(); x.start_tool(); }
fn by_namesake(it: Holder) { it.args.parse_all(); }
=== src/bin/tool.rs
pub struct Tool;
impl Tool { pub fn start_tool(&self) {} }
fn main() { crate::only_main(); let x = make(); x.parse_all(); x.start_tool(); }
=== tests/it.rs
fn checks() { demo::only_main(); let x = make(); x.parse_all(); x.start_tool(); }
";
    assert_eq!(
        calls(tree),
        [
            "bin/tool.rs#bin::tool::main -> bin/tool.rs#bin::tool::Tool::start_tool",
            "cli.rs#cli::by_method -> main.rs#Args::parse_all",
            "cli.rs#cli::by_namesake -> main.rs#Args::parse_all",
        ]
    );
}

/// A module both roots declare is of both crates, and so are those below it.
#[test]
fn a_module_of_both_roots_is_of_both_crates() {
    let tree = "
=== src/lib.rs
mod util;
pub fn helper() {}
pub fn run() { util::warm(); crate::util::deep::dig(); }
=== src/main.rs
mod util;
mod cli;
fn helper() {}
fn only_main() {}
fn main() { util::warm(); crate::util::deep::dig(); }
fn typed(cell: util::Cell) { cell.heat(); }
=== src/cli.rs
use crate::util::Cell;
fn typed(cell: &Cell) { cell.heat(); cell.cool(); }
impl Cell { fn cool(&self) {} }
=== src/util/mod.rs
pub mod deep;
pub struct Cell;
impl Cell { pub fn heat(&self) {} }
pub fn warm() { crate::helper(); deep::dig(); crate::only_main(); }
=== src/util/deep.rs
pub fn dig() { super::warm(); }
";
    assert_eq!(
        calls(tree),
        [
            "cli.rs#cli::typed -> cli.rs#util::Cell::cool",
            "cli.rs#cli::typed -> util/mod.rs#util::Cell::heat",
            "lib.rs#run -> util/deep.rs#util::deep::dig",
            "lib.rs#run -> util/mod.rs#util::warm",
            "main.rs#main -> util/deep.rs#util::deep::dig",
            "main.rs#main -> util/mod.rs#util::warm",
            "main.rs#typed -> util/mod.rs#util::Cell::heat",
            "util/deep.rs#util::deep::dig -> util/mod.rs#util::warm",
            "util/mod.rs#util::warm -> lib.rs#helper",
            "util/mod.rs#util::warm -> main.rs#only_main",
            "util/mod.rs#util::warm -> util/deep.rs#util::deep::dig",
        ]
    );
}

/// A file no `mod` declares may be of any crate: a macro may write the
/// declaration.
#[test]
fn a_file_of_an_unknown_crate_keeps_its_edges() {
    let tree = "
=== src/lib.rs
pub fn helper() {}
fn run() { crate::orphan::alone(); }
=== src/main.rs
fn helper() {}
fn only_main() {}
fn main() { crate::orphan::alone(); }
=== src/orphan.rs
pub fn alone() { crate::helper(); crate::only_main(); }
=== tests/it.rs
fn checks() { demo::orphan::alone(); }
";
    assert_eq!(
        calls(tree),
        [
            "lib.rs#run -> orphan.rs#orphan::alone",
            "main.rs#main -> orphan.rs#orphan::alone",
            "orphan.rs#orphan::alone -> lib.rs#helper",
            "orphan.rs#orphan::alone -> main.rs#only_main",
            "tests/it.rs#__fixture::tests::it::checks -> orphan.rs#orphan::alone",
        ]
    );
}

/// The files `#[path]` and `include!` name are of the crates naming them.
#[test]
fn a_file_named_by_its_path_is_of_the_crate_naming_it() {
    let tree = "
=== src/lib.rs
#[path = \"imp/both.rs\"]
mod sys;
pub fn helper() {}
pub fn run() { sys::shared(); }
=== src/main.rs
#[path = \"imp/both.rs\"]
mod sys;
#[path = \"imp/unix.rs\"]
mod own;
include!(\"table.rs\");
fn helper() {}
fn main() { sys::shared(); own::start(); }
=== src/imp/both.rs
pub fn shared() { crate::helper(); }
=== src/imp/unix.rs
pub fn start() { crate::helper(); }
=== src/table.rs
fn row() { crate::helper(); }
";
    assert_eq!(
        calls(tree),
        [
            "imp/both.rs#imp::both::shared -> lib.rs#helper",
            "imp/unix.rs#imp::unix::start -> main.rs#helper",
            "lib.rs#run -> imp/both.rs#imp::both::shared",
            "main.rs#main -> imp/both.rs#imp::both::shared",
            "main.rs#main -> imp/unix.rs#imp::unix::start",
            "table.rs#table::row -> main.rs#helper",
        ]
    );
}

/// A test may compile a module of the binary as its own.
#[test]
fn a_module_of_a_binary_is_of_the_test_naming_it() {
    let tree = "
=== src/lib.rs
pub fn helper() {}
=== src/main.rs
mod cli;
struct App;
impl App { fn run(&self) {} }
fn helper() {}
=== src/cli.rs
pub struct Args;
impl Args { pub fn read(&self) {} }
pub fn start() { crate::helper(); }
=== tests/it.rs
#[path = \"../src/cli.rs\"]
mod cli;
fn checks(app: &demo::App) { cli::start(); app.run(); }
fn by_name(it: Holder) { it.args.read(); it.app.run(); }
=== tests/common/mod.rs
#[path = \"../../src/cli.rs\"]
mod cli;
fn typed(args: &cli::Args) { cli::start(); args.read(); }
";
    assert_eq!(
        calls(tree),
        [
            "cli.rs#cli::start -> main.rs#helper",
            "tests/common/mod.rs#__fixture::tests::common::typed -> cli.rs#cli::Args::read",
            "tests/common/mod.rs#__fixture::tests::common::typed -> cli.rs#cli::start",
            "tests/it.rs#__fixture::tests::it::by_name -> cli.rs#cli::Args::read",
            "tests/it.rs#__fixture::tests::it::checks -> cli.rs#cli::start",
        ]
    );
}

/// Two types of one FQN have each their own methods: one the binary's does
/// not declare is not that of the library's.
#[test]
fn a_type_of_each_crate_has_its_own_methods() {
    let tree = "
=== src/lib.rs
pub struct App;
impl App {
    pub fn new() -> Self { App }
    pub fn run(&self) { self.save(); }
    pub fn save(&self) {}
    pub fn load() {}
}
=== src/main.rs
mod cli;
struct App;
impl App {
    fn new() -> Self { App }
    fn run(&self) {}
}
fn main() { let app = App::new(); app.run(); app.save(); App::load(); }
fn of_lib(app: &demo::App) { app.run(); app.save(); demo::App::load(); }
=== src/cli.rs
use crate::App;
pub fn start(app: &App) { app.run(); app.extra(); app.save(); }
impl App { pub fn extra(&self) { self.run(); } }
fn by_name(it: Holder) { it.app.run(); }
";
    assert_eq!(
        calls(tree),
        [
            "cli.rs#App::extra -> main.rs#App::run",
            "cli.rs#cli::by_name -> main.rs#App::run",
            "cli.rs#cli::start -> cli.rs#App::extra",
            "cli.rs#cli::start -> main.rs#App::run",
            "lib.rs#App::run -> lib.rs#App::save",
            "main.rs#main -> main.rs#App::new",
            "main.rs#main -> main.rs#App::run",
            "main.rs#of_lib -> lib.rs#App::load",
            "main.rs#of_lib -> lib.rs#App::run",
            "main.rs#of_lib -> lib.rs#App::save",
        ]
    );
}

/// What a trait gives a type of one crate it does not give its homonym.
#[test]
fn a_trait_of_each_crate_gives_its_own_methods() {
    let tree = "
=== src/lib.rs
pub trait Store { fn save(&self) {} }
pub struct Disk;
impl Store for Disk {}
pub fn run(disk: &Disk) { disk.save(); }
=== src/main.rs
mod cli;
struct Disk;
struct Tape;
trait Load { fn load(&self) {} }
impl Load for Disk {}
impl Load for demo::Disk {}
impl demo::Store for Tape {}
fn own(disk: &Disk) { disk.load(); disk.save(); }
=== src/cli.rs
use crate::{Disk, Load, Tape};
use demo::Store;
fn own(disk: &Disk) { disk.load(); }
fn of_lib(disk: &demo::Disk) { disk.load(); disk.save(); }
fn given(tape: &Tape) { tape.save(); }
";
    assert_eq!(
        calls(tree),
        [
            "cli.rs#cli::given -> lib.rs#Store::save",
            "cli.rs#cli::of_lib -> lib.rs#Store::save",
            "cli.rs#cli::of_lib -> main.rs#Load::load",
            "cli.rs#cli::own -> main.rs#Load::load",
            "lib.rs#run -> lib.rs#Store::save",
            "main.rs#own -> main.rs#Load::load",
        ]
    );
}

/// A binary implements traits for the types of its library, which calls none
/// of these methods.
#[test]
fn a_binary_implements_a_trait_for_a_type_of_its_library() {
    let tree = "
=== src/lib.rs
pub mod store;
pub fn run() { let disk = store::Disk::from(1); let tape = store::Tape::from(1); }
=== src/store.rs
pub struct Disk;
pub struct Tape;
impl From<u8> for Tape { fn from(of: u8) -> Self { Tape } }
=== src/main.rs
mod cli;
use demo::store::{Disk, Tape};
struct Args;
trait Load { fn load(&self); }
impl Load for Disk { fn load(&self) {} }
impl From<&Args> for Disk { fn from(args: &Args) -> Self { Disk } }
impl From<Args> for String { fn from(args: Args) -> Self { String::new() } }
fn main() { let disk = Disk::from(&args); disk.load(); let name = String::from(\"a\"); }
fn of_lib() { Tape::from(1); }
=== src/cli.rs
fn read() { let disk = demo::store::Disk::from(&args); }
=== src/bin/tool.rs
use demo::store::Disk;
struct Opts;
impl From<Opts> for Disk { fn from(opts: Opts) -> Self { Disk } }
fn main() { let disk = Disk::from(opts); }
";
    assert_eq!(
        calls(tree),
        [
            "bin/tool.rs#bin::tool::main -> bin/tool.rs#bin::tool::Disk::from",
            "cli.rs#cli::read -> main.rs#Disk::from",
            "lib.rs#run -> store.rs#store::Tape::from",
            "main.rs#main -> main.rs#Disk::from",
            "main.rs#main -> main.rs#Disk::load",
            "main.rs#of_lib -> store.rs#store::Tape::from",
        ]
    );
}

#[test]
fn the_types_and_macros_of_each_crate_are_its_own() {
    let tree = "
=== src/lib.rs
#[macro_use]
mod macros;
pub struct Config;
pub fn load(config: &Config) { note!(); }
=== src/macros.rs
macro_rules! note { () => {} }
#[macro_export]
macro_rules! shown { () => {} }
=== src/main.rs
mod cli;
macro_rules! note { () => {} }
macro_rules! shown { () => {} }
struct Config;
fn main() { let config: Config = make(); note!(); demo::shown!(); }
fn of_lib(config: &demo::Config) {}
=== src/cli.rs
use crate::Config;
fn run(config: &Config) { note!(); shown!(); }
";
    assert_eq!(
        edges_with(MANIFEST, tree, &RelationshipType::References),
        [
            "cli.rs#<module> -> main.rs#Config",
            "cli.rs#cli::run -> main.rs#Config",
            "lib.rs#load -> lib.rs#Config",
            "main.rs#main -> main.rs#Config",
            "main.rs#of_lib -> lib.rs#Config",
        ]
    );
    assert_eq!(
        edges_with(MANIFEST, tree, &RelationshipType::MacroCalls),
        [
            "cli.rs#cli::run -> main.rs#note",
            "cli.rs#cli::run -> main.rs#shown",
            "lib.rs#load -> macros.rs#macros::note",
            "main.rs#main -> macros.rs#macros::shown",
            "main.rs#main -> main.rs#note",
        ]
    );
}

/// The two roots give one path to what different modules declare.
#[test]
fn a_reexport_is_of_the_crate_writing_it() {
    let tree = "
=== src/lib.rs
pub mod config;
pub use config::Config;
pub mod prelude { pub use crate::config::*; }
pub fn load(config: &crate::Config) { config.check(); }
=== src/config.rs
pub struct Config;
impl Config { pub fn check(&self) {} }
pub fn start() {}
=== src/main.rs
mod cli;
mod settings;
use demo::prelude::start;
use settings::Config;
=== src/settings.rs
pub struct Config;
impl Config { pub fn check(&self) {} }
=== src/cli.rs
use crate::Config;
fn own(config: &Config) { config.check(); }
fn of_lib(config: &demo::Config) { config.check(); crate::start(); }
";
    assert_eq!(
        calls(tree),
        [
            "cli.rs#cli::of_lib -> config.rs#config::Config::check",
            "cli.rs#cli::of_lib -> config.rs#config::start",
            "cli.rs#cli::own -> settings.rs#settings::Config::check",
            "lib.rs#load -> config.rs#config::Config::check",
        ]
    );
}

/// A macro writes the re-export: what a glob import of the library may bring is
/// the only one of the library, and is not seen where nothing imports it.
#[test]
fn a_glob_of_the_library_brings_what_a_macro_gives() {
    let tree = "
=== src/lib.rs
mod inner;
cfg_if! { if #[cfg(unix)] { pub use inner::*; } }
=== src/inner.rs
pub struct Gauge;
impl Gauge { pub fn read(&self) {} }
pub struct Meter;
impl Meter { pub fn read(&self) {} }
=== src/main.rs
mod cli;
use demo::*;
fn of_lib(gauge: &Gauge) { gauge.read(); }
fn has_homonym(meter: &Meter) { meter.read(); }
=== src/cli.rs
pub struct Meter;
impl Meter { pub fn read(&self) {} }
fn not_imported(gauge: &Gauge) { gauge.read(); }
";
    assert_eq!(
        calls(tree),
        [
            "main.rs#has_homonym -> inner.rs#inner::Meter::read",
            "main.rs#of_lib -> inner.rs#inner::Gauge::read",
        ]
    );
}

/// An alias in a module of both crates is the type it names.
#[test]
fn an_alias_of_both_crates_is_the_type_it_names() {
    let tree = "
=== src/lib.rs
mod util;
pub struct Tape;
impl Tape { pub fn wind(&self) {} }
=== src/main.rs
mod util;
use util::Play;
fn main(reel: &util::Reel) { reel.play(); reel.wind(); }
=== src/util.rs
pub type Reel = crate::Tape;
pub trait Play { fn play(&self) {} }
impl Play for Reel {}
fn run(reel: &Reel) { reel.play(); reel.wind(); }
fn named(tape: &crate::Tape) { tape.play(); }
";
    assert_eq!(
        calls(tree),
        [
            "main.rs#main -> lib.rs#Tape::wind",
            "main.rs#main -> util.rs#util::Play::play",
            "util.rs#util::named -> util.rs#util::Play::play",
            "util.rs#util::run -> lib.rs#Tape::wind",
            "util.rs#util::run -> util.rs#util::Play::play",
        ]
    );
}

/// A name hides no other one: what a value may be stays as little known as
/// with the methods of every crate.
#[test]
fn a_method_of_a_binary_leaves_its_name_ambiguous() {
    let tree = "
=== src/lib.rs
pub mod store;
pub struct Size;
impl Size { pub fn display(&self) {} pub fn grow(&self) {} }
=== src/store.rs
pub struct Tape;
impl Tape { pub fn turn(&self) {} }
fn any() { let x = make(); x.display(); x.shrink(); x.grow(); x.turn(); }
=== src/main.rs
mod cli;
struct View;
impl View { fn display(&self) {} fn shrink(&self) {} }
struct Size;
impl Size { fn grow(&self) {} }
=== src/cli.rs
fn any() { let x = make(); x.display(); x.shrink(); x.grow(); x.turn(); }
";
    assert_eq!(
        calls(tree),
        [
            "cli.rs#cli::any -> main.rs#Size::grow",
            "cli.rs#cli::any -> main.rs#View::shrink",
            "cli.rs#cli::any -> store.rs#store::Tape::turn",
            "store.rs#store::any -> lib.rs#Size::grow",
            "store.rs#store::any -> store.rs#store::Tape::turn",
        ]
    );
}

/// `byte_format` is a `ByteFormat`: of the crate of the caller when that one
/// has the method, else of the library.
#[test]
fn a_value_is_of_the_type_it_is_named_after_in_either_crate() {
    let tree = "
=== src/lib.rs
pub enum ByteFormat { Metric }
impl ByteFormat { pub fn width(&self) {} pub fn total(&self) {} }
fn of_lib(it: Holder) { it.byte_format.width(); it.byte_format.total(); it.byte_format.parse_all(); }
=== src/main.rs
mod options;
fn main(it: Holder) { it.byte_format.width(); it.byte_format.total(); it.byte_format.parse_all(); }
=== src/options.rs
pub enum ByteFormat { Binary }
impl ByteFormat { pub fn total(&self) {} pub fn parse_all(&self) {} }
";
    assert_eq!(
        calls(tree),
        [
            "lib.rs#of_lib -> lib.rs#ByteFormat::total",
            "lib.rs#of_lib -> lib.rs#ByteFormat::width",
            "main.rs#main -> lib.rs#ByteFormat::width",
            "main.rs#main -> options.rs#options::ByteFormat::parse_all",
            "main.rs#main -> options.rs#options::ByteFormat::total",
        ]
    );
}

/// The library calls a method of its trait on what the binary gives it.
#[test]
fn a_trait_of_the_library_leads_to_what_a_binary_implements() {
    let tree = "
=== src/lib.rs
pub trait Incoming { fn on_job(&self); fn on_status(&self); }
pub struct Http<S> { handler: S }
impl<S: Incoming> Http<S> { pub fn start(self) { let handler = self.handler; handler.on_job(); handler.on_stop(); } }
pub fn serve(incoming: &dyn Incoming) { incoming.on_job(); incoming.on_status(); }
struct Quiet;
impl Incoming for Quiet { fn on_status(&self) {} }
=== src/main.rs
struct Scheduler;
impl demo::Incoming for Scheduler { fn on_job(&self) {} fn on_status(&self) {} }
trait Stop { fn on_stop(&self); }
impl Stop for Scheduler { fn on_stop(&self) {} }
";
    assert_eq!(
        calls(tree),
        [
            "lib.rs#Http::start -> main.rs#Scheduler::on_job",
            "lib.rs#serve -> main.rs#Scheduler::on_job",
        ]
    );
}

/// What a path of a binary goes through may be an import that only its file
/// knows: the library is looked in once the binary has nothing of that path.
#[test]
fn a_path_through_an_import_of_a_binary_leads_to_its_library() {
    let tree = "
=== src/lib.rs
mod channel;
pub mod store;
pub fn load() {}
pub fn own() {}
pub struct Session;
impl Session { pub fn open(&self) {} }
=== src/channel.rs
#[macro_export]
macro_rules! is_nightly { () => {} }
macro_rules! print { () => {} }
=== src/store.rs
pub fn load() {}
pub fn warm() {}
pub fn hidden() {}
=== src/main.rs
use demo as lib;
use demo::load;
use demo::store as kept;
use crate::lib::{is_nightly, Session};
use self::kept::warm as heat;
fn own() {}
fn run(session: &Session) { load(); session.open(); heat(); is_nightly!(); print!(); hidden(); }
mod tests {
    use super::Session;
    fn checks(session: &Session) { super::load(); super::own(); session.open(); crate::Session::open(); }
}
";
    assert_eq!(
        calls(tree),
        [
            "main.rs#run -> lib.rs#Session::open",
            "main.rs#run -> lib.rs#load",
            "main.rs#run -> store.rs#store::warm",
            "main.rs#tests::checks -> lib.rs#Session::open",
            "main.rs#tests::checks -> lib.rs#load",
            "main.rs#tests::checks -> main.rs#own",
        ]
    );
    assert_eq!(
        edges_with(MANIFEST, tree, &RelationshipType::MacroCalls),
        ["main.rs#run -> channel.rs#channel::is_nightly"]
    );
}

/// The roots a manifest names, and those Cargo finds in `src/bin`.
#[test]
fn the_roots_of_a_package_are_told_by_cargo() {
    let manifest = "[package]\nname = \"pkg\"\n[lib]\nname = \"demo\"\npath = \"src/demo.rs\"\n\
                    [[bin]]\nname = \"tool\"\npath = \"src/tool.rs\"\n";
    let tree = "
=== src/demo.rs
mod util;
pub fn helper() { util::warm(); }
=== src/util.rs
pub fn warm() { crate::helper(); }
=== src/main.rs
mod cli;
fn helper() {}
=== src/cli.rs
fn run() { crate::helper(); demo::helper(); x.of_tool(); }
=== src/tool.rs
mod args;
fn helper() {}
struct Tool;
impl Tool { pub fn of_tool(&self) {} }
fn main() { helper(); demo::helper(); args::read(); }
=== src/args.rs
pub fn read() { crate::helper(); let x = make(); x.of_tool(); }
=== src/bin/multi/main.rs
mod part;
fn helper() {}
=== src/bin/multi/part.rs
fn run() { crate::helper(); }
";
    assert_eq!(
        edges_with(manifest, tree, &RelationshipType::Calls),
        [
            "args.rs#args::read -> tool.rs#tool::Tool::of_tool",
            "args.rs#args::read -> tool.rs#tool::helper",
            "bin/multi/part.rs#bin::multi::part::run -> bin/multi/main.rs#bin::multi::helper",
            "cli.rs#cli::run -> demo.rs#helper",
            "cli.rs#cli::run -> main.rs#helper",
            "demo.rs#helper -> util.rs#util::warm",
            "tool.rs#tool::main -> args.rs#args::read",
            "tool.rs#tool::main -> demo.rs#helper",
            "tool.rs#tool::main -> tool.rs#tool::helper",
            "util.rs#util::warm -> demo.rs#helper",
        ]
    );
}

/// Packages of one name, and the tests of two packages, declare one FQN too.
#[test]
fn the_nearest_package_of_a_name_is_meant() {
    let tree = "
=== one/Cargo.toml
[package]
name = \"app\"
=== one/src/main.rs
fn helper() {}
fn main() { helper(); }
=== one/tests/it.rs
fn setup() {}
fn checks() { setup(); }
=== two/Cargo.toml
[package]
name = \"app\"
=== two/src/main.rs
mod cli;
struct Args;
impl Args { fn read(&self) {} }
fn helper() {}
fn main() { helper(); }
=== two/src/cli.rs
fn run(args: &crate::Args) { crate::helper(); args.read(); }
=== two/tests/it.rs
struct Fixture;
impl Fixture { fn make() {} }
fn setup() { Fixture::make(); }
fn checks() { setup(); }
=== three/Cargo.toml
[package]
name = \"app\"
=== three/src/lib.rs
pub fn helper() {}
=== three/tests/it.rs
struct Fixture;
impl Fixture { fn make() {} }
fn setup() { Fixture::make(); app::helper(); }
";
    assert_eq!(
        calls(tree),
        [
            "one/main.rs#app::main -> one/main.rs#app::helper",
            "one/tests/it.rs#__fixture::tests::it::checks -> one/tests/it.rs#__fixture::tests::it::setup",
            "three/tests/it.rs#__fixture::tests::it::setup -> three/lib.rs#app::helper",
            "three/tests/it.rs#__fixture::tests::it::setup -> three/tests/it.rs#__fixture::tests::it::Fixture::make",
            "two/cli.rs#app::cli::run -> two/main.rs#app::Args::read",
            "two/cli.rs#app::cli::run -> two/main.rs#app::helper",
            "two/main.rs#app::main -> two/main.rs#app::helper",
            "two/tests/it.rs#__fixture::tests::it::checks -> two/tests/it.rs#__fixture::tests::it::setup",
            "two/tests/it.rs#__fixture::tests::it::setup -> two/tests/it.rs#__fixture::tests::it::Fixture::make",
        ]
    );
}
