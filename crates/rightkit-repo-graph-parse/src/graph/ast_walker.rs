//! Table-driven AST walk and the edges it derives.
//!
//! Port of `blueprint/src/graph/generic-ast-walker.mjs` and the edge assembly of
//! `treesitter-provider.mjs`. One walk over a parsed file emits the symbols (the crate's
//! declaration-kind list extended by the language table's function, class and declaration
//! patterns), the import statements the table names, the call sites inside each function-like
//! symbol, the JavaScript constants that hold a path-shaped string and the type-membership links.
//! [`derive_edges`] turns those into DEFINES, IMPORTS, CALLS, TESTS and CONFIGURES edges with the
//! confidence tier each was actually resolved at.

use super::language_tables::{
    CallCapability, FactProfile, ImportMode, ImportName, LanguageTable, NamePattern, PathResolver,
};
use super::{
    declarator_name, edge_record, fallback_declaration_name, import_edge, normalize_path,
    symbol_node, ConfidenceTier, FileRecord, GraphError, SymbolSpan, NON_CALL_KEYWORDS,
};
use crate::api::CancellationToken;
use crate::model::{GraphEdge, GraphNode};
use serde_json::{json, Value};
use std::cell::{OnceCell, RefCell};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::sync::LazyLock;
use tree_sitter::Node;

const MAX_DEPTH: usize = 1_500;
const MAX_LITERAL_DEPTH: usize = 4;

/// The crate's declaration node kinds, the union the walker always treats as symbols.
const DECLARATION_KINDS: &[&str] = &[
    "function_declaration",
    "function_definition",
    "function_item",
    "function_signature",
    "method_definition",
    "method_declaration",
    "class_declaration",
    "abstract_class_declaration",
    "class_definition",
    "class",
    "struct_item",
    "enum_item",
    "trait_item",
    "interface_declaration",
    "type_alias_declaration",
    "type_spec",
    "struct_specifier",
    "enum_specifier",
    "union_specifier",
    "namespace_definition",
    "interface_body",
    "module",
    "singleton_method",
    "method",
    "function_definition_statement",
    "object_declaration",
    "protocol_declaration",
    "typealias_declaration",
    "object_definition",
    "trait_definition",
    "enum_definition",
    "val_definition",
    "var_definition",
    "enum_declaration",
    "mixin_declaration",
    "extension_declaration",
    "typedef",
    "class_interface",
    "class_implementation",
    "value_definition",
    "module_definition",
    "struct_declaration",
    "union_declaration",
    "error_set_declaration",
    "test_declaration",
    "opaque_declaration",
    "type_declaration",
    "value_declaration",
    "macro_definition",
    "type_binding",
    "module_binding",
    "component_named_def",
    "operator_definition",
    "contract_declaration",
    "rule_set",
    "keyframes_statement",
    "element",
    "pair",
    "block_mapping_pair",
];

static DECLARATIONS: LazyLock<HashSet<&'static str>> =
    LazyLock::new(|| DECLARATION_KINDS.iter().copied().collect());

/// One import statement the walk found: the specifier as written and where it stands.
#[derive(Debug, Clone)]
pub struct RawImport {
    pub specifier: String,
    pub kind: Option<&'static str>,
    pub start_line: usize,
    pub end_line: usize,
}

/// A JavaScript constant whose initialiser holds a string literal.
#[derive(Debug, Clone)]
pub struct RawConfigure {
    pub symbol_id: String,
    pub literal: String,
    pub start_line: usize,
    pub end_line: usize,
}

/// A symbol that owns members: a class-like declaration or the type an `impl` block extends.
#[derive(Debug, Clone)]
pub struct DefinesLink {
    pub owner: String,
    pub member: String,
    pub start_line: usize,
    pub end_line: usize,
}

/// A function-like symbol and the subtree its calls are read from.
#[derive(Debug, Clone)]
pub struct CallSite<'t> {
    pub symbol_id: String,
    pub name: String,
    pub start: Node<'t>,
    pub decl_id: usize,
    pub is_test: bool,
    pub skip_root: bool,
}

/// Everything one walk of a parsed file produced.
#[derive(Debug, Default)]
pub struct AstWalk<'t> {
    pub nodes: Vec<GraphNode>,
    pub sites: Vec<CallSite<'t>>,
    pub defines: Vec<DefinesLink>,
    pub imports: Vec<RawImport>,
    pub configures: Vec<RawConfigure>,
}

struct LabelFlags {
    is_class: bool,
    builtin: bool,
}

#[derive(Clone, Default)]
struct Scope {
    name: Option<String>,
    owner: Option<String>,
}

fn text<'s>(node: Node<'_>, source: &'s str) -> Option<&'s str> {
    node.utf8_text(source.as_bytes()).ok()
}

fn strip(value: &str) -> String {
    let trimmed = value.trim();
    let trimmed = trimmed
        .strip_prefix(|c: char| matches!(c, '`' | '\'' | '"'))
        .unwrap_or(trimmed);
    let trimmed = trimmed
        .strip_suffix(|c: char| matches!(c, '`' | '\'' | '"'))
        .unwrap_or(trimmed);
    trimmed.to_owned()
}

fn contains_word(haystack: &str, word: &str) -> bool {
    haystack.match_indices(word).any(|(index, _)| {
        let before = haystack[..index].chars().next_back();
        let after = haystack[index + word.len()..].chars().next();
        let boundary = |c: Option<char>| !c.is_some_and(|c| c.is_alphanumeric() || c == '_');
        boundary(before) && boundary(after)
    })
}

fn pattern_name(node: Node<'_>, pattern: &NamePattern, source: &str) -> Option<String> {
    if let Some(field) = pattern.field {
        if let Some(named) = node.child_by_field_name(field) {
            return text(named, source).map(str::to_owned);
        }
    }
    let mut cursor = node.walk();
    for child in node.named_children(&mut cursor) {
        if pattern.node_types.contains(&child.kind()) {
            return text(child, source).map(str::to_owned);
        }
    }
    None
}

fn nested_literal(node: Node<'_>, source: &str, depth: usize) -> Option<String> {
    if depth > MAX_LITERAL_DEPTH {
        return None;
    }
    if matches!(node.kind(), "string" | "template_string") {
        let literal = strip(text(node, source)?);
        return (!literal.is_empty()).then_some(literal);
    }
    let mut cursor = node.walk();
    for child in node.named_children(&mut cursor) {
        if let Some(found) = nested_literal(child, source, depth + 1) {
            return Some(found);
        }
    }
    None
}

fn first_descendant_of<'t>(
    node: Node<'t>,
    kinds: &[&str],
    skip: Option<usize>,
    depth: usize,
) -> Option<Node<'t>> {
    if depth > 4 {
        return None;
    }
    let mut cursor = node.walk();
    for child in node.named_children(&mut cursor) {
        if skip == Some(child.id()) {
            continue;
        }
        if kinds.contains(&child.kind()) {
            return Some(child);
        }
        if let Some(found) = first_descendant_of(child, kinds, skip, depth + 1) {
            return Some(found);
        }
    }
    None
}

fn html_attribute(node: Node<'_>, source: &str) -> Option<String> {
    let mut cursor = node.walk();
    let tag = node
        .named_children(&mut cursor)
        .find(|child| matches!(child.kind(), "start_tag" | "self_closing_tag"))?;
    let mut tag_cursor = tag.walk();
    let children: Vec<Node<'_>> = tag.named_children(&mut tag_cursor).collect();
    let tag_name = children
        .iter()
        .find(|child| child.kind() == "tag_name")
        .and_then(|child| text(*child, source))?
        .to_ascii_lowercase();
    let wanted = match (node.kind(), tag_name.as_str()) {
        ("script_element", "script") => "src",
        ("element", "link") => "href",
        _ => return None,
    };
    for attribute in children.iter().filter(|child| child.kind() == "attribute") {
        let mut attr_cursor = attribute.walk();
        let parts: Vec<Node<'_>> = attribute.named_children(&mut attr_cursor).collect();
        let named = parts
            .iter()
            .find(|part| part.kind() == "attribute_name")
            .and_then(|part| text(*part, source));
        if named.map(str::to_ascii_lowercase).as_deref() != Some(wanted) {
            continue;
        }
        let value = parts.iter().find_map(|part| match part.kind() {
            "attribute_value" => text(*part, source).map(str::to_owned),
            "quoted_attribute_value" => text(*part, source).map(strip),
            _ => None,
        })?;
        let value = value.trim().to_owned();
        let external = value.starts_with("http:")
            || value.starts_with("https:")
            || value.starts_with("//")
            || value.starts_with("data:")
            || value.starts_with('#');
        return (!value.is_empty() && !external).then_some(value);
    }
    None
}

fn inside_inline_mod(node: Node<'_>) -> bool {
    let mut parent = node.parent();
    while let Some(ancestor) = parent {
        if ancestor.kind() == "mod_item" {
            return true;
        }
        parent = ancestor.parent();
    }
    false
}

fn import_specifiers(
    node: Node<'_>,
    name: ImportName,
    source: &str,
    language: &str,
) -> Vec<(String, Option<&'static str>)> {
    let mut found: Vec<(String, Option<&'static str>)> = Vec::new();
    match name {
        ImportName::Field(field) => {
            if let Some(value) = node
                .child_by_field_name(field)
                .and_then(|named| text(named, source))
            {
                found.push((strip(value), None));
            }
        }
        ImportName::Child(kinds) => {
            let mut cursor = node.walk();
            let child = node
                .named_children(&mut cursor)
                .find(|child| kinds.contains(&child.kind()));
            if let Some(value) = child.and_then(|child| text(child, source)) {
                found.push((strip(value), None));
            }
        }
        ImportName::Declaration => {
            if let Some(value) = text(node, source) {
                let body = value
                    .trim()
                    .split_once(char::is_whitespace)
                    .map(|(_, rest)| rest)
                    .unwrap_or("");
                found.push((body.trim().trim_end_matches(';').trim().to_owned(), None));
            }
        }
        ImportName::CallString {
            callee_field,
            names,
            arg_kinds,
        } => {
            let callee = if callee_field.is_empty() {
                node.named_child(0)
            } else {
                node.child_by_field_name(callee_field)
            };
            if let Some(callee) = callee {
                let callee_text = text(callee, source).map(str::trim).unwrap_or("");
                if names.contains(&callee_text) {
                    if let Some(argument) =
                        first_descendant_of(node, arg_kinds, Some(callee.id()), 0)
                    {
                        if let Some(value) = text(argument, source) {
                            let kind = (callee_text == "require_relative").then_some("relative");
                            found.push((strip(value), kind));
                        }
                    }
                }
            }
        }
        ImportName::FirstString(kinds) => {
            if let Some(value) =
                first_descendant_of(node, kinds, None, 0).and_then(|child| text(child, source))
            {
                found.push((strip(value), None));
            }
        }
        ImportName::PythonImport => {
            let mut cursor = node.walk();
            for child in node.children_by_field_name("name", &mut cursor) {
                let module = if child.kind() == "aliased_import" {
                    child.child_by_field_name("name")
                } else {
                    Some(child)
                };
                if let Some(value) = module.and_then(|module| text(module, source)) {
                    found.push((value.trim().to_owned(), None));
                }
            }
        }
        ImportName::RustUse => {
            if let Some(value) = node
                .child_by_field_name("argument")
                .and_then(|argument| text(argument, source))
            {
                let collapsed = value.split_whitespace().collect::<Vec<_>>().join(" ");
                found.push((
                    collapsed,
                    Some(if inside_inline_mod(node) {
                        "use_inline"
                    } else {
                        "use"
                    }),
                ));
            }
        }
        ImportName::RustMod => {
            if node.child_by_field_name("body").is_none() {
                if let Some(value) = node
                    .child_by_field_name("name")
                    .and_then(|named| text(named, source))
                {
                    found.push((
                        value.to_owned(),
                        Some(if inside_inline_mod(node) {
                            "mod_inline"
                        } else {
                            "mod"
                        }),
                    ));
                }
            }
        }
        ImportName::RustExternCrate => {
            if let Some(value) = node
                .child_by_field_name("name")
                .and_then(|named| text(named, source))
            {
                found.push((value.to_owned(), Some("extern_crate")));
            }
        }
        ImportName::HtmlAttribute => {
            if let Some(value) = html_attribute(node, source) {
                found.push((value, None));
            }
        }
    }
    found.retain(|(specifier, _)| !specifier.is_empty() && !specifier.starts_with('<'));
    if language == "python" {
        for (specifier, kind) in &mut found {
            if specifier.starts_with('.') {
                *kind = Some("relative");
            }
        }
    }
    found
}

fn is_identifier_kind(kind: &str) -> bool {
    matches!(
        kind,
        "identifier"
            | "field_identifier"
            | "property_identifier"
            | "type_identifier"
            | "simple_identifier"
            | "name"
            | "constant"
            | "word"
            | "command_name"
            | "shorthand_property_identifier"
            | "private_property_identifier"
            | "package_identifier"
            | "namespace_identifier"
            | "operator_identifier"
            | "lower_case_identifier"
            | "value_name"
            | "method_name"
            | "value_identifier"
    )
}

fn valid_identifier(value: &str, allow_dash: bool) -> Option<String> {
    let value = value.trim();
    let mut chars = value.chars();
    let first = chars.next()?;
    if !(first.is_alphabetic() || first == '_' || first == '$') {
        return None;
    }
    chars
        .all(|c| c.is_alphanumeric() || c == '_' || c == '$' || (allow_dash && c == '-'))
        .then(|| value.to_owned())
}

fn leaf_name(node: Node<'_>, members: &[&str], source: &str, depth: usize) -> Option<String> {
    if depth > 4 {
        return None;
    }
    if is_identifier_kind(node.kind()) {
        return valid_identifier(text(node, source)?, node.kind() == "command_name");
    }
    for field in members {
        if let Some(member) = node.child_by_field_name(field) {
            return leaf_name(member, members, source, depth + 1);
        }
    }
    let mut cursor = node.walk();
    let children: Vec<Node<'_>> = node.named_children(&mut cursor).collect();
    let last = children.into_iter().rev().find(|child| {
        let kind = child.kind();
        !kind.contains("argument") && !kind.contains("type_parameters")
    })?;
    leaf_name(last, members, source, depth + 1)
}

fn callee_name(node: Node<'_>, capability: &CallCapability, source: &str) -> Option<String> {
    let callee = capability
        .callee_fields
        .iter()
        .find_map(|field| node.child_by_field_name(field))
        .or_else(|| {
            if capability.callee_fields.is_empty() {
                node.named_child(0)
            } else {
                None
            }
        })?;
    leaf_name(callee, capability.member_fields, source, 0)
}

struct Walker<'a, 't> {
    source: &'a str,
    file: &'a FileRecord,
    language: &'a str,
    table: Option<&'static LanguageTable>,
    cancellation: &'a CancellationToken,
    out: AstWalk<'t>,
    counts: HashMap<String, usize>,
    clauses: HashMap<String, String>,
}

/// Walk a parsed file once and collect its symbols, imports, call sites and constants.
pub fn walk<'t>(
    root: Node<'t>,
    source: &str,
    file: &FileRecord,
    language: &str,
    cancellation: &CancellationToken,
) -> Result<AstWalk<'t>, GraphError> {
    let mut walker = Walker {
        source,
        file,
        language,
        table: super::language_tables::table_for(language),
        cancellation,
        out: AstWalk::default(),
        counts: HashMap::new(),
        clauses: HashMap::new(),
    };
    walker.visit(root, &Scope::default(), 0)?;
    Ok(walker.out)
}

impl<'a, 't> Walker<'a, 't> {
    fn is_js(&self) -> bool {
        matches!(self.language, "javascript" | "typescript" | "tsx")
    }

    fn calls_enabled(&self) -> bool {
        self.table.is_some_and(|table| {
            table.fact_profile == FactProfile::Code && !table.capabilities.call.is_empty()
        })
    }

    fn visit(&mut self, node: Node<'t>, scope: &Scope, depth: usize) -> Result<(), GraphError> {
        if self.cancellation.is_cancelled() {
            return Err(GraphError::Cancelled);
        }
        if depth > MAX_DEPTH {
            return Ok(());
        }
        let kind = node.kind();
        self.collect_imports(node, kind);
        if self.language == "rust" && kind == "impl_item" {
            let inner = self.impl_scope(node);
            return self.visit_children(node, &inner, depth);
        }
        if self.is_js() && scope.name.is_none() {
            if matches!(kind, "lexical_declaration" | "variable_declaration")
                && self.at_top_level(node)
            {
                return self.visit_js_variables(node, depth);
            }
            if kind == "expression_statement" {
                self.visit_js_test(node);
            }
        }
        match self.declare(node, kind, scope) {
            Some(next) => self.visit_children(node, &next, depth),
            None => self.visit_children(node, scope, depth),
        }
    }

    fn visit_children(
        &mut self,
        node: Node<'t>,
        scope: &Scope,
        depth: usize,
    ) -> Result<(), GraphError> {
        let mut cursor = node.walk();
        for child in node.named_children(&mut cursor) {
            self.visit(child, scope, depth + 1)?;
        }
        Ok(())
    }

    fn at_top_level(&self, node: Node<'t>) -> bool {
        let Some(parent) = node.parent() else {
            return false;
        };
        match parent.kind() {
            "program" => true,
            "export_statement" => parent
                .parent()
                .is_some_and(|grandparent| grandparent.kind() == "program"),
            _ => false,
        }
    }

    fn collect_imports(&mut self, node: Node<'t>, kind: &str) {
        let Some(table) = self.table else {
            return;
        };
        for rule in table.imports {
            if !rule.node_types.contains(&kind) {
                continue;
            }
            for (specifier, import_kind) in
                import_specifiers(node, rule.name, self.source, self.language)
            {
                self.out.imports.push(RawImport {
                    specifier,
                    kind: import_kind,
                    start_line: node.start_position().row + 1,
                    end_line: node.end_position().row + 1,
                });
            }
        }
    }

    fn unique_qualified(&mut self, base: String, node: Node<'t>) -> String {
        let count = self.counts.entry(base.clone()).or_insert(0);
        *count += 1;
        let seen = *count;
        if seen == 1 {
            base
        } else {
            format!("{base}#{}-{seen}", node.start_position().row + 1)
        }
    }

    fn emit(
        &mut self,
        node: Node<'t>,
        name: &str,
        qualified_base: String,
        kind: &str,
        labels: &[String],
        scope: &Scope,
    ) -> (String, String) {
        let qualified = self.unique_qualified(qualified_base, node);
        let start = node.start_position().row + 1;
        let end = node.end_position().row + 1;
        let symbol = symbol_node(
            self.file,
            SymbolSpan {
                kind,
                name,
                qualified: &qualified,
                start,
                end,
            },
            labels,
            "tree-sitter",
            ConfidenceTier::ExactResolution,
        );
        let id = symbol.id.clone();
        self.out.nodes.push(symbol);
        if let Some(owner) = &scope.owner {
            self.out.defines.push(DefinesLink {
                owner: owner.clone(),
                member: id.clone(),
                start_line: start,
                end_line: end,
            });
        }
        (id, qualified)
    }

    fn register_site(
        &mut self,
        symbol_id: &str,
        name: &str,
        decl: Node<'t>,
        body: Node<'t>,
        is_test: bool,
        skip_root: bool,
    ) {
        if !self.calls_enabled() {
            return;
        }
        self.out.sites.push(CallSite {
            symbol_id: symbol_id.to_owned(),
            name: name.to_owned(),
            start: body,
            decl_id: decl.id(),
            is_test,
            skip_root,
        });
    }

    fn impl_scope(&self, node: Node<'t>) -> Scope {
        let raw = node
            .child_by_field_name("type")
            .and_then(|named| text(named, self.source))
            .unwrap_or("");
        let head = raw
            .trim_start_matches(|c: char| c == '&' || c == '*' || c.is_whitespace())
            .trim_start_matches("dyn ")
            .split('<')
            .next()
            .unwrap_or("");
        let name = head.rsplit("::").next().unwrap_or("").trim().to_owned();
        if name.is_empty() {
            return Scope::default();
        }
        Scope {
            owner: Some(format!("symbol:{}::{name}", self.file.path)),
            name: Some(name),
        }
    }

    fn has_test_attribute(&self, node: Node<'t>) -> bool {
        let mut previous = node.prev_named_sibling();
        while let Some(sibling) = previous {
            let kind = sibling.kind();
            if kind == "attribute_item" {
                if text(sibling, self.source)
                    .is_some_and(|attribute| contains_word(attribute, "test"))
                {
                    return true;
                }
            } else if !kind.ends_with("comment") {
                break;
            }
            previous = sibling.prev_named_sibling();
        }
        false
    }

    fn labels_for(
        &self,
        node: Node<'t>,
        kind: &str,
        name: &str,
        scope: &Scope,
        flags: LabelFlags,
        pattern: Option<(&'static super::language_tables::FactPattern, bool)>,
    ) -> Vec<String> {
        let LabelFlags { is_class, builtin } = flags;
        let own = |labels: &[&str]| -> Vec<String> {
            labels.iter().map(|label| (*label).to_owned()).collect()
        };
        if let Some(labels) = self.table.and_then(|table| table.type_labels_for(kind)) {
            return own(labels);
        }
        if let Some((found, _)) = pattern {
            let non_code = self
                .table
                .is_some_and(|table| table.fact_profile != FactProfile::Code);
            if (non_code || !builtin) && !found.labels.is_empty() {
                return own(found.labels);
            }
        }
        match (self.language, kind) {
            ("rust", "struct_item") => return own(&["Class", "Struct"]),
            ("rust", "enum_item") => return own(&["Class", "Enum"]),
            ("rust", "trait_item") => return own(&["Class", "Trait"]),
            ("rust", "function_item") if self.has_test_attribute(node) => {
                return own(&["Test"]);
            }
            ("python", "function_definition")
                if scope.name.is_none() && name.starts_with("test_") =>
            {
                return own(&["Test"]);
            }
            _ => {}
        }
        if is_class {
            own(&["Class"])
        } else if scope.name.is_some() || kind == "method_definition" {
            own(&["Method"])
        } else {
            own(&["Function"])
        }
    }

    fn declare(&mut self, node: Node<'t>, kind: &str, scope: &Scope) -> Option<Scope> {
        match (self.language, kind) {
            ("elixir", "call") => return self.declare_elixir(node, scope),
            ("rescript", "let_binding") => return self.declare_rescript(node, scope),
            _ => {}
        }
        let builtin = DECLARATIONS.contains(kind);
        let pattern = self.table.and_then(|table| table.pattern_for(kind));
        let typed = self
            .table
            .and_then(|table| table.type_labels_for(kind))
            .is_some();
        if !builtin && pattern.is_none() && !typed {
            return None;
        }
        let strip_names = self
            .table
            .is_some_and(|table| table.fact_profile != FactProfile::Code);
        let name = node
            .child_by_field_name("name")
            .and_then(|named| text(named, self.source))
            .map(str::to_owned)
            .or_else(|| {
                if matches!(kind, "function_definition" | "declaration") {
                    declarator_name(node, self.source)
                } else {
                    None
                }
            })
            .or_else(|| fallback_declaration_name(self.language, kind, node, self.source))
            .or_else(|| {
                pattern.and_then(|(found, _)| {
                    pattern_name(node, &found.name, self.source).map(|raw| {
                        if strip_names {
                            strip(&raw)
                        } else {
                            raw
                        }
                    })
                })
            });
        let name = name.filter(|value| !value.is_empty())?;
        let is_class = (builtin
            && (kind.contains("class")
                || kind.contains("struct")
                || kind.contains("enum")
                || kind.contains("trait")
                || kind.contains("interface")
                || kind.contains("contract")
                || matches!(
                    kind,
                    "type_spec"
                        | "namespace_definition"
                        | "module"
                        | "type_binding"
                        | "component_named_def"
                )))
            || pattern.is_some_and(|(_, class)| class);
        let labels = self.labels_for(
            node,
            kind,
            &name,
            scope,
            LabelFlags { is_class, builtin },
            pattern,
        );
        let base = match &scope.name {
            Some(parent) => format!("{parent}.{name}"),
            None => name.clone(),
        };
        let (id, qualified) = self.emit(
            node,
            &name,
            base,
            if is_class { "class" } else { "symbol" },
            &labels,
            scope,
        );
        let function_like = !is_class
            && labels
                .iter()
                .any(|label| matches!(label.as_str(), "Function" | "Method" | "Test"));
        if function_like {
            let body = node
                .child_by_field_name("body")
                .or_else(|| {
                    (self.language == "dart" && kind == "function_signature")
                        .then(|| dart_body(node))
                        .flatten()
                })
                .unwrap_or(node);
            let is_test = labels.iter().any(|label| label == "Test");
            self.register_site(&id, &name, node, body, is_test, false);
        }
        Some(Scope {
            name: Some(qualified),
            owner: is_class.then_some(id),
        })
    }

    fn elixir_function_name(&self, head: Node<'t>, depth: usize) -> Option<String> {
        if depth > 3 {
            return None;
        }
        match head.kind() {
            "identifier" => text(head, self.source)
                .map(|name| name.trim().to_owned())
                .filter(|name| !name.is_empty()),
            "call" => {
                let target = head.child_by_field_name("target")?;
                if target.kind() != "identifier" {
                    return None;
                }
                text(target, self.source)
                    .map(|name| name.trim().to_owned())
                    .filter(|name| !name.is_empty())
            }
            "binary_operator" => {
                let operator = head.child_by_field_name("operator")?;
                if text(operator, self.source) != Some("when") {
                    return None;
                }
                let left = head.child_by_field_name("left")?;
                self.elixir_function_name(left, depth + 1)
            }
            _ => None,
        }
    }

    fn declare_elixir(&mut self, node: Node<'t>, scope: &Scope) -> Option<Scope> {
        let target = node.child_by_field_name("target")?;
        if target.kind() != "identifier" {
            return None;
        }
        let keyword = text(target, self.source)?;
        let is_module = keyword == "defmodule";
        let is_function = matches!(keyword, "def" | "defp" | "defmacro" | "defmacrop");
        if !is_module && !is_function {
            return None;
        }
        let mut cursor = node.walk();
        let arguments = node
            .named_children(&mut cursor)
            .find(|child| child.kind() == "arguments")?;
        let mut inner = arguments.walk();
        let head = arguments.named_children(&mut inner).next()?;
        if is_module {
            if head.kind() != "alias" {
                return None;
            }
            let name = text(head, self.source)?.trim().to_owned();
            if name.is_empty() {
                return None;
            }
            let base = match &scope.name {
                Some(parent) => format!("{parent}.{name}"),
                None => name.clone(),
            };
            let labels = vec!["Class".to_owned()];
            let (id, qualified) = self.emit(node, &name, base, "class", &labels, scope);
            return Some(Scope {
                name: Some(qualified),
                owner: Some(id),
            });
        }
        let name = self.elixir_function_name(head, 0)?;
        let base = match &scope.name {
            Some(parent) => format!("{parent}.{name}"),
            None => name.clone(),
        };
        let body = {
            let mut body_cursor = node.walk();
            let found = node
                .named_children(&mut body_cursor)
                .find(|child| child.kind() == "do_block");
            found.unwrap_or(node)
        };
        if let Some(first) = self.clauses.get(&base).cloned() {
            self.register_site(&first, &name, node, body, false, false);
            return Some(Scope {
                name: Some(base),
                owner: None,
            });
        }
        let labels = vec![(if scope.owner.is_some() {
            "Method"
        } else {
            "Function"
        })
        .to_owned()];
        let (id, qualified) = self.emit(node, &name, base.clone(), "symbol", &labels, scope);
        self.clauses.insert(base, id.clone());
        self.register_site(&id, &name, node, body, false, false);
        Some(Scope {
            name: Some(qualified),
            owner: None,
        })
    }

    fn declare_rescript(&mut self, node: Node<'t>, scope: &Scope) -> Option<Scope> {
        let pattern = node.child_by_field_name("pattern")?;
        if pattern.kind() != "value_identifier" {
            return None;
        }
        let function = node.child_by_field_name("body")?;
        if function.kind() != "function" {
            return None;
        }
        let name = text(pattern, self.source)?.trim().to_owned();
        if name.is_empty() {
            return None;
        }
        let base = match &scope.name {
            Some(parent) => format!("{parent}.{name}"),
            None => name.clone(),
        };
        let labels = vec![(if scope.name.is_some() {
            "Method"
        } else {
            "Function"
        })
        .to_owned()];
        let (id, qualified) = self.emit(node, &name, base, "symbol", &labels, scope);
        let body = function.child_by_field_name("body").unwrap_or(function);
        self.register_site(&id, &name, node, body, false, false);
        Some(Scope {
            name: Some(qualified),
            owner: None,
        })
    }

    fn visit_js_variables(&mut self, node: Node<'t>, depth: usize) -> Result<(), GraphError> {
        let mut cursor = node.walk();
        let declarators: Vec<Node<'t>> = node
            .named_children(&mut cursor)
            .filter(|child| child.kind() == "variable_declarator")
            .collect();
        for declarator in declarators {
            let name_node = declarator.child_by_field_name("name");
            let value = declarator.child_by_field_name("value");
            let (Some(name_node), Some(value)) = (name_node, value) else {
                self.visit_children(declarator, &Scope::default(), depth)?;
                continue;
            };
            let name = match (name_node.kind(), text(name_node, self.source)) {
                ("identifier", Some(raw)) => raw.to_owned(),
                _ => {
                    self.visit_children(declarator, &Scope::default(), depth)?;
                    continue;
                }
            };
            let function_value = matches!(
                value.kind(),
                "arrow_function" | "function_expression" | "function" | "generator_function"
            );
            let labels = vec![(if function_value {
                "Function"
            } else {
                "Constant"
            })
            .to_owned()];
            let (id, qualified) = self.emit(
                node,
                &name,
                name.clone(),
                "symbol",
                &labels,
                &Scope::default(),
            );
            let inner = Scope {
                name: Some(qualified),
                owner: None,
            };
            if function_value {
                let body = value.child_by_field_name("body").unwrap_or(value);
                self.register_site(&id, &name, value, body, false, false);
            } else if let Some(literal) = nested_literal(value, self.source, 0) {
                self.out.configures.push(RawConfigure {
                    symbol_id: id,
                    literal,
                    start_line: node.start_position().row + 1,
                    end_line: node.end_position().row + 1,
                });
            }
            self.visit(value, &inner, depth + 1)?;
        }
        Ok(())
    }

    fn visit_js_test(&mut self, node: Node<'t>) {
        let Some(call) = node.named_child(0) else {
            return;
        };
        if call.kind() != "call_expression" {
            return;
        }
        let callee = call
            .child_by_field_name("function")
            .and_then(|named| text(named, self.source))
            .map(str::trim);
        if !matches!(callee, Some("test") | Some("it")) {
            return;
        }
        let Some(first) = call
            .child_by_field_name("arguments")
            .and_then(|arguments| arguments.named_child(0))
        else {
            return;
        };
        let label = text(first, self.source).map(strip).unwrap_or_default();
        if label.is_empty() {
            return;
        }
        let labels = vec!["Test".to_owned()];
        let (id, _) = self.emit(
            call,
            &label,
            label.clone(),
            "symbol",
            &labels,
            &Scope::default(),
        );
        self.register_site(&id, &label, call, call, true, true);
    }
}

fn dart_body<'t>(signature: Node<'t>) -> Option<Node<'t>> {
    let mut current = signature;
    for _ in 0..2 {
        let parent = current.parent()?;
        match parent.kind() {
            "function_declaration"
            | "method_declaration"
            | "getter_declaration"
            | "setter_declaration" => return parent.child_by_field_name("body"),
            "local_function_declaration" => {
                let mut cursor = parent.walk();
                let found = parent
                    .named_children(&mut cursor)
                    .find(|child| child.kind() == "function_body");
                return found;
            }
            "method_signature" => current = parent,
            _ => return None,
        }
    }
    None
}

const ELIXIR_FORMS: &[&str] = &[
    "def",
    "defp",
    "defmacro",
    "defmacrop",
    "defmodule",
    "defstruct",
    "defprotocol",
    "defimpl",
    "defdelegate",
    "defguard",
    "defguardp",
    "defexception",
    "defoverridable",
    "import",
    "alias",
    "require",
    "use",
    "if",
    "unless",
    "case",
    "cond",
    "with",
    "for",
    "try",
    "receive",
    "quote",
    "unquote",
    "unquote_splicing",
    "raise",
    "reraise",
    "throw",
    "else",
    "rescue",
    "catch",
    "after",
    "super",
    "spec",
    "type",
    "typep",
    "opaque",
    "callback",
    "macrocallback",
    "doc",
    "moduledoc",
    "typedoc",
    "impl",
    "behaviour",
    "enforce_keys",
    "fn",
];

fn special_form(language: &str, callee: &str) -> bool {
    language == "elixir" && ELIXIR_FORMS.contains(&callee)
}

/// The files an `AstContext` asks: a scan's map with its base-name index, or any lookup.
enum ContextFiles<'a, 'f> {
    Map(super::MapFiles<'a, 'f>),
    Lookup(&'a dyn super::FileLookup),
}

/// Name → file index over the files of one build, shared by every file's import resolution.
pub struct AstContext<'a, 'f> {
    files: ContextFiles<'a, 'f>,
    suffix: RefCell<HashMap<String, Vec<String>>>,
    rust: OnceCell<std::sync::Arc<super::rust_crates::RustCrates>>,
}
impl<'a, 'f> AstContext<'a, 'f> {
    pub fn new(files: &'a BTreeMap<String, &'f FileRecord>) -> Self {
        Self::with(ContextFiles::Map(super::MapFiles::new(files)))
    }

    /// A context over any file lookup, so a refresh asks the stored paths and not a scan.
    pub fn over(files: &'a dyn super::FileLookup) -> Self {
        Self::with(ContextFiles::Lookup(files))
    }

    fn with(files: ContextFiles<'a, 'f>) -> Self {
        Self {
            files,
            suffix: RefCell::new(HashMap::new()),
            rust: OnceCell::new(),
        }
    }

    /// A context whose Rust crate roots are already built for `files`, so a refresh that
    /// derives many files reads each manifest once.
    pub fn over_with_rust_crates(
        files: &'a dyn super::FileLookup,
        crates: std::sync::Arc<super::rust_crates::RustCrates>,
    ) -> Self {
        let context = Self::over(files);
        let _ = context.rust.set(crates);
        context
    }

    fn lookup(&self) -> &dyn super::FileLookup {
        match &self.files {
            ContextFiles::Map(files) => files,
            ContextFiles::Lookup(files) => *files,
        }
    }

    fn rust_crates(&self) -> &super::rust_crates::RustCrates {
        self.rust.get_or_init(|| {
            std::sync::Arc::new(super::rust_crates::RustCrates::build(self.lookup()))
        })
    }

    fn contains(&self, path: &str) -> bool {
        self.lookup().contains(path)
    }

    fn find_suffix(&self, suffix: &str) -> Option<String> {
        let suffix = suffix.trim_start_matches('/');
        let last = suffix.rsplit('/').next()?;
        let tail = format!("/{suffix}");
        let mut cache = self.suffix.borrow_mut();
        let paths = cache
            .entry(last.to_owned())
            .or_insert_with(|| self.lookup().named(last));
        paths
            .iter()
            .find(|path| path.as_str() == suffix || path.ends_with(tail.as_str()))
            .cloned()
    }
}

/// A resolved import target and whether the match came from a suffix search.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Resolved {
    pub path: String,
    pub heuristic: bool,
}

fn directory_of(path: &str) -> &str {
    path.rsplit_once('/').map(|(dir, _)| dir).unwrap_or("")
}

fn join_normalized(directory: &str, specifier: &str) -> String {
    let mut parts: Vec<&str> = directory
        .split('/')
        .filter(|part| !part.is_empty())
        .collect();
    for part in specifier.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            other => parts.push(other),
        }
    }
    parts.join("/")
}

fn has_scheme(specifier: &str) -> bool {
    specifier.split_once(':').is_some_and(|(scheme, _)| {
        scheme.len() > 1 && scheme.chars().all(|c| c.is_ascii_alphabetic())
    })
}

fn strip_js_extension(specifier: &str) -> &str {
    for extension in [".js", ".jsx", ".mjs", ".cjs", ".ts", ".tsx", ".mts", ".cts"] {
        if let Some(stem) = specifier.strip_suffix(extension) {
            return stem;
        }
    }
    specifier
}

fn resolve_js(ctx: &AstContext<'_, '_>, source: &str, specifier: &str) -> Option<Resolved> {
    if !specifier.starts_with('.') {
        return None;
    }
    crate::module_resolution::resolve_import_with(source, strip_js_extension(specifier), |path| {
        ctx.contains(path)
    })
    .map(|path| Resolved {
        path,
        heuristic: false,
    })
}

fn resolve_python(ctx: &AstContext<'_, '_>, source: &str, specifier: &str) -> Option<Resolved> {
    let directory: Vec<&str> = directory_of(source)
        .split('/')
        .filter(|part| !part.is_empty())
        .collect();
    if specifier.starts_with('.') {
        let dots = specifier.chars().take_while(|c| *c == '.').count();
        let keep = directory.len().saturating_sub(dots.saturating_sub(1));
        let mut parts: Vec<&str> = directory[..keep].to_vec();
        parts.extend(specifier[dots..].split('.').filter(|part| !part.is_empty()));
        let base = parts.join("/");
        if base.is_empty() {
            return None;
        }
        return [format!("{base}.py"), format!("{base}/__init__.py")]
            .into_iter()
            .find(|candidate| ctx.contains(candidate))
            .map(|path| Resolved {
                path,
                heuristic: false,
            });
    }
    let base = specifier
        .split('.')
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join("/");
    if base.is_empty() {
        return None;
    }
    let candidates = [format!("{base}.py"), format!("{base}/__init__.py")];
    if let Some(path) = candidates.iter().find(|candidate| ctx.contains(candidate)) {
        return Some(Resolved {
            path: path.clone(),
            heuristic: false,
        });
    }
    candidates.iter().find_map(|candidate| {
        ctx.find_suffix(candidate).map(|path| Resolved {
            path,
            heuristic: true,
        })
    })
}

fn rust_module_name(specifier: &str) -> Option<String> {
    let mut rest = specifier.trim();
    for prefix in ["crate::", "self::", "super::"] {
        if let Some(stripped) = rest.strip_prefix(prefix) {
            rest = stripped;
            break;
        }
    }
    let name: String = rest
        .chars()
        .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
        .collect();
    let first = name.chars().next()?;
    (first.is_ascii_alphabetic() || first == '_').then_some(name)
}

/// The files a Rust `mod`, `use` or `extern crate` names. A source that belongs to a crate of
/// the scan resolves through that crate's module tree; a source of no known crate falls back to
/// the file-name match of earlier versions, marked heuristic.
fn resolve_rust_all(
    ctx: &AstContext<'_, '_>,
    source: &str,
    specifier: &str,
    kind: Option<&str>,
) -> Vec<Resolved> {
    if matches!(kind, Some("use" | "use_inline" | "extern_crate")) {
        let crates = ctx.rust_crates();
        if !crates.is_empty() && crates.owns(source) {
            return crates
                .resolve_use(ctx.lookup(), source, specifier, kind == Some("use_inline"))
                .into_iter()
                .map(|(path, heuristic)| Resolved { path, heuristic })
                .collect();
        }
    }
    resolve_rust(ctx, source, specifier, kind)
        .into_iter()
        .collect()
}

fn resolve_rust(
    ctx: &AstContext<'_, '_>,
    source: &str,
    specifier: &str,
    kind: Option<&str>,
) -> Option<Resolved> {
    let directory = directory_of(source);
    if kind == Some("mod_inline") {
        return None;
    }
    if kind == Some("mod") {
        let join = |name: &str| {
            if directory.is_empty() {
                name.to_owned()
            } else {
                format!("{directory}/{name}")
            }
        };
        let stem = source
            .rsplit('/')
            .next()
            .and_then(|file| file.strip_suffix(".rs"))
            .unwrap_or("");
        let mut candidates = vec![
            join(&format!("{specifier}.rs")),
            join(&format!("{specifier}/mod.rs")),
        ];
        if !matches!(stem, "mod" | "lib" | "main" | "") {
            candidates.push(join(&format!("{stem}/{specifier}.rs")));
            candidates.push(join(&format!("{stem}/{specifier}/mod.rs")));
        }
        return candidates
            .into_iter()
            .find(|candidate| ctx.contains(candidate))
            .map(|path| Resolved {
                path,
                heuristic: false,
            });
    }
    let name = rust_module_name(specifier)?;
    [format!("{name}.rs"), format!("{name}/mod.rs")]
        .iter()
        .find_map(|candidate| {
            ctx.find_suffix(candidate)
                .filter(|path| path.as_str() != source)
                .map(|path| Resolved {
                    path,
                    heuristic: true,
                })
        })
}

fn resolve_path(
    ctx: &AstContext<'_, '_>,
    resolver: &PathResolver,
    source: &str,
    import: &RawImport,
) -> Option<Resolved> {
    let specifier = import.specifier.as_str();
    if specifier.is_empty() || has_scheme(specifier) {
        return None;
    }
    let explicit_relative = specifier.starts_with("./") || specifier.starts_with("../");
    let relative =
        import.kind == Some("relative") || resolver.default_relative || explicit_relative;
    if relative && !resolver.relative.is_empty() {
        let base = join_normalized(directory_of(source), &specifier.replace('\\', "/"));
        for extension in resolver.relative {
            let candidate = format!("{base}{extension}");
            if candidate != source && ctx.contains(&candidate) {
                return Some(Resolved {
                    path: candidate,
                    heuristic: false,
                });
            }
        }
    }
    if resolver.suffix.is_empty() || import.kind == Some("relative") || explicit_relative {
        return None;
    }
    let mut normalized = specifier.replace('\\', "/");
    if resolver.dotted {
        normalized = normalized.replace('.', "/");
    }
    let normalized = normalized.trim_matches('/').to_owned();
    if normalized.is_empty() || normalized.ends_with('*') {
        return None;
    }
    resolver.suffix.iter().find_map(|extension| {
        ctx.find_suffix(&format!("{normalized}{extension}"))
            .filter(|path| path.as_str() != source)
            .map(|path| Resolved {
                path,
                heuristic: true,
            })
    })
}

/// Resolve one import specifier of `source` to a repository file under the table's mode.
pub fn resolve_import(
    ctx: &AstContext<'_, '_>,
    mode: ImportMode,
    source: &str,
    import: &RawImport,
) -> Option<Resolved> {
    let resolved = match mode {
        ImportMode::None => None,
        ImportMode::Js => resolve_js(ctx, source, &import.specifier),
        ImportMode::Python => resolve_python(ctx, source, &import.specifier),
        ImportMode::Rust => resolve_rust_all(ctx, source, &import.specifier, import.kind)
            .into_iter()
            .next(),
        ImportMode::Path(resolver) => resolve_path(ctx, &resolver, source, import),
    };
    resolved.filter(|target| target.path != source)
}

/// Every file one import statement names: one per path of a Rust `use` group, at most one for
/// any other language.
pub fn resolve_imports(
    ctx: &AstContext<'_, '_>,
    mode: ImportMode,
    source: &str,
    import: &RawImport,
) -> Vec<Resolved> {
    match mode {
        ImportMode::Rust => resolve_rust_all(ctx, source, &import.specifier, import.kind)
            .into_iter()
            .filter(|target| target.path != source)
            .collect(),
        _ => resolve_import(ctx, mode, source, import)
            .into_iter()
            .collect(),
    }
}

fn node_labels(node: &GraphNode) -> Vec<&str> {
    node.evidence
        .first()
        .and_then(|evidence| evidence.get("labels"))
        .and_then(Value::as_array)
        .map(|labels| labels.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default()
}

struct EdgeEnds<'a> {
    source: &'a str,
    target: Option<&'a str>,
}

fn ast_edge(
    kind: &str,
    ends: EdgeEnds<'_>,
    tier: ConfidenceTier,
    file: &FileRecord,
    resolved: bool,
    call_name: Option<&str>,
    lines: (usize, usize),
) -> GraphEdge {
    let mut edge = edge_record(
        kind,
        ends.source,
        ends.target,
        tier,
        file,
        resolved,
        call_name,
    );
    if let Some(evidence) = edge.evidence.first_mut().and_then(Value::as_object_mut) {
        evidence.insert("startLine".into(), json!(lines.0));
        evidence.insert("endLine".into(), json!(lines.1));
        evidence.insert("provider".into(), json!("tree-sitter"));
        evidence.insert("precisionTier".into(), json!("AST"));
    }
    edge
}

fn collect_calls<'t>(
    site: &CallSite<'t>,
    stop: &HashSet<usize>,
    source: &str,
    calls: &[CallCapability],
) -> Vec<(String, usize, usize)> {
    let mut found: Vec<(String, usize, usize)> = Vec::new();
    let mut seen: BTreeSet<String> = BTreeSet::new();
    let mut stack = vec![site.start];
    while let Some(node) = stack.pop() {
        let is_start = node.id() == site.start.id();
        if !is_start && stop.contains(&node.id()) {
            continue;
        }
        if !(is_start && site.skip_root) {
            if let Some(capability) = calls
                .iter()
                .find(|capability| capability.node_types.contains(&node.kind()))
            {
                if let Some(name) = callee_name(node, capability, source) {
                    if seen.insert(name.clone()) {
                        found.push((
                            name,
                            node.start_position().row + 1,
                            node.end_position().row + 1,
                        ));
                    }
                }
            }
        }
        let mut cursor = node.walk();
        let children: Vec<Node<'t>> = node.named_children(&mut cursor).collect();
        stack.extend(children.into_iter().rev());
    }
    found
}

/// Derive the edges of one walked file: DEFINES, IMPORTS, CALLS, TESTS and CONFIGURES.
pub fn derive_edges<'t>(
    walk: &AstWalk<'t>,
    source: &str,
    file: &FileRecord,
    language: &str,
    ctx: &AstContext<'_, '_>,
    surface: &Value,
) -> Vec<GraphEdge> {
    let table = super::language_tables::table_for(language);
    let mut edges: Vec<GraphEdge> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    let mut push = |edge: GraphEdge, edges: &mut Vec<GraphEdge>| {
        if seen.insert(edge.id.clone()) {
            edges.push(edge);
        }
    };
    let file_id = format!("file:{}", file.path);
    let node_ids: HashSet<&str> = walk.nodes.iter().map(|node| node.id.as_str()).collect();

    for link in &walk.defines {
        if node_ids.contains(link.owner.as_str()) && link.owner != link.member {
            push(
                ast_edge(
                    "DEFINES",
                    EdgeEnds {
                        source: &link.owner,
                        target: Some(&link.member),
                    },
                    ConfidenceTier::ExactResolution,
                    file,
                    true,
                    None,
                    (link.start_line, link.end_line),
                ),
                &mut edges,
            );
        }
    }

    let mode = table
        .map(|table| table.capabilities.imports)
        .unwrap_or(ImportMode::None);
    for import in &walk.imports {
        let mut targets: Vec<Option<Resolved>> = resolve_imports(ctx, mode, &file.path, import)
            .into_iter()
            .map(Some)
            .collect();
        if targets.is_empty() {
            targets.push(None);
        }
        for resolved in targets {
            let target_id = resolved
                .as_ref()
                .map(|target| format!("file:{}", target.path));
            let mut edge = import_edge(
                &file_id,
                target_id.as_deref(),
                &import.specifier,
                file,
                surface,
            );
            if let Some(evidence) = edge.evidence.first_mut().and_then(Value::as_object_mut) {
                evidence.insert("startLine".into(), json!(import.start_line));
                evidence.insert("endLine".into(), json!(import.end_line));
                evidence.insert("provider".into(), json!("tree-sitter"));
                evidence.insert("precisionTier".into(), json!("AST"));
                evidence.insert("specifier".into(), json!(import.specifier));
                if let Some(kind) = import.kind {
                    evidence.insert("importKind".into(), json!(kind));
                }
                if resolved.as_ref().is_some_and(|target| target.heuristic) {
                    evidence.insert(
                        "confidenceTier".into(),
                        json!(ConfidenceTier::CrossFileHeuristic.as_str()),
                    );
                    evidence.insert(
                        "confidence".into(),
                        json!(ConfidenceTier::CrossFileHeuristic.score()),
                    );
                }
            }
            push(edge, &mut edges);
        }
    }

    if let Some(table) = table {
        let calls = table.capabilities.call;
        if !calls.is_empty() && !walk.sites.is_empty() {
            let mut by_name: HashMap<&str, Vec<&GraphNode>> = HashMap::new();
            for node in &walk.nodes {
                if node.kind != "symbol" {
                    continue;
                }
                let eligible = node_labels(node)
                    .iter()
                    .any(|label| matches!(*label, "Function" | "Method"));
                if let (true, Some(name)) = (eligible, node.name.as_deref()) {
                    by_name.entry(name).or_default().push(node);
                }
            }
            let stop: HashSet<usize> = walk.sites.iter().map(|site| site.decl_id).collect();
            for site in &walk.sites {
                let kind = if site.is_test { "TESTS" } else { "CALLS" };
                for (callee, start, end) in collect_calls(site, &stop, source, calls) {
                    if callee == site.name
                        || NON_CALL_KEYWORDS.contains(&callee.as_str())
                        || special_form(language, &callee)
                    {
                        continue;
                    }
                    let targets: Vec<&GraphNode> = by_name
                        .get(callee.as_str())
                        .map(|nodes| {
                            nodes
                                .iter()
                                .copied()
                                .filter(|node| node.id != site.symbol_id)
                                .collect()
                        })
                        .unwrap_or_default();
                    if targets.is_empty() {
                        push(
                            ast_edge(
                                kind,
                                EdgeEnds {
                                    source: &site.symbol_id,
                                    target: None,
                                },
                                ConfidenceTier::Unresolved,
                                file,
                                false,
                                Some(&callee),
                                (start, end),
                            ),
                            &mut edges,
                        );
                        continue;
                    }
                    for target in targets {
                        push(
                            ast_edge(
                                kind,
                                EdgeEnds {
                                    source: &site.symbol_id,
                                    target: Some(&target.id),
                                },
                                ConfidenceTier::SameFileLexical,
                                file,
                                true,
                                Some(&callee),
                                (start, end),
                            ),
                            &mut edges,
                        );
                    }
                }
            }
        }
    }

    for configure in &walk.configures {
        let literal = normalize_path(configure.literal.trim());
        if literal.is_empty() || literal.contains(char::is_whitespace) {
            continue;
        }
        let path_like = literal.contains('/')
            || literal
                .rsplit('/')
                .next()
                .is_some_and(|component| component.contains('.'));
        if !path_like {
            continue;
        }
        let target = if ctx.contains(&literal) {
            Some(literal.clone())
        } else {
            ctx.find_suffix(&literal)
        };
        let Some(target) = target.filter(|path| *path != file.path) else {
            continue;
        };
        push(
            ast_edge(
                "CONFIGURES",
                EdgeEnds {
                    source: &configure.symbol_id,
                    target: Some(&format!("file:{target}")),
                },
                ConfidenceTier::CrossFileHeuristic,
                file,
                true,
                None,
                (configure.start_line, configure.end_line),
            ),
            &mut edges,
        );
    }
    edges
}
