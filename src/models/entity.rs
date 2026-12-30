use std::sync::Arc;

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::{ImportScope, ReferenceIntent, RelationshipType, RustFileFacts};

/// Namespace UUID for knot entity generation.
/// All entity UUIDs are derived from this namespace using UUID v5.
/// This ensures deterministic, reproducible UUIDs across indexing runs.
pub const NAMESPACE_KNOT: Uuid = Uuid::from_bytes([
    0x6b, 0x6e, 0x6f, 0x74, 0x2d, 0x69, 0x6e, 0x64, 0x65, 0x78, 0x65, 0x72, 0x2d, 0x76, 0x35, 0x00,
]);

/// Namespace of the entity UUIDs whose identity is length-prefixed (see
/// [`EntityIdentity`]), apart from [`NAMESPACE_KNOT`] so that no text of one
/// form can give the UUID of a text of the other.
const NAMESPACE_KNOT_DELIMITED: Uuid = Uuid::from_bytes([
    0x6b, 0x6e, 0x6f, 0x74, 0x2d, 0x69, 0x6e, 0x64, 0x65, 0x78, 0x65, 0x72, 0x2d, 0x76, 0x35, 0x01,
]);

/// The text an entity's UUID is derived from, and its namespace.
///
/// `{repo_name}:{file_path}:{fqn}:{start_line}` tells entities apart only
/// while neither the repository name nor the file path holds a `:`:
/// repository `a` with file `x:f.c` and repository `a:x` with file `f.c` gave
/// the same text, so indexing one took over, and its `--clean` deleted, the
/// other's entities (issue #133). Such an entity has each part
/// length-prefixed instead, under its own namespace. Every other entity keeps
/// the UUID it always had, so the existing indexes stay valid.
pub(crate) struct EntityIdentity {
    namespace: Uuid,
    text: String,
}

impl EntityIdentity {
    pub(crate) fn new(repo_name: &str, file_path: &str, fqn: &str, start_line: usize) -> Self {
        if !repo_name.contains(':') && !file_path.contains(':') {
            return Self {
                namespace: NAMESPACE_KNOT,
                text: format!("{repo_name}:{file_path}:{fqn}:{start_line}"),
            };
        }
        let line = start_line.to_string();
        let text = [repo_name, file_path, fqn, &line]
            .iter()
            .map(|part| format!("{}:{part}", part.len()))
            .collect();
        Self {
            namespace: NAMESPACE_KNOT_DELIMITED,
            text,
        }
    }

    pub(crate) fn uuid(&self) -> Uuid {
        Uuid::new_v5(&self.namespace, self.text.as_bytes())
    }

    /// The UUID of the `n`th entity of kind `kind_label` named `name` among
    /// those sharing this identity (`disambiguate_entity_uuids`).
    pub(crate) fn disambiguated_uuid(&self, kind_label: &str, name: &str, n: usize) -> Uuid {
        let text = format!("{}:{kind_label}:{name}#{n}", self.text);
        Uuid::new_v5(&self.namespace, text.as_bytes())
    }
}

/// The kind of code entity extracted from the AST.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum EntityKind {
    Class,
    Interface,
    Method,
    Function,
    Constant,
    Enum,
    // Kotlin-specific entities
    KotlinClass,           // class declarations
    KotlinInterface,       // interface declarations
    KotlinObject,          // object declarations (singletons)
    KotlinCompanionObject, // companion object declarations
    KotlinFunction,        // top-level and extension functions
    KotlinMethod,          // methods inside classes
    KotlinProperty,        // properties (val/var)
    KotlinEnum,            // enum class declarations
    // HTML/Web Components entities
    HtmlElement, // Custom elements like <app-profile>, <web-component>
    HtmlId,      // id="..." attributes
    HtmlClass,   // class="..." or className="..." attributes
    // CSS entities
    CssClass,    // .my-class
    CssId,       // #my-id
    CssVariable, // --my-var (CSS Custom Properties)
    // SCSS entities
    ScssVariable, // $my-var
    ScssMixin,    // @mixin my-mixin()
    ScssFunction, // @function my-function()
    // Rust entities
    RustStruct,      // struct definitions
    RustEnum,        // enum definitions
    RustUnion,       // union definitions
    RustTrait,       // trait definitions
    RustImpl,        // impl blocks (inherent and trait)
    RustFunction,    // top-level functions
    RustMethod,      // methods inside impl blocks
    RustMacroDef,    // macro_rules! definitions
    RustTypeAlias,   // type aliases
    RustConstant,    // const definitions
    RustStatic,      // static variable definitions
    RustModule,      // module declarations
    RustMacroInvoke, // macro invocations
    // Python entities
    PythonClass,    // class definitions
    PythonFunction, // top-level functions
    PythonMethod,   // methods inside classes
    PythonModule,   // module-level entities (docstrings, constants)
    PythonConstant, // module-level constants (UPPER_CASE)
    // C/C++ entities
    CStruct,         // struct definitions
    CFunction,       // top-level functions
    CppClass,        // class definitions
    CppMethod,       // methods inside classes
    CppNamespace,    // namespace definitions
    ObjcClass,       // @interface of a class
    ObjcProtocol,    // @protocol definitions
    ObjcCategory,    // @interface of a category or of a class extension
    ObjcMethod,      // methods, declared or defined
    ObjcProperty,    // @property declarations
    MacroDefinition, // #define macros
    // C# entities
    CSharpClass,         // class declarations
    CSharpInterface,     // interface declarations
    CSharpStruct,        // struct declarations
    CSharpRecord,        // record class / record struct declarations
    CSharpEnum,          // enum declarations
    CSharpMethod,        // methods inside types
    CSharpConstructor,   // constructor declarations
    CSharpProperty,      // property declarations (get/set/init)
    CSharpField,         // field declarations
    CSharpConstant,      // const fields
    CSharpDelegate,      // delegate declarations
    CSharpEvent,         // event / event field declarations
    CSharpIndexer,       // this[...] indexer declarations
    CSharpOperator,      // operator overloads
    CSharpNamespace,     // namespace declarations (block + file-scoped)
    CSharpLocalFunction, // local functions inside method bodies
    // Build Systems & CI/CD entities
    BuildDependency, // Maven/Gradle dependency (groupId:artifactId:version)
    BuildPlugin,     // Maven/Gradle build plugin
    BuildTask,       // Gradle task definition
    PipelineStage,   // Jenkins pipeline stage
    PipelineStep,    // Jenkins pipeline step inside a stage
    // Groovy specific entities (beyond build scripts)
    GroovyClass,     // class declarations
    GroovyInterface, // interface declarations
    GroovyTrait,     // trait declarations
    GroovyMethod,    // methods inside classes/traits
    GroovyFunction,  // top-level methods/closures in scripts
    GroovyEnum,      // enum declarations
    GroovyProperty,  // fields/variables
    // Cargo (Rust build system)
    CargoPackage,    // [package] metadata (name, version, edition)
    CargoFeature,    // [features] flag definitions
    WorkspaceMember, // [workspace.members] entries
    // Configuration entities
    ConfigProperty, // key=value leaf in .properties, YAML, or JSON config files
    // Kubernetes entities
    K8sDeployment, // kind: Deployment
    K8sService,    // kind: Service
    K8sConfigMap,  // kind: ConfigMap
    K8sSecret,     // kind: Secret
    K8sIngress,    // kind: Ingress
    K8sNamespace,  // kind: Namespace
    K8sResource,   // Catch-all for other K8s kinds
    // Helm entities
    HelmChart,       // Chart.yaml metadata
    HelmValue,       // values.yaml key-value pairs
    HelmTemplateVar, // {{ .Values.x }} template variable usage
    // Cross-repo linking
    ProjectIdentity, // Build file project declaration (Maven GAV, Cargo package, npm name)
    // Varnish VCL entities
    VclVersion,        // vcl 4.1;
    VclSubroutine,     // sub my_helper { }
    VclBuiltinSub,     // sub vcl_recv { }   (multi-part)
    VclBackend,        // backend default { }
    VclProbe,          // probe healthcheck { }
    VclAcl,            // acl localnetwork { }
    VclImport,         // import std;  /  import std as s;
    VclObjectInstance, // new cluster = directors.round_robin();
    // Varnish VTC entities
    VtcTestCase,        // varnishtest "..." / vtest "..."
    VtcServer,          // server s1 { }
    VtcClient,          // client c1 { }
    VtcVarnishInstance, // varnish v1 { }
    VtcLogexpect,       // logexpect l1 { }
    VtcBarrier,         // barrier b1 cond 2
    // Varnish VCC entities
    VccModule,   // $Module cookie 3 "..."
    VccFunction, // $Function VOID parse(STRING)
    VccObject,   // $Object counter(STRING, INT)
    VccMethod,   // $Method VOID .incr(INT)
    // Markdown entities
    MarkdownDocument, // A full Markdown file or frontmatter
    MarkdownSection,  // A section under a Markdown heading
    // HTTP endpoints served by JVM web frameworks (JAX-RS, Spring MVC)
    HttpEndpoint, // GET /items/{id}
    // HTTP calls made by declarative JVM clients (OpenFeign, MicroProfile, @HttpExchange)
    HttpClientCall, // GET /api/items/{id}
}

const KIND_LABELS: &[(EntityKind, &str)] = &[
    (EntityKind::Class, "class"),
    (EntityKind::Interface, "interface"),
    (EntityKind::Method, "method"),
    (EntityKind::Function, "function"),
    (EntityKind::Constant, "constant"),
    (EntityKind::Enum, "enum"),
    (EntityKind::KotlinClass, "kotlin_class"),
    (EntityKind::KotlinInterface, "kotlin_interface"),
    (EntityKind::KotlinObject, "kotlin_object"),
    (EntityKind::KotlinCompanionObject, "kotlin_companion_object"),
    (EntityKind::KotlinFunction, "kotlin_function"),
    (EntityKind::KotlinMethod, "kotlin_method"),
    (EntityKind::KotlinProperty, "kotlin_property"),
    (EntityKind::KotlinEnum, "kotlin_enum"),
    (EntityKind::HtmlElement, "html_element"),
    (EntityKind::HtmlId, "html_id"),
    (EntityKind::HtmlClass, "html_class"),
    (EntityKind::CssClass, "css_class"),
    (EntityKind::CssId, "css_id"),
    (EntityKind::CssVariable, "css_variable"),
    (EntityKind::ScssVariable, "scss_variable"),
    (EntityKind::ScssMixin, "scss_mixin"),
    (EntityKind::ScssFunction, "scss_function"),
    (EntityKind::RustStruct, "rust_struct"),
    (EntityKind::RustEnum, "rust_enum"),
    (EntityKind::RustUnion, "rust_union"),
    (EntityKind::RustTrait, "rust_trait"),
    (EntityKind::RustImpl, "rust_impl"),
    (EntityKind::RustFunction, "rust_function"),
    (EntityKind::RustMethod, "rust_method"),
    (EntityKind::RustMacroDef, "rust_macro_def"),
    (EntityKind::RustTypeAlias, "rust_type_alias"),
    (EntityKind::RustConstant, "rust_constant"),
    (EntityKind::RustStatic, "rust_static"),
    (EntityKind::RustModule, "rust_module"),
    (EntityKind::RustMacroInvoke, "rust_macro_invoke"),
    (EntityKind::PythonClass, "python_class"),
    (EntityKind::PythonFunction, "python_function"),
    (EntityKind::PythonMethod, "python_method"),
    (EntityKind::PythonModule, "python_module"),
    (EntityKind::PythonConstant, "python_constant"),
    (EntityKind::BuildDependency, "build_dependency"),
    (EntityKind::BuildPlugin, "build_plugin"),
    (EntityKind::BuildTask, "build_task"),
    (EntityKind::PipelineStage, "pipeline_stage"),
    (EntityKind::PipelineStep, "pipeline_step"),
    (EntityKind::GroovyClass, "groovy_class"),
    (EntityKind::GroovyInterface, "groovy_interface"),
    (EntityKind::GroovyTrait, "groovy_trait"),
    (EntityKind::GroovyMethod, "groovy_method"),
    (EntityKind::GroovyFunction, "groovy_function"),
    (EntityKind::GroovyEnum, "groovy_enum"),
    (EntityKind::GroovyProperty, "groovy_property"),
    (EntityKind::CStruct, "c_struct"),
    (EntityKind::CFunction, "c_function"),
    (EntityKind::CppClass, "cpp_class"),
    (EntityKind::CppMethod, "cpp_method"),
    (EntityKind::CppNamespace, "cpp_namespace"),
    (EntityKind::ObjcClass, "objc_class"),
    (EntityKind::ObjcProtocol, "objc_protocol"),
    (EntityKind::ObjcCategory, "objc_category"),
    (EntityKind::ObjcMethod, "objc_method"),
    (EntityKind::ObjcProperty, "objc_property"),
    (EntityKind::MacroDefinition, "macro_definition"),
    (EntityKind::CSharpClass, "csharp_class"),
    (EntityKind::CSharpInterface, "csharp_interface"),
    (EntityKind::CSharpStruct, "csharp_struct"),
    (EntityKind::CSharpRecord, "csharp_record"),
    (EntityKind::CSharpEnum, "csharp_enum"),
    (EntityKind::CSharpMethod, "csharp_method"),
    (EntityKind::CSharpConstructor, "csharp_constructor"),
    (EntityKind::CSharpProperty, "csharp_property"),
    (EntityKind::CSharpField, "csharp_field"),
    (EntityKind::CSharpConstant, "csharp_constant"),
    (EntityKind::CSharpDelegate, "csharp_delegate"),
    (EntityKind::CSharpEvent, "csharp_event"),
    (EntityKind::CSharpIndexer, "csharp_indexer"),
    (EntityKind::CSharpOperator, "csharp_operator"),
    (EntityKind::CSharpNamespace, "csharp_namespace"),
    (EntityKind::CSharpLocalFunction, "csharp_local_function"),
    (EntityKind::CargoPackage, "cargo_package"),
    (EntityKind::CargoFeature, "cargo_feature"),
    (EntityKind::WorkspaceMember, "workspace_member"),
    (EntityKind::ConfigProperty, "config_property"),
    (EntityKind::K8sDeployment, "k8s_deployment"),
    (EntityKind::K8sService, "k8s_service"),
    (EntityKind::K8sConfigMap, "k8s_configmap"),
    (EntityKind::K8sSecret, "k8s_secret"),
    (EntityKind::K8sIngress, "k8s_ingress"),
    (EntityKind::K8sNamespace, "k8s_namespace"),
    (EntityKind::K8sResource, "k8s_resource"),
    (EntityKind::HelmChart, "helm_chart"),
    (EntityKind::HelmValue, "helm_value"),
    (EntityKind::HelmTemplateVar, "helm_template_var"),
    (EntityKind::ProjectIdentity, "project_identity"),
    (EntityKind::VclVersion, "vcl_version"),
    (EntityKind::VclSubroutine, "vcl_subroutine"),
    (EntityKind::VclBuiltinSub, "vcl_builtin_sub"),
    (EntityKind::VclBackend, "vcl_backend"),
    (EntityKind::VclProbe, "vcl_probe"),
    (EntityKind::VclAcl, "vcl_acl"),
    (EntityKind::VclImport, "vcl_import"),
    (EntityKind::VclObjectInstance, "vcl_object_instance"),
    (EntityKind::VtcTestCase, "vtc_test_case"),
    (EntityKind::VtcServer, "vtc_server"),
    (EntityKind::VtcClient, "vtc_client"),
    (EntityKind::VtcVarnishInstance, "vtc_varnish_instance"),
    (EntityKind::VtcLogexpect, "vtc_logexpect"),
    (EntityKind::VtcBarrier, "vtc_barrier"),
    (EntityKind::VccModule, "vcc_module"),
    (EntityKind::VccFunction, "vcc_function"),
    (EntityKind::VccObject, "vcc_object"),
    (EntityKind::VccMethod, "vcc_method"),
    (EntityKind::MarkdownDocument, "markdown_document"),
    (EntityKind::MarkdownSection, "markdown_section"),
    (EntityKind::HttpEndpoint, "http_endpoint"),
    (EntityKind::HttpClientCall, "http_client_call"),
];

impl std::fmt::Display for EntityKind {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // The label table covers every variant; a miss falls back to the
        // derived `Debug` name so a future variant can never render empty.
        match KIND_LABELS.iter().find(|(k, _)| k == self) {
            Some((_, label)) => f.write_str(label),
            None => write!(f, "{self:?}"),
        }
    }
}

impl EntityKind {
    /// Every wire-format label, for exhaustiveness checks.
    pub fn all_wire_kinds() -> impl Iterator<Item = &'static str> {
        KIND_LABELS.iter().map(|(_, label)| *label)
    }

    /// The kind whose wire-format label (the stored `kind` property) is
    /// `label`.
    pub fn from_wire(label: &str) -> Option<Self> {
        KIND_LABELS
            .iter()
            .find(|(_, l)| *l == label)
            .map(|(kind, _)| kind.clone())
    }

    /// Whether this is the kind of a namespace, which several files may declare
    /// under one FQN.
    pub fn is_namespace(&self) -> bool {
        matches!(self, Self::CSharpNamespace | Self::CppNamespace)
    }

    /// Whether an entity of this kind holds a value: a property, a field or a
    /// constant.
    pub fn is_value(&self) -> bool {
        matches!(
            self,
            Self::Constant
                | Self::KotlinProperty
                | Self::GroovyProperty
                | Self::CSharpProperty
                | Self::CSharpField
                | Self::CSharpConstant
                | Self::ObjcProperty
                | Self::PythonConstant
                | Self::RustConstant
                | Self::RustStatic
        )
    }

    /// Whether entities of this kind are functions or methods.
    pub fn is_function_like(&self) -> bool {
        matches!(
            self,
            Self::Function
                | Self::Method
                | Self::KotlinFunction
                | Self::KotlinMethod
                | Self::GroovyMethod
                | Self::GroovyFunction
                | Self::CSharpMethod
                | Self::CSharpLocalFunction
                | Self::PythonFunction
                | Self::PythonMethod
                | Self::RustFunction
                | Self::RustMethod
                | Self::CFunction
                | Self::CppMethod
                | Self::ObjcMethod
        )
    }

    /// Type-like kinds that may be the target of an inheritance or
    /// type-usage reference. C# constructor entities share their class's
    /// name (`BaseService` class + `BaseService` constructor), so name-only
    /// resolution for `Extends` / `Implements` / `TypeReference` intents must
    /// restrict candidates to types or the constructor wins the ambiguity
    /// and the edge is dropped as ambiguous.
    pub fn is_type_like(&self) -> bool {
        matches!(
            self,
            Self::Class
                | Self::Interface
                | Self::Enum
                | Self::KotlinClass
                | Self::KotlinInterface
                | Self::KotlinObject
                | Self::KotlinCompanionObject
                | Self::KotlinEnum
                | Self::GroovyClass
                | Self::GroovyInterface
                | Self::GroovyTrait
                | Self::GroovyEnum
                | Self::CSharpClass
                | Self::CSharpInterface
                | Self::CSharpStruct
                | Self::CSharpRecord
                | Self::CSharpEnum
                | Self::CSharpDelegate
                | Self::CSharpNamespace
                | Self::CppClass
                | Self::CppNamespace
                | Self::CStruct
                | Self::ObjcClass
                | Self::ObjcProtocol
                | Self::ObjcCategory
                | Self::PythonClass
                | Self::RustStruct
                | Self::RustEnum
                | Self::RustUnion
                | Self::RustTrait
        )
    }
}

/// The types the objects without a class of their own (`new Thread() { … }`)
/// near an entity are made from.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ObjectTypes {
    /// Those of the objects around it, the innermost first: their members are
    /// visible in it.
    pub around: Vec<String>,
    /// Those of the objects in it: what it refers to may be a member of one.
    pub within: Vec<String>,
}

/// A raw entity extracted from the AST before embedding.
///
/// Created in Stage 2 (parse) and enriched with a UUID in Stage 3 (prepare).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ParsedEntity {
    /// Unique identifier — bridges Qdrant and Neo4j records.
    pub uuid: Uuid,

    /// Human-readable name (class name, method name, function name).
    pub name: String,

    /// The kind of code construct this entity represents.
    pub kind: EntityKind,

    /// Fully qualified name for disambiguation.
    /// - For Java: `com.example.connector.AlternativeConnectorService.proxyManager`
    /// - For TypeScript: `ClassName.methodName` or just `functionName` for top-level functions
    /// - For classes/interfaces: `com.example.connector.AlternativeConnectorService`
    pub fqn: String,

    /// Full signature string for methods/functions (e.g. `public void foo(int x)`).
    /// `None` for class/interface entities.
    pub signature: Option<String>,

    /// Associated documentation: Javadoc, JSDoc, or preceding comments found
    /// immediately before this node in the source file.
    /// This captures comment blocks that directly precede declarations.
    pub docstring: Option<String>,

    /// Inline comments found within this entity's body.
    /// For classes: comments inside the class body but outside any methods.
    /// For methods/functions: comments inside the method/function body.
    /// These provide implementation context and are associated with the containing entity.
    pub inline_comments: Vec<String>,

    /// Decorators and annotations applied to this entity.
    /// Examples: `@Override`, `@OnEvent('foo')`, `@GetMapping("/path")`, etc.
    /// Populated during the parse stage for methods, functions, classes, and constants.
    pub decorators: Vec<String>,

    /// For Rust: list of attributes/decorators
    /// e.g., vec!["derive(Clone)", "tokio::main"]
    pub rust_attributes: Option<Vec<String>>,

    /// For Rust `impl` blocks: the trait being implemented (if any)
    /// e.g., Some("Debug") for `impl Debug for MyStruct`
    pub impl_trait: Option<String>,

    /// For Rust `impl` blocks: the target type being implemented for
    /// e.g., "MyStruct" for `impl MyStruct { ... }`
    pub impl_target: Option<String>,

    /// On the first entity of a Rust file, the `impl Trait for Type` blocks
    /// of the whole file as `<trait> for <type>`, both by FQN
    /// (`qa::store::Store for qa::Disk`); `None` on any other entity. In a
    /// name brought in by a glob import, `*` stands for the module declaring
    /// it (`qa::model::*::Disk`). Persisted, since the type may be declared
    /// in another file: the `IMPLEMENTS` edges are made from these once every
    /// file is indexed (issue #198).
    pub trait_impls: Option<Vec<String>>,

    /// For C and C++: a function only its own source file can call, `static`
    /// or of an unnamed namespace (issue #200). `false` for one a header
    /// defines, which every file including it can call. For Rust: a function
    /// or inherent method without `pub`, which only its module and those
    /// below it can call (issue #206). Persisted.
    pub internal_linkage: bool,

    /// On the first entity of a C or C++ file, the names of the source files
    /// it includes (`rt.c`): they are compiled with it, so each can call the
    /// functions with internal linkage of the others. Empty on any other
    /// entity. Persisted.
    pub included_sources: Vec<String>,

    /// On the first entity of a Rust file, what the calls of other files are
    /// resolved with.
    pub rust_file: RustFileFacts,

    /// For Rust generic types: the full generic signature
    /// e.g., "<T: Clone, U: Default>" or "<'a, T>"
    pub generics: Option<String>,

    /// For Rust: lifetime parameters
    /// e.g., vec!["'a", "'b"]
    pub lifetimes: Option<Vec<String>>,

    /// For JS/TS import aliases: if this entity is a `require()` or `import` alias,
    /// the relative module path (e.g., "./ResolveCache", "../util/fs").
    /// Used during resolution to follow cross-file aliases to the original definition.
    pub alias_module_path: Option<String>,

    /// For TS named imports: the original export name in the target module.
    /// E.g., `import { MyTsTarget as MyTsAlias }` → Some("MyTsTarget").
    /// Used by the alias resolver to look up the correct entity in the target file.
    pub original_export_name: Option<String>,

    /// For JS/TS module-level entities (`<module>`): the name exported as default
    /// (e.g., `module.exports = ResolveCache`). Used by the alias resolver
    /// to resolve bare module imports to the correct entity within the target file.
    pub default_export: Option<String>,

    /// On the first entity of a Python file, the names it imports, which
    /// others may read from it, each with the path it stands for
    /// (`add=.generator.add`), and `*` for the modules it imports every name
    /// of. On that of a JavaScript or TypeScript one, the modules it exports
    /// every name of (`*=./store`), and `default` for the one it is exported
    /// as (`module.exports = require('./store')`), the functions returning
    /// what another one of the file does (`open()=make`), and the members its
    /// objects have under another name than that of the function they are, or
    /// from another module (`api.stop()=halt`, `useApi().find()=./db#find`),
    /// and what these, and the prototypes of its functions, are made of, what
    /// hides the others first (`api.*=base`, `Valve.*={3-9}` with the lines of
    /// an object written for it, `Valve.*=run{4-6}` with those of a function
    /// of that object).
    /// On the identity of a `package.json`, the modules others import from the package, each after
    /// its path in it (`entry=lib/logger.js`, `entry/v2/*=src/v2/*.ts`), and on a dependency it
    /// declares under another name, that name (`alias=kit`).
    /// Persisted.
    pub given_names: Vec<String>,

    /// The types of the values this entity gives those using it, as its file
    /// writes them (`log=Logger`, `getUsage()=Usage`, `()=Usage`), and on the
    /// first entity of a file what is of the file alone: see
    /// `models::value_types`. Not for Rust. Persisted.
    pub value_types: Vec<String>,

    /// Source language (`"java"` or `"typescript"`).
    pub language: String,

    /// Absolute path of the source file containing this entity.
    pub file_path: String,

    /// 1-based line number where the entity declaration starts.
    pub start_line: usize,

    /// 1-based line number where the entity declaration ends.
    /// Used to determine if an orphaned reference is contained within this entity.
    pub end_line: usize,

    /// The first and the last line of the block declaring this entity, when it
    /// is one of the body of a function: its name is seen there alone. Told for
    /// the functions, the classes and the constants of JavaScript, TypeScript
    /// and Python, and for the functions of Kotlin and C#. Persisted.
    pub scope_lines: Option<(usize, usize)>,

    /// Enclosing class name for methods. Used to resolve local calls.
    /// `None` for class/interface entities and top-level functions.
    pub enclosing_class: Option<String>,

    /// Fully qualified name of the enclosing class for CONTAINS disambiguation.
    /// When set, the Neo4j CONTAINS auto-link uses this FQN to match the exact
    /// parent entity instead of matching by bare `name`, which can collide
    /// when multiple entities share the same class name (e.g. fixtures vs real).
    /// Populated by language-specific qualifier passes; `None` for non-Rust or
    /// when the enclosing class FQN is unknown.
    pub enclosing_class_fqn: Option<String>,

    /// Java, Kotlin and Groovy: the objects near this entity that have no class
    /// of their own.
    pub object_types: ObjectTypes,

    /// Logical repository name for multi-repository isolation.
    /// Used to separate entities from different codebases in shared databases.
    /// Example: "my-java-repo", "my-typescript-repo", "my-microservice"
    pub repo_name: String,

    /// `true` when this entity lives under a Rust `#[cfg(test)]` module
    /// (or any nesting depth of such modules). Surfaced as a Neo4j property
    /// so MCP consumers can distinguish callers/callees that come from
    /// test code (living documentation) versus production code.
    /// Always `false` for non-Rust languages.
    pub is_test_context: bool,

    /// Package and imports of the entity's file (Java, Kotlin), shared by
    /// every entity of that file. Only call/type resolution reads it, so it
    /// is neither persisted nor serialized.
    #[serde(skip)]
    pub import_scope: Option<Arc<ImportScope>>,

    /// Raw reference intents extracted from this entity.
    /// Populated during the parse stage; may be empty if no references were found.
    /// These are resolved to UUIDs during the ingest stage and converted to graph relationships.
    pub reference_intents: Vec<ReferenceIntent>,

    /// UUIDs of entities this entity directly calls / depends on.
    /// **DEPRECATED:** Use `relationships` instead for typed edges.
    /// Populated during the ingest stage based on reference_intents resolution.
    /// Kept for backward compatibility.
    pub calls: Vec<Uuid>,

    /// Typed relationships to other entities.
    /// Each edge includes the target UUID and the relationship type (CALLS, EXTENDS, IMPLEMENTS, REFERENCES).
    /// Populated during the ingest stage based on reference_intents resolution.
    pub relationships: Vec<(Uuid, RelationshipType)>,

    /// The text that will be fed to the embedding model.
    /// Constructed in Stage 3 (prepare) from `name`, `signature`, and `docstring`.
    pub embed_text: String,
}

/// Minimal representation of an entity for relationship resolution.
///
/// Retains only the fields necessary to match reference intents to UUIDs,
/// allowing the heavy `embed_text`, `docstring`, and `vector` to be freed.
#[derive(Debug, Clone)]
pub struct ResolutionEntity {
    pub uuid: Uuid,
    pub name: String,
    pub fqn: String,
    pub file_path: String,
    /// 1-based. Orders the entities sharing an FQN or a name (issue #195).
    pub start_line: usize,
    pub end_line: usize,
    /// See [`ParsedEntity::scope_lines`].
    pub scope_lines: Option<(usize, usize)>,
    pub kind: EntityKind,
    pub enclosing_class: Option<String>,
    pub enclosing_class_fqn: Option<String>,
    pub object_types: ObjectTypes,
    pub signature: Option<String>,
    pub reference_intents: Vec<ReferenceIntent>,
    pub relationships: Vec<(Uuid, RelationshipType)>,
    pub alias_module_path: Option<String>,
    pub original_export_name: Option<String>,
    pub default_export: Option<String>,
    /// See [`ParsedEntity::given_names`].
    pub given_names: Vec<String>,
    /// See [`ParsedEntity::value_types`].
    pub value_types: Vec<String>,
    pub is_test_context: bool,
    pub internal_linkage: bool,
    pub included_sources: Vec<String>,
    pub rust_file: RustFileFacts,
    pub import_scope: Option<Arc<ImportScope>>,
}

impl From<&ParsedEntity> for ResolutionEntity {
    fn from(entity: &ParsedEntity) -> Self {
        Self {
            uuid: entity.uuid,
            name: entity.name.clone(),
            fqn: entity.fqn.clone(),
            file_path: entity.file_path.clone(),
            start_line: entity.start_line,
            end_line: entity.end_line,
            scope_lines: entity.scope_lines,
            kind: entity.kind.clone(),
            enclosing_class: entity.enclosing_class.clone(),
            enclosing_class_fqn: entity.enclosing_class_fqn.clone(),
            object_types: entity.object_types.clone(),
            signature: entity.signature.clone(),
            reference_intents: entity.reference_intents.clone(),
            relationships: Vec::new(),
            alias_module_path: entity.alias_module_path.clone(),
            original_export_name: entity.original_export_name.clone(),
            default_export: entity.default_export.clone(),
            given_names: entity.given_names.clone(),
            value_types: entity.value_types.clone(),
            is_test_context: entity.is_test_context,
            internal_linkage: entity.internal_linkage,
            included_sources: entity.included_sources.clone(),
            rust_file: entity.rust_file.clone(),
            import_scope: entity.import_scope.clone(),
        }
    }
}

impl From<&EmbeddedEntity> for ResolutionEntity {
    fn from(ee: &EmbeddedEntity) -> Self {
        ResolutionEntity::from(&ee.entity)
    }
}

impl ParsedEntity {
    /// Create a new entity with a deterministic UUID v5.
    ///
    /// The base UUID is derived from the entity's unique identity (`{repo_name}:{file_path}:{fqn}:{start_line}`,
    /// each part length-prefixed when the name or the path holds a `:`, see [`EntityIdentity`])
    /// to ensure the same entity receives the same UUID across indexing runs.
    ///
    /// If multiple entities within a single file share the same base UUID identity,
    /// a collision-only disambiguation pass (`disambiguate_entity_uuids`) is run to assign
    /// deterministic UUIDs to colliding members. Non-first members sharing a base identity receive:
    /// `Uuid::new_v5(&NAMESPACE_KNOT, "{base identity}:{kind label}:{name}#{n}")`, where `n` is its
    /// 1-based rank among the members sharing that same `(kind, name)`.
    #[expect(
        clippy::too_many_arguments,
        reason = "Entity constructor requires many fields"
    )]
    pub fn new(
        name: impl Into<String>,
        kind: EntityKind,
        fqn: impl Into<String>,
        signature: Option<String>,
        docstring: Option<String>,
        language: impl Into<String>,
        file_path: impl Into<String>,
        start_line: usize,
        end_line: usize,
        enclosing_class: Option<String>,
        repo_name: impl Into<String>,
    ) -> Self {
        let name = name.into();
        let fqn = fqn.into();
        let file_path = file_path.into();
        let repo_name = repo_name.into();

        // Generate deterministic UUID from unique identity
        let uuid = EntityIdentity::new(&repo_name, &file_path, &fqn, start_line).uuid();

        Self {
            uuid,
            name,
            kind,
            fqn,
            signature,
            docstring,
            language: language.into(),
            file_path,
            start_line,
            end_line,
            scope_lines: None,
            enclosing_class,
            repo_name,
            reference_intents: Vec::new(),
            calls: Vec::new(),
            relationships: Vec::new(),
            inline_comments: Vec::new(),
            decorators: Vec::new(),
            rust_attributes: None,
            impl_trait: None,
            impl_target: None,
            trait_impls: None,
            internal_linkage: false,
            included_sources: Vec::new(),
            rust_file: RustFileFacts::default(),
            generics: None,
            lifetimes: None,
            alias_module_path: None,
            original_export_name: None,
            default_export: None,
            given_names: Vec::new(),
            value_types: Vec::new(),
            enclosing_class_fqn: None,
            object_types: ObjectTypes::default(),
            is_test_context: false,
            import_scope: None,
            embed_text: String::new(),
        }
    }
}

#[cfg(test)]
mod tests {
    //! §10.1 unit tests — UUID stability across machines.
    //!
    //! Spec requirement (`docs/specs/relative_file_paths.md` §10.1
    //! `test_uuid_stable_across_machines`): the same `(repo, relative_path,
    //! fqn, line)` triple must produce the same UUID regardless of the
    //! indexing machine. This is enforced by storing `file_path` as the
    //! canonical relative path — the UUID is then a pure function of the
    //! triple above.

    use super::*;

    #[test]
    fn test_display_labels() {
        // KIND_LABELS pairs every variant with its snake-case label; these
        // spot-checks cover the families and the exception-prone cases.
        let cases = [
            (EntityKind::Class, "class"),
            (EntityKind::Interface, "interface"),
            (EntityKind::KotlinCompanionObject, "kotlin_companion_object"),
            (EntityKind::HtmlId, "html_id"),
            (EntityKind::CssVariable, "css_variable"),
            (EntityKind::ScssMixin, "scss_mixin"),
            (EntityKind::RustTypeAlias, "rust_type_alias"),
            (EntityKind::CppMethod, "cpp_method"),
            (EntityKind::CStruct, "c_struct"),
            (EntityKind::CSharpLocalFunction, "csharp_local_function"),
            (EntityKind::CSharpClass, "csharp_class"),
            (EntityKind::GroovyTrait, "groovy_trait"),
            (EntityKind::CargoPackage, "cargo_package"),
            (EntityKind::K8sConfigMap, "k8s_configmap"),
            (EntityKind::K8sDeployment, "k8s_deployment"),
            (EntityKind::HelmTemplateVar, "helm_template_var"),
            (EntityKind::ProjectIdentity, "project_identity"),
            (EntityKind::VtcVarnishInstance, "vtc_varnish_instance"),
            (EntityKind::VccMethod, "vcc_method"),
            (EntityKind::MarkdownSection, "markdown_section"),
        ];
        for (kind, label) in cases {
            assert_eq!(kind.to_string(), label);
        }
    }

    #[test]
    fn test_from_wire_round_trips_every_label() {
        for label in EntityKind::all_wire_kinds() {
            let kind = EntityKind::from_wire(label).expect(label);
            assert_eq!(kind.to_string(), label);
        }
        assert_eq!(EntityKind::from_wire("no_such_kind"), None);
    }

    #[test]
    fn test_uuid_stable_across_machines() {
        let a = ParsedEntity::new(
            "Config",
            EntityKind::Class,
            "mycrate::config::Config",
            None,
            None,
            "rust",
            "src/config.rs",
            1,
            10,
            None,
            "mycrate",
        );
        let b = ParsedEntity::new(
            "Config",
            EntityKind::Class,
            "mycrate::config::Config",
            None,
            None,
            "rust",
            "src/config.rs",
            1,
            10,
            None,
            "mycrate",
        );
        assert_eq!(
            a.uuid, b.uuid,
            "UUIDs must be deterministic for the same triple (repo, path, fqn, line)"
        );

        // Explicitly assert against the backward-compatible Uuid::new_v5 formula
        let expected_uuid = Uuid::new_v5(
            &NAMESPACE_KNOT,
            "mycrate:src/config.rs:mycrate::config::Config:1".as_bytes(),
        );
        assert_eq!(
            a.uuid, expected_uuid,
            "UUID must match legacy v5 identity formula for non-colliding entities"
        );

        // The mirror: two different absolute prefixes in `file_path` MUST NOT
        // produce the same UUID (they are different identities). The spec's
        // stability contract only holds for relative paths.
        let c = ParsedEntity::new(
            "Config",
            EntityKind::Class,
            "mycrate::config::Config",
            None,
            None,
            "rust",
            "/home/alice/work/mycrate/src/config.rs",
            1,
            10,
            None,
            "mycrate",
        );
        let d = ParsedEntity::new(
            "Config",
            EntityKind::Class,
            "mycrate::config::Config",
            None,
            None,
            "rust",
            "/var/lib/knot/repos/mycrate/src/config.rs",
            1,
            10,
            None,
            "mycrate",
        );
        assert_ne!(
            c.uuid, d.uuid,
            "different absolute prefixes must yield different UUIDs (regression marker)"
        );
    }

    /// Issue #133: a `:` in the repository name or the file path no longer
    /// lets two repositories' entities share a UUID; a `:` in the FQN alone
    /// keeps the legacy UUID.
    #[test]
    fn test_uuid_tells_apart_colons_in_repo_names_and_paths() {
        let uuid =
            |repo: &str, path: &str, fqn: &str| EntityIdentity::new(repo, path, fqn, 1).uuid();
        let colliding = [
            ("qa-rcol", "x:a.c", "collide_fn"),
            ("qa-rcol:x", "a.c", "collide_fn"),
            ("qa-rcol:x:a.c", "", "collide_fn"),
            ("qa-rcol", "x", "a.c:collide_fn"),
            ("qa-rcol", "x:a.c:collide_fn", ""),
        ];
        for (i, a) in colliding.iter().enumerate() {
            for b in &colliding[i + 1..] {
                assert_ne!(uuid(a.0, a.1, a.2), uuid(b.0, b.1, b.2), "{a:?} vs {b:?}");
                assert_ne!(
                    EntityIdentity::new(a.0, a.1, a.2, 1).disambiguated_uuid("function", "f", 1),
                    EntityIdentity::new(b.0, b.1, b.2, 1).disambiguated_uuid("function", "f", 1),
                    "{a:?} vs {b:?}"
                );
            }
        }
        assert_eq!(
            uuid("qa-rcol", "x", "a.c:collide_fn"),
            Uuid::new_v5(&NAMESPACE_KNOT, b"qa-rcol:x:a.c:collide_fn:1")
        );
        assert_eq!(
            EntityIdentity::new("mycrate", "src/lib.rs", "mycrate::f", 3)
                .disambiguated_uuid("function", "f", 2),
            Uuid::new_v5(
                &NAMESPACE_KNOT,
                b"mycrate:src/lib.rs:mycrate::f:3:function:f#2"
            )
        );
        // Pins the length-prefixed text, so these UUIDs stay the same from
        // one release to the next.
        assert_eq!(
            uuid("qa-rcol:x", "a.c", "collide_fn"),
            Uuid::new_v5(
                &NAMESPACE_KNOT_DELIMITED,
                b"9:qa-rcol:x3:a.c10:collide_fn1:1"
            )
        );
    }
}

/// An entity that has been embedded and is ready for dual-write ingestion.
///
/// Produced by Stage 4 (embed) and consumed by Stage 5 (ingest).
#[derive(Debug, Clone)]
pub struct EmbeddedEntity {
    /// The original parsed entity with all metadata.
    pub entity: ParsedEntity,

    /// High-dimensional vector produced by the embedding model.
    pub vector: Vec<f32>,
}
