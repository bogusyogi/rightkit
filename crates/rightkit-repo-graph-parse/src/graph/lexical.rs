//! Module surfaces, lexical and syntax-tree facts.
use super::*;

pub(super) fn file_node(file: &FileRecord, module_surface: &Value) -> GraphNode {
    let evidence = json!({"path":file.path,"startLine":1,"endLine":line_count(file.text.as_deref().unwrap_or("")),"contentHash":file.content_hash,
        "provider":"lexical","precisionTier":"LEXICAL","confidenceTier":"EXACT_RESOLUTION",
        "moduleSurface": module_surface});
    GraphNode {
        id: format!("file:{}", file.path),
        kind: "file".into(),
        path: Some(file.path.clone()),
        name: file.path.rsplit('/').next().map(str::to_owned),
        generation_id: String::new(),
        evidence: vec![evidence],
    }
}

/// The module surface of a Rust file, read from its tree-sitter parse: the top-level `pub` items
/// and `pub use` names as exports, every `use`, `mod name;` and `extern crate` as a request with
/// its path, and an open entry for a glob `use` or an item macro, which can hide names. A file
/// with a parse error is `failed`.
pub(super) fn rust_module_surface(file: &FileRecord) -> Value {
    let text = file.text.as_deref().unwrap_or("");
    let mut surface = json!({"path":file.path,"language":"rust","parseStatus":"ok","exports":[],"starReexports":[],"requests":[],"open":[]});
    let mut parser = Parser::new();
    let parsed = parser
        .set_language(&tree_sitter_rust::LANGUAGE.into())
        .ok()
        .and_then(|()| parser.parse(text, None))
        .filter(|tree| !tree.root_node().has_error());
    let Some(tree) = parsed else {
        surface["parseStatus"] = json!("failed");
        surface["open"] = json!([{"reason":"parse_error","line":1}]);
        return surface;
    };
    let mut exports = Vec::new();
    let mut requests = Vec::new();
    let mut open = Vec::new();
    let root = tree.root_node();
    let mut cursor = root.walk();
    for item in root.named_children(&mut cursor) {
        let line = item.start_position().row + 1;
        let is_pub = {
            let mut inner = item.walk();
            let found = item
                .named_children(&mut inner)
                .any(|child| child.kind() == "visibility_modifier");
            found
        };
        let field = |name: &str| {
            item.child_by_field_name(name)
                .and_then(|node| node.utf8_text(text.as_bytes()).ok())
                .map(str::to_owned)
        };
        match item.kind() {
            "function_item" | "struct_item" | "enum_item" | "union_item" | "trait_item"
            | "const_item" | "static_item" | "type_item" | "macro_definition" => {
                if let (true, Some(name)) = (is_pub, field("name")) {
                    exports.push(json!({"name":name,"line":line}));
                }
            }
            "mod_item" => {
                if let Some(name) = field("name") {
                    if item.child_by_field_name("body").is_none() {
                        requests.push(json!({"kind":"mod","name":name,"localName":name,"specifier":name,"line":line}));
                    }
                    if is_pub {
                        exports.push(json!({"name":name,"line":line}));
                    }
                }
            }
            "extern_crate_declaration" => {
                if let Some(name) = field("name") {
                    let local = field("alias").unwrap_or_else(|| name.clone());
                    requests.push(json!({"kind":"extern_crate","name":name,"localName":local,"specifier":name,"line":line}));
                }
            }
            "use_declaration" => {
                let argument = field("argument").unwrap_or_default();
                let collapsed = argument.split_whitespace().collect::<Vec<_>>().join(" ");
                for used in rust_crates::expand_use_tree(&collapsed) {
                    let name = used.segments.last().cloned().unwrap_or_default();
                    let local = used.alias.clone().unwrap_or_else(|| name.clone());
                    if used.glob {
                        open.push(json!({"reason":"glob_use","line":line}));
                    } else if is_pub {
                        exports.push(json!({"name":local,"line":line}));
                    }
                    requests.push(json!({"kind":if is_pub {"reexport"} else {"use"},"name":if used.glob {"*".to_owned()} else {name},"localName":local,"specifier":used.segments.join("::"),"line":line}));
                }
            }
            "macro_invocation" => open.push(json!({"reason":"item_macro","line":line})),
            _ => {}
        }
    }
    surface["exports"] = json!(exports);
    surface["requests"] = json!(requests);
    surface["open"] = json!(open);
    surface
}

/// Persist the lossless JS/TS module surface alongside the existing file fact.
/// The tree-sitter parse decides whether a surface may be closed; the small
/// statement scanner only records names/lines after that decision.  This keeps
/// findings independent of a later filesystem read while retaining an open
/// result for every construct that can hide exports.
pub(super) fn module_surface(file: &FileRecord) -> Value {
    let ext = file.extension().to_ascii_lowercase();
    if ext == "rs" {
        return rust_module_surface(file);
    }
    let language = match ext.as_str() {
        "js" | "jsx" | "mjs" | "cjs" => "javascript",
        "ts" | "mts" | "cts" => "typescript",
        "tsx" => "tsx",
        _ => {
            return json!({"path":file.path,"language":Value::Null,"parseStatus":"unsupported","exports":[],"starReexports":[],"requests":[],"open":[]})
        }
    };
    let text = file.text.as_deref().unwrap_or("");
    let mut surface = json!({"path":file.path,"language":language,"parseStatus":"ok","exports":[],"starReexports":[],"requests":[],"open":[]});
    let Some(parser_language) = parser_language(&ext) else {
        return surface;
    };
    let mut parser = Parser::new();
    let language_result: tree_sitter::Language = match parser_language {
        "javascript" => tree_sitter_javascript::LANGUAGE.into(),
        "typescript" => tree_sitter_typescript::LANGUAGE_TYPESCRIPT.into(),
        "tsx" => tree_sitter_typescript::LANGUAGE_TSX.into(),
        _ => return surface,
    };
    if parser.set_language(&language_result).is_err() {
        surface["parseStatus"] = json!("failed");
        surface["open"] = json!([{"reason":"parse_error","line":1}]);
        return surface;
    }
    let Some(tree) = parser.parse(text, None) else {
        surface["parseStatus"] = json!("failed");
        surface["open"] = json!([{"reason":"parse_error","line":1}]);
        return surface;
    };
    if tree.root_node().has_error() {
        surface["parseStatus"] = json!("failed");
        surface["open"] = json!([{"reason":"parse_error","line":1}]);
        return surface;
    }
    let mut exports = Vec::new();
    let mut stars = Vec::new();
    let mut requests = Vec::new();
    let mut open = Vec::new();
    for (line, raw) in module_surface_statements(text) {
        let code = raw.split("//").next().unwrap_or("").trim();
        if code.is_empty() {
            continue;
        }
        if code.contains("__native_surface_incomplete__") {
            open.push(json!({"reason":"incomplete_module_syntax","line":line}));
            continue;
        }
        if let Some(specifier) = capture_re!(code, r#"^import\s+[^;]*?\sfrom\s+["']([^"']+)["']"#)
            .or_else(|| capture_re!(code, r#"^import\s+["']([^"']+)["']"#))
        {
            if let Some(default_name) =
                capture_re!(code, r#"^import\s+([A-Za-z_$][\w$]*)\s*(?:,|from)"#)
            {
                requests.push(json!({"kind":"import","name":"default","localName":default_name,"specifier":specifier,"line":line}));
            }
            if let Some(namespace_name) = capture_re!(code, r#"\*\s+as\s+([A-Za-z_$][\w$]*)"#) {
                requests.push(json!({"kind":"namespace","name":"*","localName":namespace_name,"specifier":specifier,"line":line}));
            }
            if let Some(named) = capture_re!(code, r#"\{([^}]*)\}"#) {
                for item in named
                    .split(',')
                    .map(str::trim)
                    .filter(|item| !item.is_empty())
                {
                    let mut parts = without_type_modifier(item).split_whitespace();
                    let name = parts.next().unwrap_or("");
                    if name.is_empty() {
                        continue;
                    }
                    let local = if parts.next() == Some("as") {
                        parts.next().unwrap_or(name)
                    } else {
                        name
                    };
                    requests.push(json!({"kind":"import","name":name,"localName":local,"specifier":specifier,"line":line}));
                }
            }
        }
        if let Some(specifier) = capture_re!(
            code,
            r#"^export\s+\*\s+(?:as\s+[A-Za-z_$][\w$]*\s+)?from\s+["']([^"']+)["']"#
        ) {
            if let Some(name) = capture_re!(code, r#"^export\s+\*\s+as\s+([A-Za-z_$][\w$]*)"#) {
                exports.push(json!({"name":name,"line":line}));
            } else {
                stars.push(json!({"specifier":specifier,"line":line}));
            }
        } else if let Some(specifier) = capture_re!(
            code,
            r#"^export\s+(?:type\s+)?\{[^}]*\}\s+from\s+["']([^"']+)["']"#
        ) {
            if let Some(named) = capture_re!(code, r#"\{([^}]*)\}"#) {
                for item in named
                    .split(',')
                    .map(str::trim)
                    .filter(|item| !item.is_empty())
                {
                    let mut parts = without_type_modifier(item).split_whitespace();
                    let local = parts.next().unwrap_or("");
                    if local.is_empty() {
                        continue;
                    }
                    let alias = if parts.next() == Some("as") {
                        parts.next().unwrap_or(local)
                    } else {
                        local
                    };
                    exports.push(json!({"name":alias,"line":line}));
                    requests.push(json!({"kind":"reexport","name":local,"localName":alias,"specifier":specifier,"line":line}));
                }
            }
        } else if let Some(named) = capture_re!(code, r#"^export\s*(?:type\s+)?\{([^}]*)\}"#) {
            for item in named
                .split(',')
                .map(str::trim)
                .filter(|item| !item.is_empty())
            {
                let mut parts = without_type_modifier(item).split_whitespace();
                let local = parts.next().unwrap_or("");
                if local.is_empty() {
                    continue;
                }
                let alias = if parts.next() == Some("as") {
                    parts.next().unwrap_or(local)
                } else {
                    local
                };
                exports.push(json!({"name":alias,"line":line}));
            }
        } else if code.starts_with("export default") {
            exports.push(json!({"name":"default","line":line}));
        } else if let Some(name) = capture_re!(
            code,
            r#"^export\s+(?:async\s+)?(?:function|class|interface|type|enum)\s+([A-Za-z_$][\w$]*)"#
        ) {
            exports.push(json!({"name":name,"line":line}));
        } else if let Some(names) =
            capture_re!(code, r#"^export\s+(?:const|let|var)\s+([A-Za-z_$][\w$]*)"#)
        {
            exports.push(json!({"name":names,"line":line}));
        }
        if code.contains("module.exports") || code.contains("exports.") || code.contains("exports[")
        {
            open.push(json!({"reason":"commonjs_exports","line":line}));
        }
        if code.starts_with("export =") {
            open.push(json!({"reason":"export_assignment","line":line}));
        }
        if code.starts_with("declare module") {
            open.push(json!({"reason":"ambient_module","line":line}));
        }
        if code.starts_with("export const {")
            || code.starts_with("export let {")
            || code.starts_with("export var {")
        {
            open.push(json!({"reason":"destructured_export","line":line}));
        }
    }
    exports.sort_by(|a, b| {
        a["name"]
            .as_str()
            .cmp(&b["name"].as_str())
            .then(a["line"].as_u64().cmp(&b["line"].as_u64()))
    });
    stars.sort_by(|a, b| {
        a["specifier"]
            .as_str()
            .cmp(&b["specifier"].as_str())
            .then(a["line"].as_u64().cmp(&b["line"].as_u64()))
    });
    requests.sort_by(|a, b| {
        a["line"]
            .as_u64()
            .cmp(&b["line"].as_u64())
            .then(a["kind"].as_str().cmp(&b["kind"].as_str()))
            .then(a["name"].as_str().cmp(&b["name"].as_str()))
    });
    open.sort_by(|a, b| {
        a["reason"]
            .as_str()
            .cmp(&b["reason"].as_str())
            .then(a["line"].as_u64().cmp(&b["line"].as_u64()))
    });
    surface["exports"] = Value::Array(exports);
    surface["starReexports"] = Value::Array(stars);
    surface["requests"] = Value::Array(requests);
    surface["open"] = Value::Array(open);
    surface
}

/// Join multiline import/export declarations before extracting names.  A
/// parser-valid declaration that cannot be assembled remains explicitly open;
/// it must never become a closed surface through line-oriented omission.
pub(super) fn module_surface_statements(text: &str) -> Vec<(usize, String)> {
    let mut statements = Vec::new();
    let mut pending: Option<(usize, String)> = None;
    for (index, raw) in text.lines().enumerate() {
        let line = index + 1;
        let code = raw.split("//").next().unwrap_or("").trim();
        if code.is_empty() {
            continue;
        }
        if let Some((start, value)) = pending.as_mut() {
            value.push(' ');
            value.push_str(code);
            if code.contains(';')
                || (value.contains('}')
                    && (value.starts_with("export ")
                        || (value.starts_with("import ") && value.contains(" from "))))
                || (value.contains(" from ") && (value.contains("\"") || value.contains("'")))
            {
                statements.push((*start, value.clone()));
                pending = None;
            }
        } else if (code.starts_with("import ") || code.starts_with("export "))
            && !code.contains(';')
            && !code.contains('}')
        {
            pending = Some((line, code.to_owned()));
        } else {
            statements.push((line, code.to_owned()));
        }
    }
    if let Some((start, value)) = pending {
        // An unterminated declaration is typed open, not silently discarded.
        statements.push((start, format!("{value} __native_surface_incomplete__")));
    }
    statements
}

pub(super) fn lexical_facts(
    file: &FileRecord,
    text: &str,
    files: &dyn FileLookup,
    js_modules: &crate::module_resolution::JsModuleIndex<'_, '_>,
    module_surface: &Value,
) -> (Vec<GraphNode>, Vec<GraphEdge>, FileReport) {
    let ext = file.extension().to_ascii_lowercase();
    let language = language_for_path(&file.path)
        .or_else(|| language_extractors::lexical_language(&ext))
        .unwrap_or("unknown");
    let mut nodes = Vec::new();
    let mut edges = Vec::new();
    if crate::schema_extractors::is_schema_path(&file.path) {
        for symbol in crate::schema_extractors::extract_schema_symbols(&file.path, text) {
            nodes.push(symbol_node(
                file,
                SymbolSpan {
                    kind: "symbol",
                    name: &symbol.name,
                    qualified: &symbol.name,
                    start: symbol.start_line,
                    end: symbol.end_line,
                },
                std::slice::from_ref(&symbol.label),
                "LEXICAL",
                ConfidenceTier::ExactResolution,
            ));
        }
        let file_id = format!("file:{}", file.path);
        for node in &nodes {
            edges.push(contains_edge(
                &file_id,
                &node.id,
                file,
                ConfidenceTier::ExactResolution,
            ));
        }
        let report = FileReport {
            path: file.path.clone(),
            language: Some(crate::schema_extractors::schema_language(&file.path).into()),
            provider: "lexical".into(),
            precision: PrecisionTier::Lexical,
            parse_status: "ok".into(),
            error_node_count: 0,
            error: None,
        };
        return (nodes, edges, report);
    }
    let lines: Vec<&str> = text.lines().collect();
    let mut class_stack: Vec<(String, usize, usize)> = Vec::new();
    let mut impl_stack: Vec<(String, usize)> = Vec::new();
    let mut symbols_by_line: Vec<(String, String, usize, String)> = Vec::new();
    let handled = language_extractors::handles(&ext);
    if handled {
        for found in language_extractors::extract_symbols(&ext, &lines) {
            nodes.push(symbol_node(
                file,
                SymbolSpan {
                    kind: found.kind,
                    name: &found.name,
                    qualified: &found.qualified,
                    start: found.start,
                    end: found.end,
                },
                &found.labels,
                "LEXICAL",
                ConfidenceTier::ExactResolution,
            ));
            let label = found.labels.last().cloned().unwrap_or_default();
            symbols_by_line.push((found.name, found.qualified, found.start, label));
        }
    }
    let generic_lines: &[&str] = if handled { &[] } else { &lines };
    for (index, line) in generic_lines.iter().enumerate() {
        let line_no = index + 1;
        while class_stack.last().is_some_and(|(_, end, _)| line_no > *end) {
            class_stack.pop();
        }
        while impl_stack.last().is_some_and(|(_, end)| line_no > *end) {
            impl_stack.pop();
        }
        if let Some(name) = capture_re!(
            line,
            r"^\s*(?:export\s+)?(?:default\s+)?(?:abstract\s+)?class\s+([A-Za-z_$][\w$]*)"
        ) {
            let end = block_end(&lines, index);
            let q = name.clone();
            let node = symbol_node(
                file,
                SymbolSpan {
                    kind: "class",
                    name: &name,
                    qualified: &q,
                    start: line_no,
                    end,
                },
                &["Class".into(), language_label(language, line)],
                "LEXICAL",
                ConfidenceTier::ExactResolution,
            );
            class_stack.push((name.clone(), end, line_no));
            symbols_by_line.push((name, q, line_no, "Class".into()));
            nodes.push(node);
            continue;
        }
        if let Some(name) = capture_re!(line, r"^\s*class\s+([A-Za-z_]\w*)") {
            let end = python_block_end(&lines, index);
            let q = class_stack
                .iter()
                .map(|x| x.0.clone())
                .chain(std::iter::once(name.clone()))
                .collect::<Vec<_>>()
                .join(".");
            let node = symbol_node(
                file,
                SymbolSpan {
                    kind: "class",
                    name: &name,
                    qualified: &q,
                    start: line_no,
                    end,
                },
                &["Class".into()],
                "LEXICAL",
                ConfidenceTier::ExactResolution,
            );
            class_stack.push((name.clone(), end, leading_indent(line)));
            symbols_by_line.push((name, q, line_no, "Class".into()));
            nodes.push(node);
            continue;
        }
        if let Some(name) = capture_re!(
            line,
            r"^\s*(?:pub(?:\([^)]*\))?\s+)?(?:async\s+)?(?:unsafe\s+)?fn\s+([A-Za-z_]\w*)"
        )
        .or_else(|| capture_re!(line, r"^\s*(?:async\s+)?def\s+([A-Za-z_]\w*)"))
        .or_else(|| {
            capture_re!(
                line,
                r"^\s*(?:export\s+)?(?:default\s+)?(?:async\s+)?function\s+([A-Za-z_$][\w$]*)"
            )
        }) {
            let end = if ext == "py" {
                python_block_end(&lines, index)
            } else {
                block_end(&lines, index)
            };
            let (qualified, label) = if let Some((class, _, _)) = class_stack.last() {
                (format!("{class}.{name}"), "Method")
            } else if let Some((imp, _)) = impl_stack.last() {
                (format!("{imp}.{name}"), "Method")
            } else {
                (name.clone(), "Function")
            };
            nodes.push(symbol_node(
                file,
                SymbolSpan {
                    kind: "symbol",
                    name: &name,
                    qualified: &qualified,
                    start: line_no,
                    end,
                },
                &[label.into()],
                "LEXICAL",
                ConfidenceTier::ExactResolution,
            ));
            symbols_by_line.push((name, qualified, line_no, label.into()));
            continue;
        }
        if let Some(name) = capture_re!(
            line,
            r"^\s*(?:export\s+)?const\s+([A-Za-z_$][\w$]*)\s*=\s*(?:async\s+)?(?:\([^)]*\)|[A-Za-z_$][\w$]*)\s*=>"
        ) {
            nodes.push(symbol_node(
                file,
                SymbolSpan {
                    kind: "symbol",
                    name: &name,
                    qualified: &name,
                    start: line_no,
                    end: block_end(&lines, index),
                },
                &["Function".into()],
                "LEXICAL",
                ConfidenceTier::ExactResolution,
            ));
            symbols_by_line.push((name.clone(), name, line_no, "Function".into()));
            continue;
        }
        if let Some(name) = capture_re!(line, r"^\s*(?:export\s+)?const\s+([A-Za-z_$][\w$]*)\b") {
            nodes.push(symbol_node(
                file,
                SymbolSpan {
                    kind: "symbol",
                    name: &name,
                    qualified: &name,
                    start: line_no,
                    end: line_no,
                },
                &["Const".into()],
                "LEXICAL",
                ConfidenceTier::ExactResolution,
            ));
            symbols_by_line.push((name.clone(), name, line_no, "Const".into()));
        }
        if let Some(name) = capture_re!(
            line,
            r"^\s*(?:export\s+)?(?:declare\s+)?(?:interface|type|enum)\s+([A-Za-z_$][\w$]*)"
        ) {
            nodes.push(symbol_node(
                file,
                SymbolSpan {
                    kind: "symbol",
                    name: &name,
                    qualified: &name,
                    start: line_no,
                    end: line_no,
                },
                &["Type".into()],
                "LEXICAL",
                ConfidenceTier::ExactResolution,
            ));
            symbols_by_line.push((name.clone(), name, line_no, "Type".into()));
        }
        if let Some(name) = capture_re!(
            line,
            r"^\s*impl(?:\s*<[^>]+>)?\s+(?:[A-Za-z_]\w*(?:::\w+)*\s+for\s+)?([A-Za-z_]\w*(?:::\w+)*)"
        ) {
            impl_stack.push((
                name.rsplit("::").next().unwrap_or(&name).into(),
                block_end(&lines, index),
            ));
        }
        if let Some(name) = capture_re!(line, r#"^\s*test\s*\(\s*["']([^"']+)"#) {
            nodes.push(symbol_node(
                file,
                SymbolSpan {
                    kind: "symbol",
                    name: &name,
                    qualified: &name,
                    start: line_no,
                    end: block_end(&lines, index),
                },
                &["Test".into()],
                "LEXICAL",
                ConfidenceTier::ExactResolution,
            ));
            symbols_by_line.push((name.clone(), name, line_no, "Test".into()));
        }
    }
    let file_id = format!("file:{}", file.path);
    for node in &nodes {
        edges.push(contains_edge(
            &file_id,
            &node.id,
            file,
            ConfidenceTier::ExactResolution,
        ));
    }
    let js_family = matches!(
        ext.as_str(),
        "js" | "jsx" | "mjs" | "cjs" | "ts" | "tsx" | "mts" | "cts"
    );
    let relative_specifiers = language_extractors::import_specifiers(&ext, &lines);
    if let Some(specifiers) = &relative_specifiers {
        for import in specifiers {
            let target = language_extractors::resolve_relative_file(&file.path, import, files);
            let target_id = target.as_ref().map(|path| format!("file:{path}"));
            let edge = import_edge(&file_id, target_id.as_deref(), import, file, module_surface);
            if !edges.iter().any(|seen| seen.id == edge.id) {
                edges.push(edge);
            }
        }
    }
    let generic_specifiers = if relative_specifiers.is_none() && ext != "rs" {
        import_specifiers(&ext, text)
    } else {
        Vec::new()
    };
    for import in generic_specifiers {
        let mut target = resolve_import(&file.path, &import, files);
        // A JS/TS specifier that is neither relative nor absolute is a package, a tsconfig
        // path alias or a package.json `imports` entry: resolve it as the legacy module
        // provider did and keep its claim (status, reason, candidates) on the edge.
        let mut resolution = None;
        if target.is_none() && js_family && !import.starts_with('.') && !import.starts_with('/') {
            let bare = js_modules.resolve_bare(&file.path, &import);
            if bare.status == crate::module_resolution::JsStatus::Resolved {
                let found = bare.resolved.clone().unwrap_or_default();
                if files.contains(found.as_str()) {
                    target = Some(found);
                }
            }
            resolution = Some(bare.evidence(&import, target.is_some()));
        }
        let target_id = target.as_ref().map(|path| format!("file:{path}"));
        let mut edge = import_edge(
            &file_id,
            target_id.as_deref(),
            &import,
            file,
            module_surface,
        );
        if let Some(claim) = resolution {
            if let Some(evidence) = edge.evidence.first_mut().and_then(Value::as_object_mut) {
                evidence.insert("moduleResolution".into(), claim);
            }
            // An alias and a relative path can name the same file; keep one edge for it.
            if target_id.is_some() && edges.iter().any(|seen| seen.id == edge.id) {
                continue;
            }
        }
        edges.push(edge);
    }
    for (name, qualified, start, _label) in symbols_by_line
        .iter()
        .filter(|x| x.3 == "Function" || x.3 == "Method" || x.3 == "Test")
    {
        let end = nodes
            .iter()
            .find(|n| {
                n.name.as_deref() == Some(name)
                    && n.path.as_deref() == Some(file.path.as_str())
                    && evidence_lines(n).0 == *start
            })
            .map(|n| evidence_lines(n).1)
            .unwrap_or(*start);
        let body = lines
            .get(start.saturating_sub(1)..end.min(lines.len()))
            .unwrap_or(&[])
            .join("\n");
        for callee in call_names(&ext, &body) {
            if callee == *name {
                continue;
            }
            let source_id = format!("symbol:{}::{}", file.path, qualified);
            let candidates: Vec<&GraphNode> = nodes
                .iter()
                .filter(|n| {
                    (n.name.as_deref() == Some(callee.as_str())
                        || n.name.as_deref() == Some(callee.to_ascii_lowercase().as_str()))
                        && n.evidence.iter().any(|e| e["path"] == file.path)
                })
                .collect();
            if let Some(target) = candidates.first() {
                edges.push(edge_record(
                    "CALLS",
                    &source_id,
                    Some(&target.id),
                    ConfidenceTier::SameFileLexical,
                    file,
                    false,
                    Some(&callee),
                ));
            } else {
                // Keep unresolved call sites in the graph so an incremental
                // update that introduces this symbol can repair its caller.
                edges.push(edge_record(
                    "CALLS",
                    &source_id,
                    None,
                    ConfidenceTier::Unresolved,
                    file,
                    false,
                    Some(&callee),
                ));
            }
        }
    }
    let report = FileReport {
        path: file.path.clone(),
        language: Some(language.into()),
        provider: "lexical".into(),
        precision: PrecisionTier::Lexical,
        parse_status: "ok".into(),
        error_node_count: 0,
        error: None,
    };
    (nodes, edges, report)
}

pub(super) fn ast_facts(
    file: &FileRecord,
    text: &str,
    language: &str,
    context: &ast_walker::AstContext<'_, '_>,
    module_surface: &Value,
    cancellation: &CancellationToken,
) -> Result<AstResult, GraphError> {
    if cancellation.is_cancelled() {
        return Err(GraphError::Cancelled);
    }
    let mut parser = Parser::new();
    let language_result: tree_sitter::Language = match language {
        "javascript" => tree_sitter_javascript::LANGUAGE.into(),
        "typescript" => tree_sitter_typescript::LANGUAGE_TYPESCRIPT.into(),
        "tsx" => tree_sitter_typescript::LANGUAGE_TSX.into(),
        "python" => tree_sitter_python::LANGUAGE.into(),
        "rust" => tree_sitter_rust::LANGUAGE.into(),
        #[cfg(feature = "grammars-systems")]
        "go" => tree_sitter_go::LANGUAGE.into(),
        #[cfg(feature = "grammars-systems")]
        "java" => tree_sitter_java::LANGUAGE.into(),
        #[cfg(feature = "grammars-systems")]
        "c" => tree_sitter_c::LANGUAGE.into(),
        #[cfg(feature = "grammars-systems")]
        "cpp" => tree_sitter_cpp::LANGUAGE.into(),
        #[cfg(feature = "grammars-systems")]
        "c_sharp" => tree_sitter_c_sharp::LANGUAGE.into(),
        #[cfg(feature = "grammars-web")]
        "ruby" => tree_sitter_ruby::LANGUAGE.into(),
        #[cfg(feature = "grammars-web")]
        "php" => tree_sitter_php::LANGUAGE_PHP.into(),
        #[cfg(feature = "grammars-systems")]
        "bash" => tree_sitter_bash::LANGUAGE.into(),
        #[cfg(feature = "grammars-systems")]
        "kotlin" => tree_sitter_kotlin_ng::LANGUAGE.into(),
        #[cfg(feature = "grammars-systems")]
        "swift" => tree_sitter_swift::LANGUAGE.into(),
        #[cfg(feature = "grammars-systems")]
        "scala" => tree_sitter_scala::LANGUAGE.into(),
        #[cfg(feature = "grammars-all")]
        "dart" => tree_sitter_dart::LANGUAGE.into(),
        #[cfg(feature = "grammars-all")]
        "lua" => tree_sitter_lua::LANGUAGE.into(),
        #[cfg(feature = "grammars-web")]
        "json" => tree_sitter_json::LANGUAGE.into(),
        #[cfg(feature = "grammars-web")]
        "yaml" => tree_sitter_yaml::LANGUAGE.into(),
        #[cfg(feature = "grammars-web")]
        "toml" => tree_sitter_toml_ng::LANGUAGE.into(),
        #[cfg(feature = "grammars-web")]
        "html" => tree_sitter_html::LANGUAGE.into(),
        #[cfg(feature = "grammars-web")]
        "css" => tree_sitter_css::LANGUAGE.into(),
        #[cfg(feature = "grammars-systems")]
        "objc" => tree_sitter_objc::LANGUAGE.into(),
        #[cfg(feature = "grammars-all")]
        "ocaml" => tree_sitter_ocaml::LANGUAGE_OCAML.into(),
        #[cfg(feature = "grammars-all")]
        "elixir" => tree_sitter_elixir::LANGUAGE.into(),
        #[cfg(feature = "grammars-systems")]
        "zig" => tree_sitter_zig::LANGUAGE.into(),
        #[cfg(feature = "grammars-all")]
        "elm" => tree_sitter_elm::LANGUAGE.into(),
        #[cfg(feature = "grammars-all")]
        "elisp" => tree_sitter_elisp::LANGUAGE.into(),
        #[cfg(feature = "grammars-web")]
        "embedded_template" => tree_sitter_embedded_template::LANGUAGE.into(),
        #[cfg(feature = "grammars-all")]
        "ql" => rightkit_repo_graph_grammars::ql::LANGUAGE.into(),
        #[cfg(feature = "grammars-all")]
        "rescript" => arborium_rescript::language().into(),
        #[cfg(feature = "grammars-all")]
        "solidity" => tree_sitter_solidity::LANGUAGE.into(),
        #[cfg(feature = "grammars-all")]
        "systemrdl" => rightkit_repo_graph_grammars::systemrdl::LANGUAGE.into(),
        #[cfg(feature = "grammars-all")]
        "tlaplus" => tree_sitter_tlaplus::LANGUAGE.into(),
        #[cfg(feature = "grammars-all")]
        "vue" => rightkit_repo_graph_grammars::vue::LANGUAGE.into(),
        _ => return Ok(AstResult::failed(file, "unsupported parser")),
    };
    if parser.set_language(&language_result).is_err() {
        return Ok(AstResult::failed(file, "parser language unavailable"));
    }
    let Some(tree) = parser.parse(text, None) else {
        return Ok(AstResult::failed(file, "parser returned no tree"));
    };
    let root = tree.root_node();
    let error_count = count_error_nodes(root, cancellation)?;
    let partial = root.has_error();
    let mut nodes = Vec::new();
    let mut derived = Vec::new();
    if !partial {
        let walked = ast_walker::walk(root, text, file, language, cancellation)?;
        derived = ast_walker::derive_edges(&walked, text, file, language, context, module_surface);
        nodes = walked.nodes;
    }
    let mut edges = Vec::with_capacity(nodes.len() + derived.len());
    for node in &nodes {
        edges.push(contains_edge(
            &format!("file:{}", file.path),
            &node.id,
            file,
            ConfidenceTier::ExactResolution,
        ));
    }
    edges.extend(derived);
    Ok(AstResult {
        nodes,
        edges,
        report: FileReport {
            path: file.path.clone(),
            language: Some(language.into()),
            provider: "tree-sitter".into(),
            precision: PrecisionTier::Ast,
            parse_status: if partial { "partial" } else { "ok" }.into(),
            error_node_count: error_count,
            error: if partial {
                Some("parse contains errors".into())
            } else {
                None
            },
        },
    })
}

/// Grammars for markup/data/declarative-selector languages (css, html,
/// json, toml, yaml, objc, ocaml, dart) do not label a `name` field on the
/// node kinds their declarations use, so the generic field lookup above
/// finds nothing. Recover a syntax-true name from each grammar's own shape
/// instead of fabricating one.
pub(super) fn fallback_declaration_name(
    language: &str,
    kind: &str,
    node: Node<'_>,
    source: &str,
) -> Option<String> {
    fn text_of(n: Node<'_>, source: &str) -> Option<String> {
        n.utf8_text(source.as_bytes()).ok().map(str::to_owned)
    }
    fn first_child_of_kind<'a>(node: Node<'a>, target: &str) -> Option<Node<'a>> {
        let mut cursor = node.walk();
        let children: Vec<Node<'a>> = node.children(&mut cursor).collect();
        children.into_iter().find(|c| c.kind() == target)
    }
    fn first_descendant_of_kind<'a>(node: Node<'a>, target: &str) -> Option<Node<'a>> {
        if node.kind() == target {
            return Some(node);
        }
        let mut cursor = node.walk();
        let children: Vec<Node<'a>> = node.children(&mut cursor).collect();
        children
            .into_iter()
            .find_map(|c| first_descendant_of_kind(c, target))
    }
    match (language, kind) {
        ("css", "rule_set") => first_child_of_kind(node, "selectors")
            .and_then(|n| text_of(n, source))
            .map(|s| s.trim().to_owned()),
        ("css", "keyframes_statement") => {
            first_child_of_kind(node, "keyframes_name").and_then(|n| text_of(n, source))
        }
        ("html", "element") => first_child_of_kind(node, "start_tag")
            .and_then(|tag| first_child_of_kind(tag, "tag_name"))
            .and_then(|n| text_of(n, source)),
        ("json", "pair") => first_child_of_kind(node, "string")
            .and_then(|s| first_child_of_kind(s, "string_content"))
            .and_then(|n| text_of(n, source)),
        ("toml", "pair") => first_child_of_kind(node, "bare_key").and_then(|n| text_of(n, source)),
        ("yaml", "block_mapping_pair") => first_child_of_kind(node, "flow_node")
            .and_then(|n| text_of(n, source))
            .map(|s| s.trim().to_owned()),
        ("objc", "class_interface") | ("objc", "class_implementation") => {
            first_child_of_kind(node, "identifier").and_then(|n| text_of(n, source))
        }
        ("objc", "method_declaration") | ("objc", "method_definition") => {
            first_child_of_kind(node, "identifier").and_then(|n| text_of(n, source))
        }
        ("ocaml", "value_definition") => {
            first_descendant_of_kind(node, "value_name").and_then(|n| text_of(n, source))
        }
        ("dart", "function_signature") => {
            first_descendant_of_kind(node, "identifier").and_then(|n| text_of(n, source))
        }
        ("elm", "value_declaration") => first_descendant_of_kind(node, "function_declaration_left")
            .and_then(|left| first_child_of_kind(left, "lower_case_identifier"))
            .and_then(|n| text_of(n, source)),
        ("ql", "module") => {
            first_child_of_kind(node, "modulename").and_then(|n| text_of(n, source))
        }
        ("ql", "class") => first_child_of_kind(node, "classname").and_then(|n| text_of(n, source)),
        ("systemrdl", "component_named_def") => node
            .child_by_field_name("id")
            .and_then(|n| text_of(n, source)),
        _ => None,
    }
}

/// C/C++ function definitions carry their name inside a nested `declarator`
/// chain (pointer/function declarators) rather than a direct `name` field.
/// Descend that chain to the innermost identifier.
pub(super) fn declarator_name(node: Node<'_>, source: &str) -> Option<String> {
    let mut current = node.child_by_field_name("declarator")?;
    loop {
        if matches!(
            current.kind(),
            "identifier" | "field_identifier" | "type_identifier"
        ) {
            return current.utf8_text(source.as_bytes()).ok().map(str::to_owned);
        }
        if let Some(name_field) = current.child_by_field_name("declarator") {
            current = name_field;
            continue;
        }
        return None;
    }
}

pub(super) fn import_key(edge: &GraphEdge) -> Option<(String, String)> {
    if edge.kind != "IMPORTS" {
        return None;
    }
    let evidence = edge.evidence.first()?;
    let specifier = evidence
        .get("specifier")
        .or_else(|| evidence.get("callName"))
        .and_then(Value::as_str)?;
    Some((edge.source.clone(), specifier.to_owned()))
}

/// One import statement can reach the graph from both layers. Where both name the same edge the
/// lexical edge stays (it carries the module surface and the bare-specifier claim); where only
/// one resolved the specifier its edge replaces the unresolved one of the other layer.
pub(super) fn reconcile_imports(lexical: &mut Vec<GraphEdge>, ast: &mut Vec<GraphEdge>) {
    let ast_index: HashMap<(String, String), usize> = ast
        .iter()
        .enumerate()
        .filter_map(|(index, edge)| import_key(edge).map(|key| (key, index)))
        .collect();
    if ast_index.is_empty() {
        return;
    }
    let mut drop_ast: HashSet<usize> = HashSet::new();
    let mut drop_lexical: HashSet<usize> = HashSet::new();
    for (index, edge) in lexical.iter().enumerate() {
        let Some(position) = import_key(edge).and_then(|key| ast_index.get(&key).copied()) else {
            continue;
        };
        let counterpart = &ast[position];
        if edge.id == counterpart.id {
            drop_ast.insert(position);
        } else if edge.target.is_none() && counterpart.target.is_some() {
            drop_lexical.insert(index);
        } else if edge.target.is_some() && counterpart.target.is_none() {
            drop_ast.insert(position);
        }
    }
    let mut position = 0usize;
    lexical.retain(|_| {
        let keep = !drop_lexical.contains(&position);
        position += 1;
        keep
    });
    let mut position = 0usize;
    ast.retain(|_| {
        let keep = !drop_ast.contains(&position);
        position += 1;
        keep
    });
}
