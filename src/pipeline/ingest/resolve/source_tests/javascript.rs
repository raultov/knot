//! JavaScript and TypeScript.

use super::super::test_utils::{edges_of_repo, edges_of_tree, files_of_tree, placed_edges_of_tree};
use super::calls;
use crate::models::RelationshipType;
use crate::pipeline::parser::test_utils::parse_repo;

/// Issue #230: a default import is what the module exports by default,
/// whatever the local name, in JavaScript and TypeScript, and wherever the
/// export is written.
#[test]
fn a_default_import_under_another_name_is_followed() {
    let caller =
        "import Power from './engine';\n\nexport function start() {\n  return new Power();\n}\n";
    for exported in [
        "export default class Engine {}\n",
        "export default function Engine() {}\n",
        "export default async function* Engine() {}\n",
        "class Engine {}\n\nexport default Engine;\n",
        "class Engine {}\n\nexport { Engine as default };\n",
        // Another export named like the import is not the default one.
        "export class Power {}\n\nexport default class Engine {}\n",
    ] {
        for extension in ["js", "ts"] {
            let engine = format!("src/engine.{extension}");
            let main = format!("src/main.{extension}");
            let files = [(engine.as_str(), exported), (main.as_str(), caller)];
            assert_eq!(
                calls(&files),
                ["start -> Engine"],
                "{extension}: {exported}"
            );
        }
    }
    let commonjs = "class Engine {}\n\nmodule.exports = Engine;\n";
    let files = [("src/engine.js", commonjs), ("src/main.js", caller)];
    assert_eq!(calls(&files), ["start -> Engine"]);

    // Knot names an anonymous default function `default` in TypeScript.
    let files = [
        ("src/run.ts", "export default () => 1;\n"),
        (
            "src/main.ts",
            "import launch from './run';\n\nexport function start() {\n  return launch();\n}\n",
        ),
    ];
    assert_eq!(calls(&files), ["start -> default"]);
}

/// Issue #230: nothing is guessed for the default import of a package, nor of
/// a module whose default export is unknown; the name lookup stays.
#[test]
fn a_default_import_of_an_unknown_export_binds_by_its_name_only() {
    let main = |specifier: &str| {
        format!(
            "import Power from '{specifier}';\nimport Engine from '{specifier}';\n\nexport function start() {{\n  return [new Power(), new Engine()];\n}}\n"
        )
    };
    let wrapped = "class Engine {}\n\nexport default wrap(Engine);\n";
    for extension in ["js", "ts"] {
        let caller = format!("src/main.{extension}");
        let engine = format!("src/engine.{extension}");
        // An unrelated anonymous default export, and a directory named like
        // the module, which its file hides.
        let run = format!("src/run.{extension}");
        let index = format!("src/engine/index.{extension}");
        let started = |specifier: &str| {
            let caller_source = main(specifier);
            let edges = calls(&[
                (engine.as_str(), wrapped),
                (run.as_str(), "export default () => 1;\n"),
                (index.as_str(), "export default class Motor {}\n"),
                (caller.as_str(), caller_source.as_str()),
            ]);
            let of_start = edges.into_iter().filter(|e| e.starts_with("start"));
            of_start.collect::<Vec<_>>()
        };
        assert_eq!(started("engine"), ["start -> Engine"], "{extension}");
        assert_eq!(started("./engine"), ["start -> Engine"], "{extension}");
        assert!(started("./missing").is_empty(), "{extension}");
    }
}

/// Issue #230: what a module exports is a declaration of its own, neither a
/// member of a class nor a method of an object.
#[test]
fn a_member_is_not_what_its_module_exports() {
    let main = "import go from './api';\n\nexport function start() {\n  go();\n}\n";
    let members = "class Api {\n  client = null;\n\n  default() {}\n}\n\n\
        const tools = {\n  client() {},\n  default() {},\n};\n\n";
    for (exported, expected) in [
        (
            "function client() {}\n\nexport default client;\n",
            &["start -> client"][..],
        ),
        // Declared by another module, or by none.
        (
            "import { client } from './other';\n\nexport default client;\n",
            &[],
        ),
        ("export default wrap(tools);\n", &[]),
    ] {
        for extension in ["js", "ts"] {
            let api = format!("src/api.{extension}");
            let caller = format!("src/main.{extension}");
            let source = format!("{members}{exported}");
            let edges = calls(&[(api.as_str(), &source), (caller.as_str(), main)]);
            assert_eq!(edges, expected, "{extension}: {exported}");
        }
    }
    let commonjs = format!("{members}function client() {{}}\n\nmodule.exports = client;\n");
    let edges = calls(&[("src/api.js", &commonjs), ("src/main.js", main)]);
    assert_eq!(edges, ["start -> client"]);
}

/// Issue #230: a package is no file of the directory of the module importing
/// it, whatever the name of one.
#[test]
fn a_package_is_not_a_file_beside_the_import() {
    for exported in [
        "export default function fake() {}\n",
        "export default class Fake {}\n",
        "export default () => 1;\n",
        "function fake() {}\n\nexport default fake;\n",
    ] {
        let main = "import go from 'react';\n\nexport function start() {\n  go();\n}\n";
        let files = [("src/react.ts", exported), ("src/main.ts", main)];
        assert!(calls(&files).is_empty(), "{exported}: {:?}", calls(&files));
    }
}

/// Issue #232: the dots of a module's name are part of it.
#[test]
fn a_dotted_module_is_not_its_undotted_sibling() {
    let files = [
        (
            "src/user.service.ts",
            "class UserService {}\n\nexport default UserService;\n",
        ),
        ("src/user.ts", "class User {}\n\nexport default User;\n"),
        (
            "src/main.ts",
            "import UserService from './user.service';\nimport Account from './user.js';\n\nexport function create() {\n  return new UserService();\n}\n\nexport function open() {\n  return new Account();\n}\n",
        ),
    ];
    assert_eq!(calls(&files), ["create -> UserService", "open -> User"]);
}

/// Issues #222, #231: class fields, generators and `#private` members are
/// entities of their own in JavaScript and TypeScript, the callers of what
/// they call, and callees themselves.
#[test]
fn fields_generators_and_private_members_are_callers() {
    let source = "export function step() {}\n\nexport function* walk() {\n  yield step();\n}\n\n\
        export class Queue {\n  count = 0;\n  onTick = () => step();\n  #hidden = 1;\n\n  \
        #sync() {\n    step();\n  }\n\n  *each() {\n    yield step();\n  }\n\n  \
        run() {\n    this.#sync();\n    this.onTick();\n    return this.#hidden + this.count;\n  }\n}\n\n\
        export function outer() {\n  function* inner() {\n    step();\n  }\n  return inner();\n}\n";
    for file in ["src/queue.js", "src/queue.ts"] {
        assert_eq!(
            calls(&[(file, source)]),
            [
                "#sync -> step",
                "each -> step",
                "inner -> step",
                "onTick -> step",
                "outer -> inner",
                "outer -> step",
                "run -> Queue.#sync",
                "run -> Queue.onTick",
                "walk -> step",
            ],
            "{file}"
        );
        assert_eq!(
            edges_of_repo(&[(file, source)], &RelationshipType::References),
            ["run -> Queue.#hidden", "run -> Queue.count"],
            "{file}"
        );
    }
}

/// Issue #222: a class field holding a module binds no name of the file.
#[test]
fn a_field_holding_a_module_is_no_import() {
    let files = [
        (
            "src/client.js",
            "function client() {}\n\nmodule.exports = client;\n",
        ),
        (
            "src/app.js",
            "class App {\n  client = require('./client');\n}\n\nfunction other() {\n  client();\n}\n",
        ),
    ];
    assert!(!calls(&files).contains(&"other -> client".to_string()));
}

/// What a module exports may be one of several values, as a polyfill is.
#[test]
fn an_export_chosen_among_values_is_the_function_written_there() {
    let caller = "var call = require('./call');\n\nfunction start() {\n  call();\n}\n";
    for (exported, expected) in [
        (
            "module.exports = BOUND ? call : function () {};\n",
            "start -> default",
        ),
        (
            "module.exports = Function.call || function run() {};\n",
            "start -> run",
        ),
        (
            "module.exports = (own && (() => 1)) || other;\n",
            "start -> default",
        ),
    ] {
        let module = format!("var call = own;\n{exported}");
        let files = [("src/call.js", module.as_str()), ("src/main.js", caller)];
        assert_eq!(calls(&files), [expected], "{exported}");
    }
}

/// Issue #161: a decorator is a function, whatever it is on.
#[test]
fn a_decorator_is_a_reference_of_what_it_is_on() {
    let decorator = "export function Transactional(target: any, key: string) {}\nexport class Store {}\nexport const TOKEN = 1;\n";
    let service = "import { Transactional, Store, TOKEN } from './tx';\n\nexport class Orders {\n  @Transactional\n  save() {}\n\n  @Transactional(Store, TOKEN)\n  load() {}\n\n  close() {}\n}\n";
    let files = [("src/tx.ts", decorator), ("src/orders.ts", service)];
    let mut references = edges_of_repo(&files, &RelationshipType::References);
    references.retain(|edge| {
        edge.starts_with("load ") || edge.starts_with("save ") || edge.starts_with("close ")
    });
    assert_eq!(
        references,
        [
            "load -> Store",
            "load -> TOKEN",
            "load -> Transactional",
            "save -> Transactional",
        ]
    );
}

/// The names a value is destructured into are constants of the module, called
/// by others, and none when the value is another module.
#[test]
fn a_destructured_name_is_a_constant() {
    let context = "import { create } from './create';\nexport const { use: useLanguage, provider: Provider = 1, ...rest } = create(() => init());\nconst [store, setStore] = create();\nfunction init() {}\nexport function clear() { setStore(); }\nfunction inner() { const { local } = create(); local(); }\n";
    let page = "import { useLanguage, clear } from './context';\nconst { create } = require('./create');\nexport function page() { useLanguage(); create(); clear(); }\n";
    for extension in ["js", "ts"] {
        let paths = ["create", "context", "page"].map(|name| format!("src/{name}.{extension}"));
        let [create, context_path, page_path] = &paths;
        let files = [
            (create.as_str(), "export function create() {}\n"),
            (context_path.as_str(), context),
            (page_path.as_str(), page),
        ];
        assert_eq!(
            calls(&files),
            [
                "clear -> setStore",
                "inner -> create",
                "page -> clear",
                "page -> create",
                "page -> useLanguage",
                "store -> create",
                "useLanguage -> create",
                "useLanguage -> init",
            ],
            "{extension}"
        );
    }
}

/// `await load<User>(id)` is read by the grammar as `(await load)<User>(id)`.
#[test]
fn an_awaited_call_may_have_type_arguments() {
    let files = [
        (
            "src/api.ts",
            "export class Api {\n  async get<T>(): Promise<T> {}\n}\nexport class User {\n  save() {}\n}\nexport async function load<T>(id: string) {}\n",
        ),
        (
            "src/app.ts",
            "import { Api, User, load } from './api';\nasync function only<T>(): Promise<User> {}\nexport async function run(api: Api) {\n  await load<User>('1');\n  await api.get<User>();\n  const user = await only<User>();\n  user.save();\n}\n",
        ),
    ];
    assert_eq!(
        calls(&files),
        [
            "run -> Api.get",
            "run -> User.save",
            "run -> load",
            "run -> only"
        ]
    );
}

/// The calls of `tree` with the line of each entity, those of the functions
/// starting with `on` alone.
fn placed_calls(tree: &str) -> Vec<String> {
    let mut edges = placed_edges_of_tree(tree, &RelationshipType::Calls);
    edges.retain(|edge| edge.starts_with("on") || edge.starts_with("Page.on"));
    edges
}

/// A call on what a function returns is one of the method of that object the
/// function declares, whatever others declare one of its name.
#[test]
fn a_function_returns_an_object_with_methods() {
    let tree = r#"
=== src/create.js
export function create() {}
=== src/clock.js
export function makeClock(start = 0) {
  const inner = { rewind() {} };
  function rewind(ms) {}
  function stop() {}
  return { advance(ms) { inner.rewind(); }, rewind, stop() { stop(); } };
}
export function makeTimer() {
  return { advance() {} };
}
export const useCopy = () => {
  const copy = (text) => {};
  return { copy };
};
const build = () => useCopy();
export function wrap() { return build(); }
export class Other { advance() {} rewind() {} copy() {} }
=== src/context.js
import { create } from './create';
export const { use: useLanguage } = create({
  init() { return { translate(key) {} }; },
});
=== src/page.js
import * as clocks from './clock';
import { makeClock, makeTimer, useCopy, wrap } from './clock';
import { useLanguage } from './context';
const { copy } = useCopy();
const clock = makeClock(), timer = makeTimer(), language = useLanguage();
const shared = clocks.makeClock();
function missing() {}
class Page {
  clock = makeClock();
  onField() { this.clock.advance(1); }
}
function onClock() { clock.advance(1); clock.rewind(1); clock.absent(); }
function onStop() { clock.stop(); }
function onTimer() { timer.advance(); }
function onModule() { shared.advance(1); }
function onContext() { language.translate('a'); }
function onConstant() { copy('a'); }
async function onPart() {
  const { copy: write, missing, other = 1 } = await useCopy();
  write('a');
  missing('a');
  other('a');
}
function onResult() { makeTimer().advance(); }
function onWrapped() { const copy = wrap(); copy.copy('a'); }
"#;
    assert_eq!(
        placed_calls(tree),
        [
            "Page.onField:10 -> advance:5",
            "onClock:12 -> advance:5",
            "onClock:12 -> rewind:3",
            "onConstant:17 -> copy:4",
            "onContext:16 -> translate:3",
            "onModule:15 -> advance:5",
            "onPart:18 -> copy:11",
            "onPart:18 -> useCopy:10",
            "onResult:24 -> advance:8",
            "onResult:24 -> makeTimer:7",
            "onStop:13 -> stop:5",
            "onTimer:14 -> advance:8",
            "onWrapped:25 -> copy:11",
            "onWrapped:25 -> wrap:15",
        ]
    );
}

/// `ReturnType<typeof makeClock>` is what the function returns.
#[test]
fn the_type_a_function_returns_is_that_of_a_value() {
    let tree = r#"
=== src/clock.ts
export function makeClock() {
  return { advance(ms: number) {} };
}
export class Other {
  advance() {}
}
=== src/page.ts
import { makeClock } from './clock';
type Clock = ReturnType<typeof makeClock>;
let clock: Awaited<ReturnType<typeof makeClock>>;
function onVariable() { clock.advance(1); }
function onParameter(clock: ReturnType<typeof makeClock>) { clock.advance(1); }
function onAlias(other: Clock) { other.advance(1); }
"#;
    assert_eq!(
        placed_calls(tree),
        [
            "onAlias:6 -> advance:2",
            "onParameter:5 -> advance:2",
            "onVariable:4 -> advance:2",
        ]
    );
}

/// A member passed as an argument is a method when its value is known to have
/// it, and a field of any object otherwise.
#[test]
fn a_member_passed_as_an_argument_is_told_by_its_value() {
    let tree = r#"
=== src/auth.js
export class Auth { handler() {} layout() {} }
export function check() {}
export const auth = new Auth();
=== src/page.js
import * as rules from './auth';
import { Auth, auth } from './auth';
function onKnown(app, options) {
  const own = new Auth();
  app.use(own.handler, rules.check);
  app.use(options.layout);
}
app.use(auth.handler);
app.use(options.layout);
"#;
    let mut edges = placed_edges_of_tree(tree, &RelationshipType::Calls);
    edges.retain(|edge| edge.starts_with("on") || edge.starts_with("<module>"));
    assert_eq!(
        edges,
        [
            "<module>:1 -> Auth.handler:1",
            "onKnown:3 -> Auth.handler:1",
            "onKnown:3 -> Auth:1",
            "onKnown:3 -> check:2",
        ]
    );
}

/// The methods of an object are those written in it, whatever others of the
/// file or of the repository bear their names.
#[test]
fn an_object_has_the_methods_written_in_it() {
    let tree = r#"
=== src/store.ts
function share() {}
function halt() {}
export const Persist = {
  open() {},
  share,
  stop: halt,
  net: { send() {} },
};
export const Memory = Object.freeze({ open() {}, stop() {} } as const);
export class Api { open() {} stop() {} send() {} }
function onOwn() {
  Persist.open();
  Persist.share();
  Persist.stop();
  Persist.net.send();
  Memory.open();
  Memory.stop();
}
function onLocal() {
  const local = { open() {}, stop() {} };
  local.open();
  local.missing();
}
class Page {
  store = { open() {}, stop() {} };
  onField() { this.store.stop(); }
}
=== src/page.ts
import { Memory, Persist } from './store';
function onImported() {
  Persist.open();
  Persist.share();
  Persist.net.send();
  Memory.stop();
}
"#;
    assert_eq!(
        placed_calls(tree),
        [
            "Page.onField:26 -> Page.store.stop:25",
            "onImported:2 -> open:4",
            "onImported:2 -> send:7",
            "onImported:2 -> share:1",
            "onImported:2 -> stop:9",
            "onLocal:19 -> open:20",
            "onOwn:11 -> halt:2",
            "onOwn:11 -> open:4",
            "onOwn:11 -> open:9",
            "onOwn:11 -> send:7",
            "onOwn:11 -> share:1",
            "onOwn:11 -> stop:9",
        ]
    );
}

/// The members of an object that are something else under another name, or of
/// another module, in the file and in those importing it.
#[test]
fn a_member_of_an_object_is_the_function_it_names() {
    let tree = r#"
=== src/users.ts
export function findUser() {}
export default function dropUser() {}
=== src/api.ts
import axios, { get } from 'axios';
import { findUser } from './users';
import dropUser from './users';
function halt() {}
export const api = { stop: halt, find: findUser, findUser, drop: dropUser, get, send: get };
export function useForm() {
  const onSubmit = () => {};
  function reset() {}
  if (api) { return { submit: onSubmit, clear: reset }; }
  return { submit: () => {}, clear: () => { return { find: halt }; } };
}
export const useMenu = () => ({ stop: halt } as const);
=== src/other.ts
export class Other { stop() {} find() {} drop() {} send() {} submit() {} clear() {} get() {} }
=== src/page.ts
import { api, useForm, useMenu } from './api';
function onObject() { api.stop(); api.find(); api.findUser(); }
function onDefault() { api.drop(); }
function onLibrary() { api.get(); api.send(); }
function onResult() { const form = useForm(); form.submit(); form.find; }
function onPart() { const { clear } = useForm(); clear(); }
function onArrow() { useMenu().stop(); }
"#;
    let calls = placed_calls(tree).into_iter();
    let calls = calls.filter(|call| call.starts_with("on") && !call.contains("-> use"));
    assert_eq!(
        calls.collect::<Vec<_>>(),
        [
            "onArrow:7 -> halt:4",
            "onDefault:3 -> dropUser:2",
            "onObject:2 -> findUser:1",
            "onObject:2 -> halt:4",
            "onPart:6 -> reset:8",
            "onResult:5 -> onSubmit:7",
        ]
    );
}

/// Issue #236: the functions an object holds, whatever way they are written,
/// and those a prototype is given, are entities that calls reach.
#[test]
fn the_functions_of_an_object_are_entities() {
    let tree = r#"
=== src/nav.js
export const nav = { back: () => { go(); }, next: function () { go(); }, up() { go(); } };
export const at = { now: go(), then: { late: () => go() } };
function go() {}
function Pump() { this.stop(); }
Pump.prototype.start = function () { go(); this.stop(); };
Pump.prototype.stop = () => {};
function Fan() {}
Fan.prototype.start = function () {};
export function run() { nav.back(); nav.next(); new Pump().start(); }
export function each(list) { list.map({ inline: () => go() }); }
export function make() { return { open: () => go(), inner: { shut: async () => {} } }; }
export function use() { make().open(); }
"#;
    assert_eq!(
        edges_of_tree(tree, &RelationshipType::Calls),
        [
            "Pump -> Pump.stop",
            "Pump.start -> Pump.stop",
            "Pump.start -> go",
            "at -> go",
            "back -> go",
            "each -> go",
            "late -> go",
            "make -> go",
            "next -> go",
            "open -> go",
            "run -> Pump",
            "run -> Pump.start",
            "run -> back",
            "run -> next",
            "up -> go",
            "use -> make",
            "use -> open",
        ]
    );
}

/// Issue #236: what a class field, a JSX attribute or a declaration file gives.
#[test]
fn a_function_is_found_by_what_uses_it() {
    let tree = r#"
=== src/view.tsx
import { auth } from './auth';
function onSave() {}
function open() {}
const label = 'x';
export function View({ title }) {
  return <button onClick={onSave} title={title} name={label} onBlur={auth.leave}>x</button>;
}
class Page {
  store = { open() { this.shut(); }, shut: () => {} };
  open() {}
  run() { this.open(); this.store.open(); boot(); }
  deps() { return { run: () => this.run(), open() {} }; }
}
declare function boot(): void;
function over(a: string): void;
function over(a: any) {}
=== src/auth.ts
export const auth = { leave() {} };
"#;
    assert_eq!(
        edges_of_tree(tree, &RelationshipType::Calls),
        [
            "Page.deps -> Page.run",
            "Page.deps.run -> Page.run",
            "Page.run -> Page.open",
            "Page.run -> Page.store.open",
            "Page.run -> boot",
            "Page.store.open -> Page.store.shut",
            "View -> leave",
            "View -> onSave",
        ]
    );
    let parsed = parse_repo(&files_of_tree(tree));
    let declared = parsed.iter().filter(|entity| entity.name == "over");
    assert_eq!(declared.count(), 1);
}

/// A function of an object written for one place, a mock, is that of no value
/// of a file that does not import it (issue #236). A method of a class is.
#[test]
fn a_mock_is_of_the_files_importing_it() {
    let tree = "
=== mock.js
export const mock = { probe: () => {}, connect() {} };
=== pool.js
export class Pool { drain() {} }
=== app.js
export function run(client) { client.probe(); client.connect(); client.drain(); }
=== app.test.js
import { mock } from './mock';
export function check(client) { client.probe(); mock.connect(); }
";
    assert_eq!(
        edges_of_tree(tree, &RelationshipType::Calls),
        ["check -> connect", "check -> probe", "run -> Pool.drain"]
    );
}
