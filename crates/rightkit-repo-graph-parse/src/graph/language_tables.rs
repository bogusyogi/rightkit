//! Per-language fact tables for the AST pass.
//!
//! Port of `blueprint/src/graph/language-table.mjs`, `language-tables/_factory.mjs` and the 36
//! `language-tables/<language>.mjs` files. A table encodes the syntax-exact facts one grammar can
//! prove: which node kinds declare functions, types and keys, which import statements name a
//! module, which expression kinds are calls, and how an import specifier resolves to a file.
//! Dynamic, template and macro languages stay honest: no call table is declared where the
//! grammar's callee shape is not verified, and data and markup profiles never produce functions
//! or calls.

/// The extractor family a table selects; absent means the generic table-driven walk.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Strategy {
    JsLike,
    Python,
    Rust,
}

/// The import-resolution semantics a table declares, as `capabilities.dialect` did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Dialect {
    Js,
    Ts,
    Python,
    Rust,
}

/// What a grammar's facts describe: code, data keys, markup elements or specification entries.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FactProfile {
    Code,
    Data,
    Markup,
    Specification,
}

impl FactProfile {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Code => "code",
            Self::Data => "data",
            Self::Markup => "markup",
            Self::Specification => "specification",
        }
    }
}

/// How a node's name is read: the named field first, then the first named child of a listed kind.
#[derive(Debug, Clone, Copy)]
pub struct NamePattern {
    pub field: Option<&'static str>,
    pub node_types: &'static [&'static str],
}

/// One declaration pattern: the node kinds it matches, how they are named and the labels given.
#[derive(Debug, Clone, Copy)]
pub struct FactPattern {
    pub node_types: &'static [&'static str],
    pub name: NamePattern,
    pub labels: &'static [&'static str],
    pub container_file: bool,
}

/// Node kinds that are comments; kept as table data, comments are not graph nodes.
#[derive(Debug, Clone, Copy)]
pub struct CommentPattern {
    pub node_types: &'static [&'static str],
}

/// A call expression shape: the node kinds, the fields that hold the callee and the fields that
/// hold the member name inside a member or scoped callee. An empty `callee_fields` reads the
/// first named child.
#[derive(Debug, Clone, Copy)]
pub struct CallCapability {
    pub node_types: &'static [&'static str],
    pub callee_fields: &'static [&'static str],
    pub member_fields: &'static [&'static str],
}

/// How an import statement names the module it brings in.
#[derive(Debug, Clone, Copy)]
pub enum ImportName {
    /// The text of the named field.
    Field(&'static str),
    /// The text of the first named child of one of these kinds.
    Child(&'static [&'static str]),
    /// The declaration text without its leading keyword.
    Declaration,
    /// A call whose callee is one of `names`; the module is its first string-like argument.
    CallString {
        callee_field: &'static str,
        names: &'static [&'static str],
        arg_kinds: &'static [&'static str],
    },
    /// The first descendant of one of these kinds, read as a string literal.
    FirstString(&'static [&'static str]),
    /// Every dotted name of a Python `import a, b.c as d` statement.
    PythonImport,
    /// The argument of a Rust `use` declaration.
    RustUse,
    /// The name of a Rust `mod name;` declaration without a body.
    RustMod,
    /// The crate named by a Rust `extern crate name;` declaration.
    RustExternCrate,
    /// The `src` or `href` of a script or link element.
    HtmlAttribute,
}

/// One import rule: the node kinds it applies to and how they name the module.
#[derive(Debug, Clone, Copy)]
pub struct ImportRule {
    pub node_types: &'static [&'static str],
    pub name: ImportName,
}

/// Path-based resolution for languages whose imports name files or file-shaped module paths.
#[derive(Debug, Clone, Copy)]
pub struct PathResolver {
    /// Extensions tried against the importing file's directory; `""` tries the specifier as is.
    pub relative: &'static [&'static str],
    /// Extensions tried as a path suffix anywhere in the repository; `""` tries the specifier.
    pub suffix: &'static [&'static str],
    /// A `.` in the specifier separates path segments (`a.b.C` names `a/b/C`).
    pub dotted: bool,
    /// A specifier of this language is relative to the importing file unless it is a URL.
    pub default_relative: bool,
}

/// How a table resolves an import specifier to a repository file.
#[derive(Debug, Clone, Copy)]
pub enum ImportMode {
    None,
    Js,
    Python,
    Rust,
    Path(PathResolver),
}

/// The table's behavioural switches: precision tier, extractor strategy, resolution dialect, call
/// shapes, TypeScript type labels, profile and import resolution.
#[derive(Debug, Clone, Copy)]
pub struct Capabilities {
    pub tier: u8,
    pub strategy: Option<Strategy>,
    pub dialect: Option<Dialect>,
    pub call: &'static [CallCapability],
    pub type_labels: &'static [(&'static str, &'static [&'static str])],
    pub profile: Option<&'static str>,
    pub imports: ImportMode,
}

impl Capabilities {
    const fn tier2() -> Self {
        Self {
            tier: 2,
            strategy: None,
            dialect: None,
            call: &[],
            type_labels: &[],
            profile: None,
            imports: ImportMode::None,
        }
    }
}

/// An immutable declarative language table (S-18 contract).
#[derive(Debug, Clone, Copy)]
pub struct LanguageTable {
    pub id: &'static str,
    pub extensions: &'static [&'static str],
    pub grammar_file: &'static str,
    pub fact_profile: FactProfile,
    pub declarations: &'static [FactPattern],
    pub functions: &'static [FactPattern],
    pub classes: &'static [FactPattern],
    pub imports: &'static [ImportRule],
    pub calls: &'static [FactPattern],
    pub relationships: &'static [FactPattern],
    pub comments: &'static [CommentPattern],
    pub tests: &'static [FactPattern],
    pub capabilities: Capabilities,
}

const NAME_FIELD: NamePattern = NamePattern {
    field: Some("name"),
    node_types: &[],
};

const NAME_IDENTIFIER_CHILD: NamePattern = NamePattern {
    field: None,
    node_types: &["identifier"],
};

const IMPORT_NAME_CHILDREN: &[&str] = &[
    "identifier",
    "scoped_identifier",
    "dotted_name",
    "string_literal",
];

const CODE_FUNCTIONS: &[FactPattern] = &[FactPattern {
    node_types: &[
        "function_definition",
        "function_declaration",
        "method_definition",
        "method_declaration",
    ],
    name: NAME_FIELD,
    labels: &["Function"],
    container_file: true,
}];

const CODE_CLASSES: &[FactPattern] = &[FactPattern {
    node_types: &[
        "class_definition",
        "class_declaration",
        "type_definition",
        "struct_definition",
        "interface_definition",
    ],
    name: NAME_FIELD,
    labels: &["Type"],
    container_file: false,
}];

const CODE_IMPORTS: &[ImportRule] = &[ImportRule {
    node_types: &[
        "import_declaration",
        "import_statement",
        "use_declaration",
        "include_directive",
    ],
    name: ImportName::Child(IMPORT_NAME_CHILDREN),
}];

const CODE_CALL_PATTERNS: &[FactPattern] = &[FactPattern {
    node_types: &[
        "call_expression",
        "invocation_expression",
        "method_invocation",
        "function_call",
    ],
    name: NamePattern {
        field: Some("function"),
        node_types: &[],
    },
    labels: &[],
    container_file: false,
}];

const COMMENTS: &[CommentPattern] = &[CommentPattern {
    node_types: &["comment", "line_comment", "block_comment"],
}];

const PLAIN_COMMENT: &[CommentPattern] = &[CommentPattern {
    node_types: &["comment"],
}];

const DATA_DECLARATIONS: &[FactPattern] = &[FactPattern {
    node_types: &["pair", "member", "mapping", "block_mapping_pair"],
    name: NamePattern {
        field: Some("key"),
        node_types: &[],
    },
    labels: &["Key"],
    container_file: false,
}];

const MARKUP_DECLARATIONS: &[FactPattern] = &[FactPattern {
    node_types: &["element"],
    name: NamePattern {
        field: None,
        node_types: &["tag_name"],
    },
    labels: &["Element"],
    container_file: false,
}];

const MARKUP_IMPORTS: &[ImportRule] = &[ImportRule {
    node_types: &["stylesheet", "script_element"],
    name: ImportName::Child(&["string_literal"]),
}];

const SPEC_DECLARATIONS: &[FactPattern] = &[FactPattern {
    node_types: &["declaration", "definition"],
    name: NAME_FIELD,
    labels: &["Spec"],
    container_file: false,
}];

const JS_FUNCTIONS: &[FactPattern] = &[
    FactPattern {
        node_types: &["function_declaration", "generator_function_declaration"],
        name: NAME_FIELD,
        labels: &["Function"],
        container_file: true,
    },
    FactPattern {
        node_types: &["arrow_function"],
        name: NAME_IDENTIFIER_CHILD,
        labels: &["Function"],
        container_file: true,
    },
];

const TS_FUNCTIONS: &[FactPattern] = &[FactPattern {
    node_types: &["function_declaration", "generator_function_declaration"],
    name: NAME_FIELD,
    labels: &["Function"],
    container_file: true,
}];

const CLASS_PATTERN: &[FactPattern] = &[FactPattern {
    node_types: &["class_declaration"],
    name: NAME_FIELD,
    labels: &["Class"],
    container_file: false,
}];

const JS_IMPORTS: &[ImportRule] = &[
    ImportRule {
        node_types: &["import_statement"],
        name: ImportName::Field("source"),
    },
    ImportRule {
        node_types: &["export_statement"],
        name: ImportName::Field("source"),
    },
    ImportRule {
        node_types: &["call_expression"],
        name: ImportName::CallString {
            callee_field: "function",
            names: &["require", "import"],
            arg_kinds: &["string"],
        },
    },
];

const CALL_PATTERN_FUNCTION: &[FactPattern] = &[FactPattern {
    node_types: &["call_expression"],
    name: NamePattern {
        field: Some("function"),
        node_types: &[],
    },
    labels: &[],
    container_file: false,
}];

const CALL_JS: &[CallCapability] = &[CallCapability {
    node_types: &["call_expression"],
    callee_fields: &["function"],
    member_fields: &["property"],
}];

const TS_TYPE_LABELS: &[(&str, &[&str])] = &[
    ("interface_declaration", &["Interface"]),
    ("type_alias_declaration", &["TypeAlias"]),
    ("enum_declaration", &["Enum"]),
];

const PY_FUNCTIONS: &[FactPattern] = &[FactPattern {
    node_types: &["function_definition"],
    name: NAME_FIELD,
    labels: &["Function"],
    container_file: true,
}];

const PY_CLASSES: &[FactPattern] = &[FactPattern {
    node_types: &["class_definition"],
    name: NAME_FIELD,
    labels: &["Class"],
    container_file: false,
}];

const PY_IMPORTS: &[ImportRule] = &[
    ImportRule {
        node_types: &["import_statement"],
        name: ImportName::PythonImport,
    },
    ImportRule {
        node_types: &["import_from_statement"],
        name: ImportName::Field("module_name"),
    },
];

const PY_CALL_PATTERNS: &[FactPattern] = &[FactPattern {
    node_types: &["call"],
    name: NamePattern {
        field: Some("function"),
        node_types: &[],
    },
    labels: &[],
    container_file: false,
}];

const CALL_PY: &[CallCapability] = &[CallCapability {
    node_types: &["call"],
    callee_fields: &["function"],
    member_fields: &["attribute"],
}];

const RS_FUNCTIONS: &[FactPattern] = &[FactPattern {
    node_types: &["function_item"],
    name: NAME_FIELD,
    labels: &["Function"],
    container_file: true,
}];

const RS_CLASSES: &[FactPattern] = &[FactPattern {
    node_types: &["struct_item", "enum_item", "trait_item"],
    name: NAME_FIELD,
    labels: &["Type"],
    container_file: false,
}];

const RS_IMPORTS: &[ImportRule] = &[
    ImportRule {
        node_types: &["use_declaration"],
        name: ImportName::RustUse,
    },
    ImportRule {
        node_types: &["mod_item"],
        name: ImportName::RustMod,
    },
    ImportRule {
        node_types: &["extern_crate_declaration"],
        name: ImportName::RustExternCrate,
    },
];

const RS_COMMENTS: &[CommentPattern] = &[CommentPattern {
    node_types: &["line_comment", "block_comment"],
}];

const CALL_RS: &[CallCapability] = &[CallCapability {
    node_types: &["call_expression"],
    callee_fields: &["function"],
    member_fields: &["field", "name", "function"],
}];

const RUBY_FUNCTIONS: &[FactPattern] = &[FactPattern {
    node_types: &["method", "singleton_method"],
    name: NAME_FIELD,
    labels: &["Function"],
    container_file: true,
}];

const RUBY_CLASSES: &[FactPattern] = &[FactPattern {
    node_types: &["class", "module"],
    name: NAME_FIELD,
    labels: &["Type"],
    container_file: false,
}];

const RUBY_IMPORTS: &[ImportRule] = &[ImportRule {
    node_types: &["call"],
    name: ImportName::CallString {
        callee_field: "method",
        names: &["require", "require_relative", "load"],
        arg_kinds: &["string"],
    },
}];

const RUBY_CALL_PATTERNS: &[FactPattern] = &[FactPattern {
    node_types: &["call"],
    name: NamePattern {
        field: Some("method"),
        node_types: &[],
    },
    labels: &[],
    container_file: false,
}];

const CALL_RUBY: &[CallCapability] = &[CallCapability {
    node_types: &["call"],
    callee_fields: &["method"],
    member_fields: &[],
}];

const CALL_GO: &[CallCapability] = &[CallCapability {
    node_types: &["call_expression"],
    callee_fields: &["function"],
    member_fields: &["field"],
}];

const CALL_JAVA: &[CallCapability] = &[CallCapability {
    node_types: &["method_invocation"],
    callee_fields: &["name"],
    member_fields: &[],
}];

const CALL_C: &[CallCapability] = &[CallCapability {
    node_types: &["call_expression"],
    callee_fields: &["function"],
    member_fields: &["field", "name"],
}];

const CALL_CSHARP: &[CallCapability] = &[CallCapability {
    node_types: &["invocation_expression"],
    callee_fields: &["function"],
    member_fields: &["name"],
}];

const CALL_PHP: &[CallCapability] = &[CallCapability {
    node_types: &[
        "function_call_expression",
        "member_call_expression",
        "scoped_call_expression",
    ],
    callee_fields: &["function", "name"],
    member_fields: &["name"],
}];

const CALL_BASH: &[CallCapability] = &[CallCapability {
    node_types: &["command"],
    callee_fields: &["name"],
    member_fields: &[],
}];

const CALL_LUA: &[CallCapability] = &[CallCapability {
    node_types: &["function_call"],
    callee_fields: &["name"],
    member_fields: &["field", "method"],
}];

const CALL_SCALA: &[CallCapability] = &[CallCapability {
    node_types: &["call_expression"],
    callee_fields: &["function"],
    member_fields: &["field"],
}];

const CALL_FIRST_CHILD: &[CallCapability] = &[CallCapability {
    node_types: &["call_expression"],
    callee_fields: &[],
    member_fields: &[],
}];

const CALL_SOLIDITY: &[CallCapability] = &[CallCapability {
    node_types: &["call_expression"],
    callee_fields: &["function"],
    member_fields: &["property"],
}];

const CALL_DART: &[CallCapability] = &[
    CallCapability {
        node_types: &["call_expression"],
        callee_fields: &["function"],
        member_fields: &["property"],
    },
    CallCapability {
        node_types: &["cascade_call_expression"],
        callee_fields: &["property", "function"],
        member_fields: &["property"],
    },
];

const CALL_ELIXIR: &[CallCapability] = &[CallCapability {
    node_types: &["call"],
    callee_fields: &["target"],
    member_fields: &["right"],
}];

const CALL_ELM: &[CallCapability] = &[CallCapability {
    node_types: &["function_call_expr"],
    callee_fields: &["target"],
    member_fields: &["name"],
}];

const CALL_OCAML: &[CallCapability] = &[
    CallCapability {
        node_types: &["application_expression"],
        callee_fields: &["function"],
        member_fields: &[],
    },
    CallCapability {
        node_types: &["method_invocation"],
        callee_fields: &["method"],
        member_fields: &[],
    },
];

const CALL_RESCRIPT: &[CallCapability] = &[CallCapability {
    node_types: &["call_expression"],
    callee_fields: &["function"],
    member_fields: &["property"],
}];

const CALL_ZIG: &[CallCapability] = &[CallCapability {
    node_types: &["call_expression"],
    callee_fields: &["function"],
    member_fields: &["member"],
}];

const GO_IMPORTS: &[ImportRule] = &[ImportRule {
    node_types: &["import_spec"],
    name: ImportName::Field("path"),
}];

const JAVA_IMPORTS: &[ImportRule] = &[ImportRule {
    node_types: &["import_declaration"],
    name: ImportName::Child(&["scoped_identifier", "identifier"]),
}];

const C_IMPORTS: &[ImportRule] = &[ImportRule {
    node_types: &["preproc_include", "preproc_import"],
    name: ImportName::Field("path"),
}];

const CSHARP_IMPORTS: &[ImportRule] = &[ImportRule {
    node_types: &["using_directive"],
    name: ImportName::Child(&["qualified_name", "identifier"]),
}];

const PHP_IMPORTS: &[ImportRule] = &[
    ImportRule {
        node_types: &["namespace_use_clause"],
        name: ImportName::Child(&["qualified_name", "name"]),
    },
    ImportRule {
        node_types: &[
            "require_expression",
            "require_once_expression",
            "include_expression",
            "include_once_expression",
        ],
        name: ImportName::FirstString(&["string", "encapsed_string"]),
    },
];

const BASH_IMPORTS: &[ImportRule] = &[ImportRule {
    node_types: &["command"],
    name: ImportName::CallString {
        callee_field: "name",
        names: &["source", "."],
        arg_kinds: &["word", "string", "raw_string"],
    },
}];

const LUA_IMPORTS: &[ImportRule] = &[ImportRule {
    node_types: &["function_call"],
    name: ImportName::CallString {
        callee_field: "name",
        names: &["require"],
        arg_kinds: &["string"],
    },
}];

const KOTLIN_IMPORTS: &[ImportRule] = &[ImportRule {
    node_types: &["import", "import_header"],
    name: ImportName::Child(&["qualified_identifier", "identifier"]),
}];

const SWIFT_IMPORTS: &[ImportRule] = &[ImportRule {
    node_types: &["import_declaration"],
    name: ImportName::Child(&["identifier", "simple_identifier"]),
}];

const SCALA_IMPORTS: &[ImportRule] = &[ImportRule {
    node_types: &["import_declaration"],
    name: ImportName::Declaration,
}];

const DART_IMPORTS: &[ImportRule] = &[ImportRule {
    node_types: &["import_specification"],
    name: ImportName::Field("uri"),
}];

const ZIG_IMPORTS: &[ImportRule] = &[ImportRule {
    node_types: &["builtin_function"],
    name: ImportName::CallString {
        callee_field: "",
        names: &["@import"],
        arg_kinds: &["string"],
    },
}];

const SOLIDITY_IMPORTS: &[ImportRule] = &[ImportRule {
    node_types: &["import_directive"],
    name: ImportName::Field("source"),
}];

const ELM_IMPORTS: &[ImportRule] = &[ImportRule {
    node_types: &["import_clause"],
    name: ImportName::Field("moduleName"),
}];

const CSS_IMPORTS: &[ImportRule] = &[ImportRule {
    node_types: &["import_statement"],
    name: ImportName::FirstString(&["string_value"]),
}];

const HTML_IMPORTS: &[ImportRule] = &[ImportRule {
    node_types: &["script_element", "element"],
    name: ImportName::HtmlAttribute,
}];

const MODE_C: ImportMode = ImportMode::Path(PathResolver {
    relative: &[""],
    suffix: &[""],
    dotted: false,
    default_relative: true,
});

const MODE_BASH: ImportMode = ImportMode::Path(PathResolver {
    relative: &[""],
    suffix: &[],
    dotted: false,
    default_relative: true,
});

const MODE_RUBY: ImportMode = ImportMode::Path(PathResolver {
    relative: &[".rb", ""],
    suffix: &[".rb"],
    dotted: false,
    default_relative: false,
});

const MODE_PHP: ImportMode = ImportMode::Path(PathResolver {
    relative: &[""],
    suffix: &[".php", ""],
    dotted: false,
    default_relative: false,
});

const MODE_LUA: ImportMode = ImportMode::Path(PathResolver {
    relative: &[],
    suffix: &[".lua", "/init.lua"],
    dotted: true,
    default_relative: false,
});

const MODE_JAVA: ImportMode = ImportMode::Path(PathResolver {
    relative: &[],
    suffix: &[".java"],
    dotted: true,
    default_relative: false,
});

const MODE_KOTLIN: ImportMode = ImportMode::Path(PathResolver {
    relative: &[],
    suffix: &[".kt", ".kts"],
    dotted: true,
    default_relative: false,
});

const MODE_ELM: ImportMode = ImportMode::Path(PathResolver {
    relative: &[],
    suffix: &[".elm"],
    dotted: true,
    default_relative: false,
});

const MODE_DART: ImportMode = ImportMode::Path(PathResolver {
    relative: &[""],
    suffix: &[],
    dotted: false,
    default_relative: true,
});

const MODE_FILE: ImportMode = ImportMode::Path(PathResolver {
    relative: &[""],
    suffix: &[],
    dotted: false,
    default_relative: true,
});

const fn code(
    id: &'static str,
    extensions: &'static [&'static str],
    grammar_file: &'static str,
) -> LanguageTable {
    LanguageTable {
        id,
        extensions,
        grammar_file,
        fact_profile: FactProfile::Code,
        declarations: &[],
        functions: CODE_FUNCTIONS,
        classes: CODE_CLASSES,
        imports: CODE_IMPORTS,
        calls: CODE_CALL_PATTERNS,
        relationships: &[],
        comments: COMMENTS,
        tests: &[],
        capabilities: Capabilities::tier2(),
    }
}

const fn data(
    id: &'static str,
    extensions: &'static [&'static str],
    grammar_file: &'static str,
) -> LanguageTable {
    LanguageTable {
        id,
        extensions,
        grammar_file,
        fact_profile: FactProfile::Data,
        declarations: DATA_DECLARATIONS,
        functions: &[],
        classes: &[],
        imports: &[],
        calls: &[],
        relationships: &[],
        comments: PLAIN_COMMENT,
        tests: &[],
        capabilities: Capabilities {
            profile: Some("data"),
            ..Capabilities::tier2()
        },
    }
}

const fn markup(
    id: &'static str,
    extensions: &'static [&'static str],
    grammar_file: &'static str,
) -> LanguageTable {
    LanguageTable {
        id,
        extensions,
        grammar_file,
        fact_profile: FactProfile::Markup,
        declarations: MARKUP_DECLARATIONS,
        functions: &[],
        classes: &[],
        imports: MARKUP_IMPORTS,
        calls: &[],
        relationships: &[],
        comments: PLAIN_COMMENT,
        tests: &[],
        capabilities: Capabilities {
            profile: Some("markup"),
            ..Capabilities::tier2()
        },
    }
}

const fn spec(
    id: &'static str,
    extensions: &'static [&'static str],
    grammar_file: &'static str,
) -> LanguageTable {
    LanguageTable {
        id,
        extensions,
        grammar_file,
        fact_profile: FactProfile::Specification,
        declarations: SPEC_DECLARATIONS,
        functions: &[],
        classes: &[],
        imports: &[],
        calls: &[],
        relationships: &[],
        comments: PLAIN_COMMENT,
        tests: &[],
        capabilities: Capabilities {
            profile: Some("specification"),
            ..Capabilities::tier2()
        },
    }
}

const fn with_calls(
    table: LanguageTable,
    call: &'static [CallCapability],
    imports: &'static [ImportRule],
    mode: ImportMode,
) -> LanguageTable {
    LanguageTable {
        imports,
        capabilities: Capabilities {
            call,
            imports: mode,
            ..table.capabilities
        },
        ..table
    }
}

const fn jslike(
    id: &'static str,
    extensions: &'static [&'static str],
    grammar_file: &'static str,
    dialect: Dialect,
    functions: &'static [FactPattern],
    type_labels: &'static [(&'static str, &'static [&'static str])],
) -> LanguageTable {
    LanguageTable {
        id,
        extensions,
        grammar_file,
        fact_profile: FactProfile::Code,
        declarations: &[],
        functions,
        classes: CLASS_PATTERN,
        imports: JS_IMPORTS,
        calls: CALL_PATTERN_FUNCTION,
        relationships: &[],
        comments: PLAIN_COMMENT,
        tests: &[],
        capabilities: Capabilities {
            tier: 1,
            strategy: Some(Strategy::JsLike),
            dialect: Some(dialect),
            call: CALL_JS,
            type_labels,
            profile: None,
            imports: ImportMode::Js,
        },
    }
}

/// Every table, in the legacy catalog's language order.
pub static TABLES: [LanguageTable; 36] = [
    with_calls(
        code("bash", &["sh", "bash"], "tree-sitter-bash.wasm"),
        CALL_BASH,
        BASH_IMPORTS,
        MODE_BASH,
    ),
    with_calls(
        code("c", &["c", "h"], "tree-sitter-c.wasm"),
        CALL_C,
        C_IMPORTS,
        MODE_C,
    ),
    with_calls(
        code("c_sharp", &["cs"], "tree-sitter-c_sharp.wasm"),
        CALL_CSHARP,
        CSHARP_IMPORTS,
        ImportMode::None,
    ),
    with_calls(
        code("cpp", &["cpp", "cc", "cxx", "hpp"], "tree-sitter-cpp.wasm"),
        CALL_C,
        C_IMPORTS,
        MODE_C,
    ),
    markup_with_imports(
        markup("css", &["css"], "tree-sitter-css.wasm"),
        CSS_IMPORTS,
        MODE_FILE,
    ),
    with_calls(
        code("dart", &["dart"], "tree-sitter-dart.wasm"),
        CALL_DART,
        DART_IMPORTS,
        MODE_DART,
    ),
    code("elisp", &["el"], "tree-sitter-elisp.wasm"),
    with_calls(
        code("elixir", &["ex", "exs"], "tree-sitter-elixir.wasm"),
        CALL_ELIXIR,
        CODE_IMPORTS,
        ImportMode::None,
    ),
    with_calls(
        code("elm", &["elm"], "tree-sitter-elm.wasm"),
        CALL_ELM,
        ELM_IMPORTS,
        MODE_ELM,
    ),
    markup(
        "embedded_template",
        &["erb"],
        "tree-sitter-embedded_template.wasm",
    ),
    with_calls(
        code("go", &["go"], "tree-sitter-go.wasm"),
        CALL_GO,
        GO_IMPORTS,
        ImportMode::None,
    ),
    markup_with_imports(
        markup("html", &["html", "htm"], "tree-sitter-html.wasm"),
        HTML_IMPORTS,
        MODE_FILE,
    ),
    with_calls(
        code("java", &["java"], "tree-sitter-java.wasm"),
        CALL_JAVA,
        JAVA_IMPORTS,
        MODE_JAVA,
    ),
    jslike(
        "javascript",
        &["cjs", "js", "jsx", "mjs"],
        "tree-sitter-javascript.wasm",
        Dialect::Js,
        JS_FUNCTIONS,
        &[],
    ),
    data("json", &["json"], "tree-sitter-json.wasm"),
    with_calls(
        code("kotlin", &["kt", "kts"], "tree-sitter-kotlin.wasm"),
        CALL_FIRST_CHILD,
        KOTLIN_IMPORTS,
        MODE_KOTLIN,
    ),
    with_calls(
        code("lua", &["lua"], "tree-sitter-lua.wasm"),
        CALL_LUA,
        LUA_IMPORTS,
        MODE_LUA,
    ),
    with_calls(
        code("objc", &["m", "mm"], "tree-sitter-objc.wasm"),
        CALL_C,
        C_IMPORTS,
        MODE_C,
    ),
    with_calls(
        code("ocaml", &["ml", "mli"], "tree-sitter-ocaml.wasm"),
        CALL_OCAML,
        CODE_IMPORTS,
        ImportMode::None,
    ),
    with_calls(
        code("php", &["php"], "tree-sitter-php.wasm"),
        CALL_PHP,
        PHP_IMPORTS,
        MODE_PHP,
    ),
    LanguageTable {
        id: "python",
        extensions: &["py"],
        grammar_file: "tree-sitter-python.wasm",
        fact_profile: FactProfile::Code,
        declarations: &[],
        functions: PY_FUNCTIONS,
        classes: PY_CLASSES,
        imports: PY_IMPORTS,
        calls: PY_CALL_PATTERNS,
        relationships: &[],
        comments: PLAIN_COMMENT,
        tests: &[],
        capabilities: Capabilities {
            tier: 1,
            strategy: Some(Strategy::Python),
            dialect: Some(Dialect::Python),
            call: CALL_PY,
            type_labels: &[],
            profile: None,
            imports: ImportMode::Python,
        },
    },
    spec("ql", &["ql"], "tree-sitter-ql.wasm"),
    with_calls(
        code("rescript", &["res", "resi"], "tree-sitter-rescript.wasm"),
        CALL_RESCRIPT,
        CODE_IMPORTS,
        ImportMode::None,
    ),
    LanguageTable {
        id: "ruby",
        extensions: &["rb"],
        grammar_file: "tree-sitter-ruby.wasm",
        fact_profile: FactProfile::Code,
        declarations: &[],
        functions: RUBY_FUNCTIONS,
        classes: RUBY_CLASSES,
        imports: RUBY_IMPORTS,
        calls: RUBY_CALL_PATTERNS,
        relationships: &[],
        comments: PLAIN_COMMENT,
        tests: &[],
        capabilities: Capabilities {
            call: CALL_RUBY,
            imports: MODE_RUBY,
            ..Capabilities::tier2()
        },
    },
    LanguageTable {
        id: "rust",
        extensions: &["rs"],
        grammar_file: "tree-sitter-rust.wasm",
        fact_profile: FactProfile::Code,
        declarations: &[],
        functions: RS_FUNCTIONS,
        classes: RS_CLASSES,
        imports: RS_IMPORTS,
        calls: CALL_PATTERN_FUNCTION,
        relationships: &[],
        comments: RS_COMMENTS,
        tests: &[],
        capabilities: Capabilities {
            tier: 1,
            strategy: Some(Strategy::Rust),
            dialect: Some(Dialect::Rust),
            call: CALL_RS,
            type_labels: &[],
            profile: None,
            imports: ImportMode::Rust,
        },
    },
    with_calls(
        code("scala", &["scala", "sc"], "tree-sitter-scala.wasm"),
        CALL_SCALA,
        SCALA_IMPORTS,
        ImportMode::None,
    ),
    with_calls(
        code("solidity", &["sol"], "tree-sitter-solidity.wasm"),
        CALL_SOLIDITY,
        SOLIDITY_IMPORTS,
        MODE_FILE,
    ),
    with_calls(
        code("swift", &["swift"], "tree-sitter-swift.wasm"),
        CALL_FIRST_CHILD,
        SWIFT_IMPORTS,
        ImportMode::None,
    ),
    spec("systemrdl", &["rdl"], "tree-sitter-systemrdl.wasm"),
    spec("tlaplus", &["tla"], "tree-sitter-tlaplus.wasm"),
    data("toml", &["toml"], "tree-sitter-toml.wasm"),
    jslike(
        "tsx",
        &["tsx"],
        "tree-sitter-tsx.wasm",
        Dialect::Ts,
        TS_FUNCTIONS,
        TS_TYPE_LABELS,
    ),
    jslike(
        "typescript",
        &["cts", "mts", "ts"],
        "tree-sitter-typescript.wasm",
        Dialect::Ts,
        TS_FUNCTIONS,
        TS_TYPE_LABELS,
    ),
    markup("vue", &["vue"], "tree-sitter-vue.wasm"),
    data("yaml", &["yaml", "yml"], "tree-sitter-yaml.wasm"),
    with_calls(
        code("zig", &["zig"], "tree-sitter-zig.wasm"),
        CALL_ZIG,
        ZIG_IMPORTS,
        MODE_FILE,
    ),
];

const fn markup_with_imports(
    table: LanguageTable,
    imports: &'static [ImportRule],
    mode: ImportMode,
) -> LanguageTable {
    LanguageTable {
        imports,
        capabilities: Capabilities {
            imports: mode,
            ..table.capabilities
        },
        ..table
    }
}

/// The table for a language id, or `None` when no table is declared for it.
pub fn table_for(language: &str) -> Option<&'static LanguageTable> {
    TABLES.iter().find(|table| table.id == language)
}

/// The table that declares an extension, as the legacy catalog's `extensions` did.
pub fn table_for_extension(extension: &str) -> Option<&'static LanguageTable> {
    let extension = extension.to_ascii_lowercase();
    TABLES
        .iter()
        .find(|table| table.extensions.contains(&extension.as_str()))
}

impl LanguageTable {
    /// The first label the table gives a node kind of its declaration, function or class
    /// patterns, with the kind of node the walker emits for it.
    pub fn pattern_for(&self, kind: &str) -> Option<(&'static FactPattern, bool)> {
        self.functions
            .iter()
            .find(|pattern| pattern.node_types.contains(&kind))
            .map(|pattern| (pattern, false))
            .or_else(|| {
                self.classes
                    .iter()
                    .find(|pattern| pattern.node_types.contains(&kind))
                    .map(|pattern| (pattern, true))
            })
            .or_else(|| {
                self.declarations
                    .iter()
                    .find(|pattern| pattern.node_types.contains(&kind))
                    .map(|pattern| (pattern, false))
            })
    }

    /// The labels the table gives a TypeScript type declaration kind, when it declares any.
    pub fn type_labels_for(&self, kind: &str) -> Option<&'static [&'static str]> {
        self.capabilities
            .type_labels
            .iter()
            .find(|(candidate, _)| *candidate == kind)
            .map(|(_, labels)| *labels)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_language_has_one_table() {
        assert_eq!(TABLES.len(), 36);
        let mut ids: Vec<&str> = TABLES.iter().map(|table| table.id).collect();
        ids.sort_unstable();
        ids.dedup();
        assert_eq!(ids.len(), 36);
    }

    #[test]
    fn tier_one_languages_declare_a_strategy_and_calls() {
        for id in ["javascript", "typescript", "tsx", "python", "rust"] {
            let table = table_for(id).expect("table");
            assert_eq!(table.capabilities.tier, 1);
            assert!(table.capabilities.strategy.is_some());
            assert!(!table.capabilities.call.is_empty());
        }
    }

    #[test]
    fn data_and_markup_profiles_declare_no_calls() {
        for id in ["json", "yaml", "toml", "html", "css", "ql", "tlaplus"] {
            let table = table_for(id).expect("table");
            assert!(table.capabilities.call.is_empty());
            assert!(table.calls.is_empty());
        }
    }

    #[test]
    fn extensions_find_their_table() {
        assert_eq!(
            table_for_extension("RS").map(|table| table.id),
            Some("rust")
        );
        assert_eq!(
            table_for_extension("mts").map(|table| table.id),
            Some("typescript")
        );
        assert!(table_for_extension("unknown").is_none());
    }
}
