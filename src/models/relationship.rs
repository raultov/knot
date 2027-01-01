use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// Represents a reference to another entity within source code.
///
/// This enum captures different types of code dependencies:
/// - **Call**: method or function invocation (e.g., `obj.method()`, `new MyClass()`)
/// - **Extends**: class inheritance (e.g., `class Child extends Parent { }`)
/// - **Implements**: interface implementation (e.g., `class Impl implements IFace { }`)
/// - **TypeReference**: type annotation/usage (e.g., `prop: SomeType`, `returns: ReturnType`)
///
/// All reference types include the target name and a line number for source location.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum ReferenceIntent {
    /// A method, function, or constructor call.
    /// Examples: `this.method()`, `obj.func()`, `new MyClass()`
    Call {
        /// The method/function/class name being called.
        method: String,
        /// The receiver object/class (if any).
        receiver: Option<String>,
        /// Line number where this call occurs.
        line: usize,
        /// Number of arguments in the call (if known).
        /// Used for disambiguating overloaded methods.
        arg_count: Option<usize>,
    },
    /// A member read or written through a receiver without being called.
    /// Examples: `this.items.length`, `this.loading = false`
    /// It resolves like a call on that receiver, but becomes a CALLS edge
    /// only when the member is callable (a getter); a field access is a
    /// REFERENCES edge (issue #49).
    MemberAccess {
        /// The member name being read or written.
        member: String,
        /// The receiver object (`this`).
        receiver: String,
        /// Line number where the access occurs.
        line: usize,
    },
    /// A class or interface is extended (inheritance).
    /// Example: `class Child extends Parent { }`
    Extends {
        /// The parent class or interface name.
        parent: String,
        /// Line number where extends clause appears.
        line: usize,
    },
    /// An interface is implemented.
    /// Example: `class Impl implements IFace { }`
    Implements {
        /// The interface name being implemented.
        interface: String,
        /// Line number where implements clause appears.
        line: usize,
    },
    /// A type is referenced in an annotation or signature.
    /// Examples: `prop: SomeType`, `returns: ReturnType`, `param: ArgType`
    TypeReference {
        /// The referenced type name; in Rust its path, written as that of
        /// [`ReferenceIntent::RustPathCall`], and for a `using static` of C#
        /// what [`super::ImportScope::static_usings`] holds.
        type_name: String,
        /// Line number where the reference appears.
        line: usize,
    },
    /// C#: a name alone in a pattern, that of a type or of a constant. Which one
    /// it is depends on what other files declare (issue #307).
    /// Examples: `case Limit:`, `x is not Limit`, `x is Limit`
    PatternReference {
        /// The name.
        name: String,
        /// Whether a type of that name comes before any constant, as in
        /// `x is Limit`. In any other pattern, the nearest of them is meant.
        is_type_first: bool,
        /// Line number where the reference appears.
        line: usize,
    },
    /// A class, function, or value is used as an argument in a keyword argument.
    /// Examples: `parser.add_argument(..., action=EnumAction)`, `callback=my_handler`
    /// This distinguishes from TypeReference (imports) to enable tracking
    /// "class/function passed as parameter" patterns.
    ValueReference {
        /// The value name being referenced (class, function, or variable).
        value_name: String,
        /// Line number where the reference appears.
        line: usize,
    },
    /// JavaScript references an HTML element by ID.
    /// Example: `document.getElementById('app')`, `querySelector('#main')`
    DomElementReference {
        /// The HTML element ID being referenced (without the `#` prefix).
        element_id: String,
        /// Line number where this reference occurs.
        line: usize,
    },
    /// JavaScript uses or manipulates a CSS class.
    /// Examples: `element.classList.add('active')`, `element.className = 'new-class'`
    CssClassUsage {
        /// The CSS class name being used (without the `.` prefix).
        class_name: String,
        /// Line number where this usage occurs.
        line: usize,
    },
    /// HTML imports a JavaScript file.
    /// Example: `<script src="main.js"></script>`
    HtmlFileImport {
        /// The imported file path (relative or absolute).
        file_path: String,
        /// Line number where this import occurs.
        line: usize,
    },
    /// HTML imports a CSS stylesheet.
    /// Example: `<link rel="stylesheet" href="style.css">`
    CssFileImport {
        /// The imported CSS file path (relative or absolute).
        file_path: String,
        /// Line number where this import occurs.
        line: usize,
    },
    /// Rust macro invocation.
    /// Example: `println!("hello")`, `vec![1, 2, 3]`
    RustMacroCall {
        /// The path of the macro being invoked, written as that of
        /// [`ReferenceIntent::RustPathCall`]: `qa::?::println` for one of the
        /// language or of a crate brought in by `#[macro_use]`.
        macro_name: String,
        /// Line number where this macro invocation occurs.
        line: usize,
    },
    /// Rust: a function called by its name or by a path, whose file tells
    /// where it comes from.
    /// Examples: `helper()` with `use crate::util::helper;`,
    /// `coreb::util::parse::<u8>()`
    /// A path starting with no crate of the index never binds by the
    /// function's name alone (`serde_yaml::from_str::<T>()`, issue #202).
    RustPathCall {
        /// The FQN of the function, or those it may have separated by `|`,
        /// the likeliest first. In `qa::prelude::*::helper`, a glob import
        /// may bring `helper` from `qa::prelude`; in `qa::?::Vec` nothing
        /// tells where `Vec`, used in the crate `qa`, comes from.
        path: String,
        /// Line number where this call occurs.
        line: usize,
    },
    /// Rust: a method called on a value whose type its file tells, or a
    /// function called on a type.
    /// Examples: `pcm.len()` with `pcm: &Pcm`, `self.save()`, `Pcm::new()`
    /// The type decides the target, never the method's name alone nor the
    /// name of the variable (issue #206).
    RustTypedCall {
        /// The method name being called.
        method: String,
        /// The paths of the types written, references and smart pointers
        /// aside, each as that of [`ReferenceIntent::RustPathCall`]: the type
        /// itself, the bounds of a type parameter, of `impl Trait` or of `dyn
        /// Trait`, the type then the trait of `<Disk as Store>::open()`.
        /// Empty for a type without a name (`(u8, u8)`, `T` without bounds).
        receiver_types: Vec<String>,
        /// Line number where this call occurs.
        line: usize,
    },
    /// VCL subroutine call.
    /// Example: `call pipe_if_local;`
    VclSubCall {
        /// The subroutine name being called.
        sub_name: String,
        /// Line number where this call occurs.
        line: usize,
    },
    /// VCL backend reference (set req.backend_hint, beresp.backend etc.)
    /// Example: `set req.backend_hint = b;`
    VclBackendRef {
        /// The backend name being referenced.
        backend_name: String,
        /// Line number where this reference occurs.
        line: usize,
    },
    /// VCL probe reference (.probe = myprobe;).
    VclProbeRef {
        /// The probe name being referenced.
        probe_name: String,
        /// Line number where this reference occurs.
        line: usize,
    },
    /// VCL ACL reference (client.ip ~ aclname).
    VclAclRef {
        /// The ACL name being referenced.
        acl_name: String,
        /// Line number where this reference occurs.
        line: usize,
    },
    /// VCL file include.
    /// Example: `include "foo.vcl";`
    VclInclude {
        /// The include path string.
        path: String,
        /// Line number where this include occurs.
        line: usize,
    },
    /// VCL VMOD import.
    /// Example: `import std;`
    VclVmodImport {
        /// The module name being imported.
        module: String,
        /// The alias if using `import std as s;`.
        alias: Option<String>,
        /// Line number where this import occurs.
        line: usize,
    },
    /// VCL `unused` marker.
    /// Example: `unused b1;`
    VclUnusedRef {
        /// The name of the unused declaration.
        name: String,
        /// Line number where this unused declaration occurs.
        line: usize,
    },
    /// A function handed over as a value, which is not called there.
    /// Example: `handle` in `register(handle)`, `bus.Done += OnDone`
    PassedFunction {
        /// What a call of it there would be.
        call: Box<ReferenceIntent>,
    },
    /// An HTTP endpoint routes requests to its handler method.
    /// Example: `@GET @Path("/{id}") Response read(..)`
    RoutesTo {
        /// UUID of the handler method, known when the endpoint is extracted.
        handler: Uuid,
        /// Line number of the handler declaration.
        line: usize,
    },
}

impl ReferenceIntent {
    /// The line of the reference.
    pub fn line(&self) -> usize {
        match self {
            Self::Call { line, .. }
            | Self::MemberAccess { line, .. }
            | Self::Extends { line, .. }
            | Self::Implements { line, .. }
            | Self::TypeReference { line, .. }
            | Self::PatternReference { line, .. }
            | Self::ValueReference { line, .. }
            | Self::DomElementReference { line, .. }
            | Self::CssClassUsage { line, .. }
            | Self::HtmlFileImport { line, .. }
            | Self::CssFileImport { line, .. }
            | Self::RustMacroCall { line, .. }
            | Self::RustPathCall { line, .. }
            | Self::RustTypedCall { line, .. }
            | Self::VclSubCall { line, .. }
            | Self::VclBackendRef { line, .. }
            | Self::VclProbeRef { line, .. }
            | Self::VclAclRef { line, .. }
            | Self::VclInclude { line, .. }
            | Self::VclVmodImport { line, .. }
            | Self::VclUnusedRef { line, .. }
            | Self::RoutesTo { line, .. } => *line,
            Self::PassedFunction { call } => call.line(),
        }
    }
}

/// Represents a typed relationship edge in the dependency graph.
/// Created during the ingest stage after resolving reference intents to UUIDs.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Hash)]
pub enum RelationshipType {
    /// Method/function call or constructor invocation.
    Calls,
    /// Class inheritance (extends).
    Extends,
    /// Interface implementation (implements).
    Implements,
    /// Type annotation or usage in a signature/variable.
    References,
    /// JavaScript code references an HTML element by ID.
    ReferencesDOM,
    /// JavaScript code uses or manipulates a CSS class.
    UsesCSSClass,
    /// HTML file imports a JavaScript file via <script> tag.
    ImportsScript,
    /// HTML file imports a CSS stylesheet via <link> tag.
    ImportsStylesheet,
    /// Rust: Code invokes a macro
    MacroCalls,
    /// Rust: Parent-child containment (module contains function, impl contains method)
    Contains,
    /// Rust: Generic type parameter bound (e.g., `T: Clone`)
    GenericBound,
    /// Repository -> Repository dependency edge.
    DependsOn,
    /// Override-capable languages (Java/Kotlin/Groovy/C#): a method in a
    /// subtype overrides or implements
    /// the corresponding method declared in a supertype (interface or superclass).
    /// Edge direction: `subtype.method -[Overrides]-> supertype.method`.
    Overrides,
    /// VCL: subroutine or entity uses a backend.
    UsesBackend,
    /// VCL: entity uses a probe.
    UsesProbe,
    /// VCL: entity uses an ACL.
    UsesAcl,
    /// VCL: file includes another file.
    Includes,
    /// VCL: file imports a VMOD.
    ImportsVmod,
    /// VCL: `unused` declaration marks an entity as intentionally unreferenced.
    DeclaredUnused,
    /// HTTP endpoint -> the handler method serving it.
    /// Edge direction: `endpoint -[RoutesTo]-> handler`.
    RoutesTo,
}

impl std::fmt::Display for RelationshipType {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            RelationshipType::Calls => write!(f, "CALLS"),
            RelationshipType::Extends => write!(f, "EXTENDS"),
            RelationshipType::Implements => write!(f, "IMPLEMENTS"),
            RelationshipType::References => write!(f, "REFERENCES"),
            RelationshipType::ReferencesDOM => write!(f, "REFERENCES_DOM"),
            RelationshipType::UsesCSSClass => write!(f, "USES_CSS_CLASS"),
            RelationshipType::ImportsScript => write!(f, "IMPORTS_SCRIPT"),
            RelationshipType::ImportsStylesheet => write!(f, "IMPORTS_STYLESHEET"),
            RelationshipType::MacroCalls => write!(f, "MACRO_CALLS"),
            RelationshipType::Contains => write!(f, "CONTAINS"),
            RelationshipType::GenericBound => write!(f, "GENERIC_BOUND"),
            RelationshipType::DependsOn => write!(f, "DEPENDS_ON"),
            RelationshipType::Overrides => write!(f, "OVERRIDES"),
            RelationshipType::UsesBackend => write!(f, "USES_BACKEND"),
            RelationshipType::UsesProbe => write!(f, "USES_PROBE"),
            RelationshipType::UsesAcl => write!(f, "USES_ACL"),
            RelationshipType::Includes => write!(f, "INCLUDES"),
            RelationshipType::ImportsVmod => write!(f, "IMPORTS_VMOD"),
            RelationshipType::DeclaredUnused => write!(f, "DECLARED_UNUSED"),
            RelationshipType::RoutesTo => write!(f, "ROUTES_TO"),
        }
    }
}

/// The receiver of a call on an expression whose type its file does not tell
/// (`open().close()`).
pub const UNKNOWN_RECEIVER: &str = "()";

/// The receiver of a call on a value of a type of the language itself
/// (`"a,b".split(",")`, an array): no source file declares its methods.
pub const BUILTIN_RECEIVER: &str = "<builtin>";

/// The receiver of the creation of an object (`new Repo()`), followed by what
/// the name of its type is written after: `new Qa.Data` for
/// `new Qa.Data.Repo()`.
pub const CREATION_RECEIVER: &str = "new";

/// The receiver of the use of an attribute (`[Audited]`), followed by what its
/// name is written after.
pub const ATTRIBUTE_RECEIVER: &str = "[]";

/// What the receiver of a call a Python decorator makes starts with: `@router`
/// for `@router.get("/items")`. What decorates a function is often of a
/// package, so that a method is no target for its name alone.
pub const DECORATOR_RECEIVER: &str = "@";

/// What the receiver of a call made on `this` starts with in the class of an
/// object that has no name, followed by the types the object is made from:
/// `this<Thread>` for the `this.start()` of `new Thread() { … }`.
pub const OBJECT_RECEIVER: &str = "this<";

/// [`OBJECT_RECEIVER`] of a call made on nothing, which may also be one of a
/// member of a class around the object: `this?<Thread>`.
pub const IMPLICIT_OBJECT_RECEIVER: &str = "this?<";

/// The receiver of a call to a C++ function of the global scope: `::open()`.
pub const GLOBAL_RECEIVER: &str = "::";

/// The receiver of a C or C++ name written as that of a macro is (`LIMIT`):
/// nothing else is meant.
pub const MACRO_RECEIVER: &str = "#define";

/// What the receiver of a call of VCL starts with when its file tells what it
/// is: the FQN of a VMOD (`vcc:std`), or that of what the object is made from
/// (`vcc:directors::round_robin`).
pub const VMOD_RECEIVER: &str = "vcc:";

/// Legacy alias for backward compatibility (Call variant only).
/// New code should use [`ReferenceIntent`] directly.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CallIntent {
    /// The method name being called (e.g., `proxyManager`, `connect`).
    pub method: String,

    /// The receiver object/class (if any).
    /// Examples:
    /// - `None` for local calls like `proxyManager()` or `this.proxyManager()`
    /// - `Some("this")` for explicit this calls
    /// - `Some("ClassName")` for static calls like `AlternativeConnectorService.proxyManager()`
    /// - `Some("objectName")` for instance calls like `client.setProxy()`
    /// - the type of the object, when its file writes it: `Some("Client")`
    /// - [`UNKNOWN_RECEIVER`], [`BUILTIN_RECEIVER`], [`CREATION_RECEIVER`],
    ///   [`ATTRIBUTE_RECEIVER`], [`DECORATOR_RECEIVER`], [`OBJECT_RECEIVER`],
    ///   [`IMPLICIT_OBJECT_RECEIVER`], [`GLOBAL_RECEIVER`],
    ///   [`MACRO_RECEIVER`] and [`VMOD_RECEIVER`]
    pub receiver: Option<String>,

    /// 1-based line number where this call occurs.
    pub line: usize,

    /// Number of arguments in the call (if known).
    /// Used for disambiguating overloaded methods.
    pub arg_count: Option<usize>,
}

impl From<CallIntent> for ReferenceIntent {
    fn from(call: CallIntent) -> Self {
        ReferenceIntent::Call {
            method: call.method,
            receiver: call.receiver,
            line: call.line,
            arg_count: call.arg_count,
        }
    }
}
