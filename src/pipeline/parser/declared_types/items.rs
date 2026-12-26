//! The items of a container, as a file writes them: `Logger` for `Logger[]`,
//! `List<Logger>` or `Map<String, Logger>`.
//!
//! What holds the items of `all` is known by a name of its own, `all[]`: the
//! tables tell its type as that of any other name.

use std::ops::Range;

use tree_sitter::Node;

use super::table::{Expression, Told};
use super::{Collector, Shape, shape_of};
use crate::pipeline::parser::utils::node_text;

/// What follows the name of a container in that of its items.
pub(crate) const ITEMS: &str = "[]";

/// The types holding values of the type they are given, by their simple name.
const CONTAINERS: [&str; 118] = [
    "Array",
    "ArrayDeque",
    "ArrayList",
    "AsyncGenerator",
    "AsyncIterable",
    "AsyncIterator",
    "AtomicReference",
    "BehaviorSubject",
    "BlockingQueue",
    "Collection",
    "CompletableFuture",
    "CompletionStage",
    "ComputedRef",
    "ConcurrentBag",
    "ConcurrentDictionary",
    "ConcurrentHashMap",
    "ConcurrentLinkedQueue",
    "ConcurrentMap",
    "ConcurrentQueue",
    "CopyOnWriteArrayList",
    "DefaultDict",
    "Deque",
    "Dict",
    "Dictionary",
    "EnumMap",
    "EnumSet",
    "Flow",
    "Flux",
    "Future",
    "Generator",
    "HashMap",
    "HashSet",
    "IAsyncEnumerable",
    "ICollection",
    "IDictionary",
    "IEnumerable",
    "IEnumerator",
    "IList",
    "IQueryable",
    "IReadOnlyCollection",
    "IReadOnlyDictionary",
    "IReadOnlyList",
    "ISet",
    "ImmutableArray",
    "ImmutableList",
    "ImmutableMap",
    "ImmutableSet",
    "Iterable",
    "IterableIterator",
    "Iterator",
    "Lazy",
    "LinkedBlockingQueue",
    "LinkedHashMap",
    "LinkedHashSet",
    "LinkedList",
    "List",
    "ListIterator",
    "Map",
    "Mapping",
    "Mono",
    "MutableCollection",
    "MutableList",
    "MutableMap",
    "MutableMapping",
    "MutableRefObject",
    "MutableSequence",
    "MutableSet",
    "MutableStateFlow",
    "NavigableMap",
    "NavigableSet",
    "Nullable",
    "ObjectProvider",
    "Observable",
    "ObservableCollection",
    "Optional",
    "OrderedDict",
    "PriorityQueue",
    "Provider",
    "Queue",
    "ReadOnlySpan",
    "ReadonlyArray",
    "ReadonlyMap",
    "ReadonlySet",
    "Record",
    "Ref",
    "RefObject",
    "Sequence",
    "Set",
    "ShallowRef",
    "Signal",
    "SoftReference",
    "SortedDictionary",
    "SortedMap",
    "SortedSet",
    "Span",
    "Stack",
    "StateFlow",
    "Stream",
    "Supplier",
    "ThreadLocal",
    "TreeMap",
    "TreeSet",
    "Tuple",
    "Vector",
    "WeakMap",
    "WeakReference",
    "array",
    "defaultdict",
    "deque",
    "dict",
    "frozenset",
    "list",
    "map",
    "set",
    "span",
    "tuple",
    "unordered_map",
    "vector",
];

/// The members of a container, or of a stream of its items, giving one with
/// the same items.
const SAME_ITEMS: [&str; 46] = [
    "AsEnumerable",
    "Concat",
    "Distinct",
    "OrderBy",
    "OrderByDescending",
    "Reverse",
    "Skip",
    "Take",
    "ToArray",
    "ToList",
    "Values",
    "Where",
    "asSequence",
    "collectList",
    "concat",
    "distinct",
    "drop",
    "filter",
    "filterNotNull",
    "findAny",
    "findFirst",
    "iterator",
    "limit",
    "onEach",
    "orEmpty",
    "parallelStream",
    "peek",
    "reversed",
    "shuffled",
    "skip",
    "slice",
    "sort",
    "sorted",
    "sortedBy",
    "sortedByDescending",
    "sortedWith",
    "stream",
    "take",
    "takeLast",
    "toArray",
    "toList",
    "toMutableList",
    "toReversed",
    "toSet",
    "toSorted",
    "values",
];

/// Those giving one of its items: its value, for a holder of only one.
const ONE_ITEM: [&str; 53] = [
    "Current",
    "Dequeue",
    "ElementAt",
    "First",
    "FirstOrDefault",
    "Last",
    "LastOrDefault",
    "Peek",
    "Pop",
    "Result",
    "Single",
    "SingleOrDefault",
    "Value",
    "at",
    "back",
    "block",
    "current",
    "element",
    "elementAt",
    "find",
    "findLast",
    "first",
    "firstOrNull",
    "front",
    "get",
    "getAndSet",
    "getFirst",
    "getIfAvailable",
    "getIfUnique",
    "getLast",
    "getObject",
    "getOrDefault",
    "getOrElse",
    "getOrNull",
    "getValue",
    "join",
    "last",
    "lastOrNull",
    "next",
    "orElse",
    "orElseGet",
    "orElseThrow",
    "poll",
    "pollFirst",
    "pop",
    "popleft",
    "random",
    "remove",
    "shift",
    "single",
    "singleOrNull",
    "top",
    "value",
];

/// The functions calling the one they are given with the items of the value
/// they are called on, one at a time.
const ITERATING: [&str; 57] = [
    "All",
    "Any",
    "Count",
    "Find",
    "First",
    "FirstOrDefault",
    "ForEach",
    "GroupBy",
    "Last",
    "OrderBy",
    "OrderByDescending",
    "Select",
    "SelectMany",
    "Single",
    "SingleOrDefault",
    "Sum",
    "ToDictionary",
    "Where",
    "all",
    "allMatch",
    "any",
    "anyMatch",
    "associateBy",
    "associateWith",
    "count",
    "distinctBy",
    "doOnNext",
    "every",
    "filter",
    "filterNot",
    "find",
    "findIndex",
    "findLast",
    "first",
    "firstOrNull",
    "flatMap",
    "forEach",
    "groupBy",
    "ifPresent",
    "last",
    "lastOrNull",
    "map",
    "mapNotNull",
    "mapToInt",
    "mapToLong",
    "mapToObj",
    "maxByOrNull",
    "minByOrNull",
    "none",
    "noneMatch",
    "onEach",
    "partition",
    "peek",
    "removeIf",
    "some",
    "sortedBy",
    "sumOf",
];

/// The functions of Kotlin calling the one they are given with the value they
/// are called on.
const WITH_ITSELF: [&str; 4] = ["also", "let", "takeIf", "takeUnless"];

/// Which type argument of the container `name` is the type of its items, for
/// one there are `count` of. `None` for another type.
pub(super) fn item_argument(name: &str, count: usize) -> Option<usize> {
    let simple = name.rsplit(['.', ':']).next().unwrap_or(name);
    if CONTAINERS.binary_search(&simple).is_err() {
        return None;
    }
    // Its keys are of the first type.
    let has_keys = ["Map", "map", "ict", "ictionary", "Mapping", "Record"]
        .iter()
        .any(|end| simple.ends_with(end));
    let argument = usize::from(has_keys && count > 1);
    // The items of a pair are of two types.
    let is_pair = matches!(simple, "Tuple" | "tuple") && count > 1;
    (argument < count && !is_pair).then_some(argument)
}

/// The type argument, of the list `arguments`, that is the type of the items
/// of the container `name`.
pub(super) fn item_among<'t>(name: &str, arguments: Node<'t>) -> Option<Node<'t>> {
    let argument = item_argument(name, arguments.named_child_count())?;
    let mut cursor = arguments.walk();
    arguments.named_children(&mut cursor).nth(argument)
}

/// What a member read from a container gives of its items.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Gives {
    One,
    Same,
}

/// What the member `read` (`first()`, `value`) of a container gives.
pub(crate) fn given_by(read: &str) -> Option<Gives> {
    if read == ITEMS {
        return Some(Gives::One);
    }
    let name = read.strip_suffix("()").unwrap_or(read);
    if ONE_ITEM.binary_search(&name).is_ok() {
        Some(Gives::One)
    } else if SAME_ITEMS.binary_search(&name).is_ok() {
        Some(Gives::Same)
    } else {
        None
    }
}

/// The name of a container and what follows it in that of its items.
pub(super) fn split_items(name: &str) -> (&str, &str) {
    name.split_at(name.find(ITEMS).unwrap_or(name.len()))
}

impl Collector<'_> {
    /// The type `type_node` writes, with that of the items it holds:
    /// `List[]Repo`.
    pub(super) fn type_with_items(&self, type_node: Node<'_>) -> Option<String> {
        let mut written = self.type_name(type_node)?;
        let mut container = type_node;
        while let Some(item) = (self.types.dialect.item)(container, self.source) {
            let Some(name) = self.type_name(item) else {
                break;
            };
            written = format!("{written}{ITEMS}{name}");
            container = item;
        }
        Some(written)
    }

    /// An array of values of the type `type_node` writes.
    pub(super) fn array_of(&self, type_node: Option<Node<'_>>) -> Told {
        let item = type_node.and_then(|type_node| self.type_with_items(type_node));
        let item = item.map_or(String::new(), |item| format!("{ITEMS}{item}"));
        Told::Written(format!("{}{item}", super::CONTAINER))
    }

    /// What an item of the value `container` is.
    pub(super) fn item_of(&self, container: Option<Node<'_>>) -> Told {
        let read = container.and_then(|container| self.read_from(container));
        read.map_or(Told::Unknown, |mut read| {
            read.path.insert(0, ITEMS.to_string());
            Told::Made(read)
        })
    }

    /// The expression `value` is, unless nothing tells what it is read from.
    pub(super) fn read_from(&self, value: Node<'_>) -> Option<Expression> {
        let (root, path, at) = self.types.path_to(value, self.source);
        root.is_told().then_some(Expression { root, path, at })
    }

    /// What the function `function`, an argument of a call, is called with:
    /// an item of the value the call is made on (`all.forEach((it) => …)`), or
    /// that value (`repo.let { … }`).
    pub(super) fn given_to(&self, function: Node<'_>) -> Told {
        let mut argument = function;
        let call = loop {
            let Some(parent) = argument.parent() else {
                return Told::Unknown;
            };
            match parent.kind() {
                "arguments" | "argument_list" | "value_arguments" | "argument"
                | "value_argument" | "annotated_lambda" => {
                    let is_first = parent.named_child(0) == Some(argument)
                        || parent.kind() == "annotated_lambda";
                    if !is_first {
                        return Told::Unknown;
                    }
                    argument = parent;
                }
                _ => break parent,
            }
        };
        let Shape::Call(Some(object), name) = shape_of(self.types.dialect, call, self.source)
        else {
            return Told::Unknown;
        };
        let name = node_text(name, self.source);
        if ITERATING.binary_search(&name.as_str()).is_ok() {
            self.item_of(Some(object))
        } else if WITH_ITSELF.contains(&name.as_str()) {
            self.shown(object)
        } else {
            Told::Unknown
        }
    }

    /// The only parameter of a function given to a call, `name` or the `it` of
    /// Kotlin, visible in `scope`.
    pub(super) fn given_parameter(&mut self, name: String, told: Told, scope: &Range<usize>) {
        self.types.add_variable(name, told, scope);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_names_are_sorted() {
        assert!(CONTAINERS.is_sorted());
        assert!(SAME_ITEMS.is_sorted());
        assert!(ONE_ITEM.is_sorted());
        assert!(ITERATING.is_sorted());
    }

    #[test]
    fn an_argument_is_the_type_of_the_items() {
        for (name, count, expected) in [
            ("List", 1, Some(0)),
            ("java.util.Map", 2, Some(1)),
            ("std::unordered_map", 3, Some(1)),
            ("Dictionary", 2, Some(1)),
            ("Generator", 3, Some(0)),
            ("tuple", 2, None),
            ("List", 0, None),
            ("Repo", 1, None),
        ] {
            assert_eq!(item_argument(name, count), expected, "{name}");
        }
    }
}
