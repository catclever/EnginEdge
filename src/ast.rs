use anyhow::{anyhow, Result};
use std::fs;
use std::path::Path;
use serde_json::{json, Value};
use tree_sitter::{Node, Parser};

pub fn get_language(extension: &str) -> Result<tree_sitter::Language> {
    match extension {
        "rs" => Ok(tree_sitter_rust::LANGUAGE.into()),
        "go" => Ok(tree_sitter_go::LANGUAGE.into()),
        "ts" | "tsx" => Ok(tree_sitter_typescript::LANGUAGE_TYPESCRIPT.into()),
        "js" | "jsx" => Ok(tree_sitter_javascript::LANGUAGE.into()),
        "py" => Ok(tree_sitter_python::LANGUAGE.into()),
        "rb" => Ok(tree_sitter_ruby::LANGUAGE.into()),
        _ => Err(anyhow!("Unsupported file extension: {}", extension)),
    }
}

pub fn get_language_for_file(file_path: &str) -> Result<tree_sitter::Language> {
    let path = Path::new(file_path);
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .ok_or_else(|| anyhow!("No file extension found"))?;
    get_language(ext)
}

fn is_outline_node(node: Node<'_>) -> bool {
    let kind = node.kind();
    match kind {
        "function_item"
        | "impl_item"
        | "struct_item"
        | "enum_item"
        | "trait_item"
        | "const_item"
        | "static_item"
        | "type_item"
        | "method_declaration"
        | "interface_declaration"
        | "method_definition"
        | "method"
        | "class"
        | "function"
        | "type_alias_declaration"
        | "enum_declaration"
        | "decorated_definition" => true,

        // For Python decorated functions/classes, let decorated_definition handle it
        // so decorators are included in outline, reading, and replacement without duplicates.
        "function_definition" | "class_definition" => node
            .parent()
            .map(|p| p.kind() != "decorated_definition")
            .unwrap_or(true),

        // For function_declaration and class_declaration:
        // if parent is export_statement, let export_statement handle it
        // so the export keyword is included in symbol reading and replacement.
        "function_declaration" | "class_declaration" => {
            if let Some(parent) = node.parent() {
                parent.kind() != "export_statement"
            } else {
                true
            }
        }

        // Top-level or block-level variable declarations (const, let, var)
        "lexical_declaration" | "variable_declaration" => {
            if let Some(parent) = node.parent() {
                parent.kind() != "export_statement"
            } else {
                true
            }
        }

        // Export statements containing a declaration
        "export_statement" => {
            for i in 0..node.child_count() {
                if let Some(child) = node.child(i) {
                    if matches!(
                        child.kind(),
                        "declaration"
                            | "lexical_declaration"
                            | "variable_declaration"
                            | "function_declaration"
                            | "class_declaration"
                            | "type_alias_declaration"
                            | "interface_declaration"
                    ) {
                        return true;
                    }
                }
            }
            false
        }

        _ => false,
    }
}

fn extract_type_name(node: Node<'_>, source_code: &[u8]) -> Option<String> {
    match node.kind() {
        "type_identifier" | "identifier" => node.utf8_text(source_code).ok().map(|s| s.to_string()),
        "generic_type" => node
            .child_by_field_name("type")
            .and_then(|t| extract_type_name(t, source_code)),
        "scoped_type_identifier" => node
            .child_by_field_name("name")
            .and_then(|n| extract_type_name(n, source_code)),
        _ => {
            for i in 0..node.child_count() {
                if let Some(child) = node.child(i) {
                    if matches!(child.kind(), "type_identifier" | "identifier") {
                        if let Ok(name) = child.utf8_text(source_code) {
                            return Some(name.to_string());
                        }
                    }
                }
            }
            None
        }
    }
}

fn extract_go_receiver_type(node: Node<'_>, source_code: &[u8]) -> Option<String> {
    if node.kind() != "method_declaration" {
        return None;
    }
    let receiver = node.child_by_field_name("receiver")?;
    let mut stack = vec![receiver];
    while let Some(curr) = stack.pop() {
        if curr.kind() == "type_identifier" {
            if let Ok(text) = curr.utf8_text(source_code) {
                return Some(text.to_string());
            }
        }
        for i in (0..curr.child_count()).rev() {
            if let Some(child) = curr.child(i) {
                stack.push(child);
            }
        }
    }
    None
}

fn extract_name<'a>(node: Node<'a>, source_code: &'a [u8]) -> Option<String> {
    if node.kind() == "impl_item" {
        if let Some(type_node) = node.child_by_field_name("type") {
            if let Some(name) = extract_type_name(type_node, source_code) {
                return Some(name);
            }
        }
    }

    // 1. Direct identifier check among immediate children
    for i in 0..node.child_count() {
        if let Some(child) = node.child(i) {
            let k = child.kind();
            if k == "identifier"
                || k == "type_identifier"
                || k == "field_identifier"
                || k == "property_identifier"
                || k == "name"
            {
                if let Ok(name) = child.utf8_text(source_code) {
                    return Some(name.to_string());
                }
            }
        }
    }

    // 2. Special node kinds where name is nested
    match node.kind() {
        "export_statement" => {
            for i in 0..node.child_count() {
                if let Some(child) = node.child(i) {
                    if let Some(name) = extract_name(child, source_code) {
                        return Some(name);
                    }
                }
            }
        }
        "lexical_declaration" | "variable_declaration" => {
            for i in 0..node.child_count() {
                if let Some(child) = node.child(i) {
                    if child.kind() == "variable_declarator" {
                        if let Some(name) = extract_name(child, source_code) {
                            return Some(name);
                        }
                    }
                }
            }
        }
        "variable_declarator" => {
            for i in 0..node.child_count() {
                if let Some(child) = node.child(i) {
                    if child.kind() == "identifier" {
                        if let Ok(name) = child.utf8_text(source_code) {
                            return Some(name.to_string());
                        }
                    }
                }
            }
        }
        "decorated_definition" => {
            for i in 0..node.child_count() {
                if let Some(child) = node.child(i) {
                    if child.kind() == "function_definition" || child.kind() == "class_definition" {
                        if let Some(name) = extract_name(child, source_code) {
                            return Some(name);
                        }
                    }
                }
            }
        }
        _ => {}
    }

    None
}

struct SymbolEntry<'a> {
    node: Node<'a>,
    name: String,
    path: Vec<String>,
    qualified_name: String,
    start_line: usize,
    end_line: usize,
}

fn collect_symbols<'a>(
    node: Node<'a>,
    source_code: &'a [u8],
    scope: &mut Vec<String>,
    out: &mut Vec<SymbolEntry<'a>>,
) {
    if is_outline_node(node) {
        if let Some(name) = extract_name(node, source_code) {
            let mut pushed_receiver = false;
            if scope.is_empty() {
                if let Some(recv_type) = extract_go_receiver_type(node, source_code) {
                    scope.push(recv_type);
                    pushed_receiver = true;
                }
            }

            scope.push(name.clone());
            out.push(SymbolEntry {
                node,
                name,
                path: scope.clone(),
                qualified_name: scope.join("."),
                start_line: node.start_position().row + 1,
                end_line: node.end_position().row + 1,
            });

            for i in 0..node.child_count() {
                if let Some(child) = node.child(i) {
                    collect_symbols(child, source_code, scope, out);
                }
            }

            scope.pop();
            if pushed_receiver {
                scope.pop();
            }
            return;
        }

        let anon_name = "<anonymous>".to_string();
        let qualified_name = if scope.is_empty() {
            anon_name.clone()
        } else {
            format!("{}.{}", scope.join("."), anon_name)
        };
        let mut path = scope.clone();
        path.push(anon_name.clone());
        out.push(SymbolEntry {
            node,
            name: anon_name,
            path,
            qualified_name,
            start_line: node.start_position().row + 1,
            end_line: node.end_position().row + 1,
        });
    }

    for i in 0..node.child_count() {
        if let Some(child) = node.child(i) {
            collect_symbols(child, source_code, scope, out);
        }
    }
}

fn clean_and_split_symbol_path(symbol_path: &str) -> Vec<String> {
    let mut clean = symbol_path.trim();
    const PREFIXES: &[&str] = &[
        "export ",
        "default ",
        "async ",
        "const ",
        "let ",
        "var ",
        "function ",
        "pub ",
        "fn ",
        "def ",
        "class ",
    ];

    loop {
        let mut stripped = false;
        for prefix in PREFIXES {
            if let Some(rest) = clean.strip_prefix(prefix) {
                clean = rest.trim_start();
                stripped = true;
                break;
            }
        }
        if !stripped {
            break;
        }
    }

    clean
        .split("::")
        .flat_map(|s| s.split('#'))
        .flat_map(|s| s.split('.'))
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| s.to_string())
        .collect()
}

fn format_candidates(entries: &[&SymbolEntry<'_>]) -> String {
    entries
        .iter()
        .map(|e| format!("{} (lines {}-{})", e.qualified_name, e.start_line, e.end_line))
        .collect::<Vec<_>>()
        .join(", ")
}

fn resolve_symbol_node<'a>(
    root: Node<'a>,
    source_code: &'a [u8],
    symbol_path: &str,
) -> Result<SymbolEntry<'a>> {
    let mut entries = Vec::new();
    let mut scope = Vec::new();
    collect_symbols(root, source_code, &mut scope, &mut entries);

    let segments = clean_and_split_symbol_path(symbol_path);
    if segments.is_empty() {
        return Err(anyhow!("Empty symbol_path"));
    }

    if segments.len() >= 2 {
        let exact_matches: Vec<&SymbolEntry<'a>> =
            entries.iter().filter(|e| e.path == segments).collect();
        let matches: Vec<&SymbolEntry<'a>> = if !exact_matches.is_empty() {
            exact_matches
        } else {
            entries
                .iter()
                .filter(|e| {
                    e.path.len() >= segments.len()
                        && e.path[e.path.len() - segments.len()..] == segments[..]
                })
                .collect()
        };

        if matches.len() == 1 {
            let matched = matches[0];
            return Ok(SymbolEntry {
                node: matched.node,
                name: matched.name.clone(),
                path: matched.path.clone(),
                qualified_name: matched.qualified_name.clone(),
                start_line: matched.start_line,
                end_line: matched.end_line,
            });
        }

        if matches.len() > 1 {
            return Err(anyhow!(
                "Ambiguous symbol '{}': found {} matches: {}. Please specify a more complete qualified symbol_path.",
                symbol_path,
                matches.len(),
                format_candidates(&matches)
            ));
        }

        let tail = segments.last().map(String::as_str).unwrap_or("");
        let tail_candidates: Vec<&SymbolEntry<'a>> =
            entries.iter().filter(|e| e.name == tail).collect();
        if tail_candidates.is_empty() {
            return Err(anyhow!("Symbol {} not found in file", symbol_path));
        }
        return Err(anyhow!(
            "Symbol '{}' not found in file. Did you mean: {}?",
            symbol_path,
            format_candidates(&tail_candidates)
        ));
    }

    let target_name = &segments[0];
    let matches: Vec<&SymbolEntry<'a>> =
        entries.iter().filter(|e| &e.name == target_name).collect();

    match matches.len() {
        0 => Err(anyhow!("Symbol {} not found in file", symbol_path)),
        1 => {
            let matched = matches[0];
            Ok(SymbolEntry {
                node: matched.node,
                name: matched.name.clone(),
                path: matched.path.clone(),
                qualified_name: matched.qualified_name.clone(),
                start_line: matched.start_line,
                end_line: matched.end_line,
            })
        }
        n => Err(anyhow!(
            "Ambiguous symbol '{}': found {} matches: {}. Please specify a qualified symbol_path (e.g. ClassName.method_name).",
            symbol_path,
            n,
            format_candidates(&matches)
        )),
    }
}

fn line_indent_info(source: &[u8], start_byte: usize) -> (usize, Option<&str>) {
    let mut line_start = start_byte;
    while line_start > 0 && source[line_start - 1] != b'\n' {
        line_start -= 1;
    }

    let prefix = &source[line_start..start_byte];
    if prefix.iter().all(|b| *b == b' ' || *b == b'\t') {
        (line_start, std::str::from_utf8(prefix).ok())
    } else {
        (start_byte, None)
    }
}

fn leading_ws(line: &str) -> &str {
    let len = line
        .bytes()
        .take_while(|b| *b == b' ' || *b == b'\t')
        .count();
    &line[..len]
}

fn normalize_replacement_indentation(
    new_code: &str,
    base_indent: &str,
    trim_trailing_newline: bool,
) -> String {
    let mut cleaned = new_code.trim_start_matches(|c| c == '\r' || c == '\n');
    if trim_trailing_newline {
        if let Some(stripped) = cleaned.strip_suffix("\r\n") {
            cleaned = stripped;
        } else if let Some(stripped) = cleaned.strip_suffix('\n') {
            cleaned = stripped;
        }
    }

    let line_ending = if cleaned.contains("\r\n") { "\r\n" } else { "\n" };
    let first_line = cleaned.split(line_ending).next().unwrap_or("");
    let first_indent = leading_ws(first_line);

    if first_indent == base_indent {
        return cleaned.to_string();
    }

    let lines: Vec<&str> = cleaned.split(line_ending).collect();
    let mut normalized = Vec::with_capacity(lines.len());
    for line in lines {
        if line.trim().is_empty() {
            normalized.push(String::new());
        } else if !first_indent.is_empty() && line.starts_with(first_indent) {
            normalized.push(format!("{}{}", base_indent, &line[first_indent.len()..]));
        } else if first_indent.is_empty() {
            normalized.push(format!("{}{}", base_indent, line));
        } else {
            normalized.push(line.to_string());
        }
    }

    normalized.join(line_ending)
}

pub fn read_symbol(file_path: &str, symbol_path: &str) -> Result<Value> {
    let validated_path = crate::security::validate_path(file_path)?;
    let file_path = validated_path.to_str().ok_or_else(|| anyhow!("Invalid UTF-8 in path"))?;
    let language = get_language_for_file(file_path)?;
    let mut parser = Parser::new();
    parser.set_language(&language)?;

    let source_code = fs::read(file_path)?;
    let tree = parser
        .parse(&source_code, None)
        .ok_or_else(|| anyhow!("Failed to parse code"))?;

    let entry = resolve_symbol_node(tree.root_node(), &source_code, symbol_path)?;
    let (read_start, _) = line_indent_info(&source_code, entry.node.start_byte());
    let slice = &source_code[read_start..entry.node.end_byte()];
    let code = std::str::from_utf8(slice)?.to_string();

    Ok(json!({
        "file": file_path,
        "symbol": symbol_path,
        "qualified_name": entry.qualified_name,
        "start_line": entry.start_line,
        "end_line": entry.end_line,
        "code": code,
    }))
}

pub fn replace_symbol(file_path: &str, symbol_path: &str, new_code: &str) -> Result<Value> {
    let validated_path = crate::security::validate_path(file_path)?;
    let file_path = validated_path.to_str().ok_or_else(|| anyhow!("Invalid UTF-8 in path"))?;
    let language = get_language_for_file(file_path)?;
    let mut parser = Parser::new();
    parser.set_language(&language)?;

    let source_code = fs::read(file_path)?;
    let tree = parser
        .parse(&source_code, None)
        .ok_or_else(|| anyhow!("Failed to parse code"))?;

    let entry = resolve_symbol_node(tree.root_node(), &source_code, symbol_path)?;

    let node_start_byte = entry.node.start_byte();
    let end_byte = entry.node.end_byte();
    let (splice_start, base_indent_opt) = line_indent_info(&source_code, node_start_byte);

    let replacement = if let Some(base_indent) = base_indent_opt {
        let next_starts_with_newline = source_code[end_byte..].starts_with(b"\n")
            || source_code[end_byte..].starts_with(b"\r\n");
        normalize_replacement_indentation(new_code, base_indent, next_starts_with_newline)
    } else {
        new_code.to_string()
    };

    let mut new_source = Vec::new();
    new_source.extend_from_slice(&source_code[..splice_start]);
    new_source.extend_from_slice(replacement.as_bytes());
    new_source.extend_from_slice(&source_code[end_byte..]);

    // Syntax validation
    let mut validation_parser = Parser::new();
    validation_parser.set_language(&language)?;
    let new_tree = validation_parser
        .parse(&new_source, None)
        .ok_or_else(|| anyhow!("Failed to parse replaced code"))?;

    if new_tree.root_node().has_error() {
        return Err(anyhow!("Syntax error introduced by replacement"));
    }

    fs::write(file_path, &new_source)?;

    Ok(json!({
        "file": file_path,
        "symbol": symbol_path,
        "resolved_symbol": entry.qualified_name,
        "start_line": entry.start_line,
        "end_line": entry.end_line,
        "status": "replaced",
    }))
}

pub fn get_outline(file_path: &str) -> Result<Value> {
    let validated_path = crate::security::validate_path(file_path)?;
    let file_path = validated_path.to_str().ok_or_else(|| anyhow!("Invalid UTF-8 in path"))?;
    let language = get_language_for_file(file_path)?;
    let mut parser = Parser::new();
    parser.set_language(&language)?;

    let source_code = fs::read(file_path)?;
    let tree = parser
        .parse(&source_code, None)
        .ok_or_else(|| anyhow!("Failed to parse code"))?;

    let mut entries = Vec::new();
    let mut scope = Vec::new();
    collect_symbols(tree.root_node(), &source_code, &mut scope, &mut entries);

    let symbols: Vec<Value> = entries
        .into_iter()
        .map(|entry| {
            let start_pos = entry.node.start_position();
            let end_pos = entry.node.end_position();
            json!({
                "kind": entry.node.kind(),
                "name": entry.name,
                "qualified_name": entry.qualified_name,
                "range": {
                    "start": {
                        "row": start_pos.row,
                        "column": start_pos.column,
                    },
                    "end": {
                        "row": end_pos.row,
                        "column": end_pos.column,
                    }
                }
            })
        })
        .collect();

    Ok(json!({
        "file": file_path,
        "symbols": symbols,
    }))
}

fn is_import_node(kind: &str) -> bool {
    matches!(
        kind,
        "use_declaration"
            | "import_declaration"
            | "import_statement"
            | "import_from_statement"
    )
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct ImportInfo {
    pub kind: String,
    pub text: String,
    pub start_line: usize,
    pub end_line: usize,
    pub start_byte: usize,
    pub end_byte: usize,
}

pub fn list_imports(file_path: &str) -> Result<Vec<ImportInfo>> {
    let validated_path = crate::security::validate_path(file_path)?;
    let file_path = validated_path.to_str().ok_or_else(|| anyhow!("Invalid UTF-8 in path"))?;
    let language = get_language_for_file(file_path)?;
    let mut parser = Parser::new();
    parser.set_language(&language)?;

    let source_code = fs::read(file_path)?;
    let tree = parser
        .parse(&source_code, None)
        .ok_or_else(|| anyhow!("Failed to parse code"))?;

    let mut imports = Vec::new();
    let root = tree.root_node();
    for i in 0..root.child_count() {
        if let Some(child) = root.child(i) {
            if is_import_node(child.kind()) {
                if let Ok(text) = child.utf8_text(&source_code) {
                    imports.push(ImportInfo {
                        kind: child.kind().to_string(),
                        text: text.trim().to_string(),
                        start_line: child.start_position().row + 1,
                        end_line: child.end_position().row + 1,
                        start_byte: child.start_byte(),
                        end_byte: child.end_byte(),
                    });
                }
            }
        }
    }
    Ok(imports)
}

pub fn add_import(file_path: &str, statement: &str) -> Result<Value> {
    let validated_path = crate::security::validate_path(file_path)?;
    let file_path = validated_path.to_str().ok_or_else(|| anyhow!("Invalid UTF-8 in path"))?;
    let language = get_language_for_file(file_path)?;
    let mut parser = Parser::new();
    parser.set_language(&language)?;

    let source_code = fs::read(file_path)?;
    let tree = parser
        .parse(&source_code, None)
        .ok_or_else(|| anyhow!("Failed to parse code"))?;

    let trimmed_statement = statement.trim();
    if trimmed_statement.is_empty() {
        return Err(anyhow!("Import statement cannot be empty"));
    }

    let existing_imports = list_imports(file_path)?;
    for imp in &existing_imports {
        if imp.text.trim() == trimmed_statement {
            return Ok(json!({
                "status": "noop",
                "message": "Import already exists",
                "statement": trimmed_statement,
                "file": file_path
            }));
        }
    }

    let insert_pos;
    let insert_text;

    if let Some(last_import) = existing_imports.last() {
        insert_pos = last_import.end_byte;
        insert_text = format!("\n{}", trimmed_statement);
    } else {
        let root = tree.root_node();
        let mut header_end = 0;
        for i in 0..root.child_count() {
            if let Some(child) = root.child(i) {
                let kind = child.kind();
                if kind == "comment" || kind == "inner_attribute_item" || kind == "shebang" {
                    header_end = child.end_byte();
                } else if kind == "expression_statement" {
                    if let Some(c0) = child.child(0) {
                        if c0.kind() == "string" && header_end == 0 {
                            header_end = child.end_byte();
                        }
                    }
                    break;
                } else {
                    break;
                }
            }
        }

        if header_end > 0 {
            insert_pos = header_end;
            insert_text = format!("\n\n{}\n", trimmed_statement);
        } else {
            insert_pos = 0;
            insert_text = format!("{}\n\n", trimmed_statement);
        }
    }

    let mut new_source = Vec::new();
    new_source.extend_from_slice(&source_code[..insert_pos]);
    new_source.extend_from_slice(insert_text.as_bytes());
    new_source.extend_from_slice(&source_code[insert_pos..]);

    let mut validation_parser = Parser::new();
    validation_parser.set_language(&language)?;
    let new_tree = validation_parser
        .parse(&new_source, None)
        .ok_or_else(|| anyhow!("Failed to parse code with added import"))?;

    if new_tree.root_node().has_error() {
        return Err(anyhow!("Syntax error introduced by import statement: '{}'", trimmed_statement));
    }

    fs::write(file_path, &new_source)?;

    Ok(json!({
        "status": "success",
        "action": "add",
        "statement": trimmed_statement,
        "file": file_path
    }))
}

pub fn prune_imports(file_path: &str, auto_remove: bool) -> Result<Value> {
    let validated_path = crate::security::validate_path(file_path)?;
    let file_path = validated_path.to_str().ok_or_else(|| anyhow!("Invalid UTF-8 in path"))?;
    let language = get_language_for_file(file_path)?;
    let mut parser = Parser::new();
    parser.set_language(&language)?;

    let source_code = fs::read(file_path)?;
    let tree = parser
        .parse(&source_code, None)
        .ok_or_else(|| anyhow!("Failed to parse code"))?;

    let root = tree.root_node();
    let existing_imports = list_imports(file_path)?;
    if existing_imports.is_empty() {
        return Ok(json!({
            "status": "noop",
            "message": "No imports found in file",
            "file": file_path,
            "unused_imports": []
        }));
    }

    let mut used_identifiers = std::collections::HashSet::new();
    let mut nodes_to_visit = vec![root];
    while let Some(current) = nodes_to_visit.pop() {
        if is_import_node(current.kind()) {
            continue;
        }
        if matches!(current.kind(), "identifier" | "type_identifier") {
            if let Ok(name) = current.utf8_text(&source_code) {
                used_identifiers.insert(name.to_string());
            }
        }
        for i in (0..current.child_count()).rev() {
            if let Some(child) = current.child(i) {
                nodes_to_visit.push(child);
            }
        }
    }

    let mut unused_imports = Vec::new();
    let mut ranges_to_remove = Vec::new();

    for imp in &existing_imports {
        let mut symbols = Vec::new();
        let imp_node = find_node_at_range(root, imp.start_byte, imp.end_byte);
        if let Some(node) = imp_node {
            collect_import_symbols(node, &source_code, &mut symbols);
            let is_used = symbols.is_empty() || symbols.iter().any(|sym| used_identifiers.contains(sym));
            if !is_used {
                unused_imports.push(imp.text.clone());
                ranges_to_remove.push((imp.start_byte, imp.end_byte));
            }
        }
    }

    if auto_remove && !ranges_to_remove.is_empty() {
        ranges_to_remove.sort_by_key(|a| std::cmp::Reverse(a.0));
        let mut new_source = source_code.clone();
        for (start, end) in ranges_to_remove {
            let mut end_with_nl = end;
            if end_with_nl < new_source.len() && new_source[end_with_nl] == b'\n' {
                end_with_nl += 1;
            }
            new_source.drain(start..end_with_nl);
        }

        let mut validation_parser = Parser::new();
        validation_parser.set_language(&language)?;
        if let Some(new_tree) = validation_parser.parse(&new_source, None) {
            if !new_tree.root_node().has_error() {
                fs::write(file_path, &new_source)?;
                return Ok(json!({
                    "status": "pruned",
                    "file": file_path,
                    "removed_imports": unused_imports
                }));
            }
        }
    }

    Ok(json!({
        "status": if unused_imports.is_empty() { "clean" } else { "detected" },
        "file": file_path,
        "unused_imports": unused_imports
    }))
}

fn find_node_at_range<'a>(root: Node<'a>, start_byte: usize, end_byte: usize) -> Option<Node<'a>> {
    let mut to_visit = vec![root];
    while let Some(curr) = to_visit.pop() {
        if curr.start_byte() == start_byte && curr.end_byte() == end_byte {
            return Some(curr);
        }
        for i in 0..curr.child_count() {
            if let Some(child) = curr.child(i) {
                if child.start_byte() <= start_byte && child.end_byte() >= end_byte {
                    to_visit.push(child);
                }
            }
        }
    }
    None
}

fn collect_import_symbols(node: Node, source_code: &[u8], symbols: &mut Vec<String>) {
    let mut to_visit = vec![node];
    while let Some(curr) = to_visit.pop() {
        let kind = curr.kind();
        if kind == "wildcard_import" || kind == "use_wildcard" {
            return;
        }
        if kind == "identifier" || kind == "type_identifier" {
            if let Ok(text) = curr.utf8_text(source_code) {
                symbols.push(text.to_string());
            }
        }
        for i in (0..curr.child_count()).rev() {
            if let Some(child) = curr.child(i) {
                to_visit.push(child);
            }
        }
    }
}

pub fn manage_imports(
    file_path: &str,
    action: &str,
    statement: Option<&str>,
    auto_remove: Option<bool>,
) -> Result<Value> {
    match action {
        "list" => {
            let imports = list_imports(file_path)?;
            Ok(json!({
                "file": file_path,
                "total_imports": imports.len(),
                "imports": imports
            }))
        }
        "add" => {
            let stmt = statement.ok_or_else(|| anyhow!("'statement' argument is required for action 'add'"))?;
            add_import(file_path, stmt)
        }
        "prune" => {
            let remove = auto_remove.unwrap_or(false);
            prune_imports(file_path, remove)
        }
        _ => Err(anyhow!("Unsupported action '{}'. Expected 'list', 'add', or 'prune'", action)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_get_language() {
        assert!(get_language("rs").is_ok());
        assert!(get_language("go").is_ok());
        assert!(get_language("ts").is_ok());
        assert!(get_language("js").is_ok());
        assert!(get_language("py").is_ok());
        assert!(get_language("rb").is_ok());
        assert!(get_language("cpp").is_err());
    }

    #[test]
    fn test_get_outline() {
        // Write a small temp rs file
        let temp_dir = tempfile::tempdir_in(std::env::current_dir().unwrap()).unwrap();
        let temp_dir = temp_dir.path();
        let file_path = temp_dir.join("test_outline.rs");
        let code = r#"
            struct Point { x: i32, y: i32 }
            fn add(a: i32, b: i32) -> i32 { a + b }
        "#;
        std::fs::write(&file_path, code).unwrap();

        let outline = get_outline(file_path.to_str().unwrap()).unwrap();
        let symbols = outline.get("symbols").unwrap().as_array().unwrap();

        assert_eq!(symbols.len(), 2);

        let s1 = &symbols[0];
        assert_eq!(s1["kind"], "struct_item");
        assert_eq!(s1["name"], "Point");

        let s2 = &symbols[1];
        assert_eq!(s2["kind"], "function_item");
        assert_eq!(s2["name"], "add");

        std::fs::remove_file(file_path).unwrap();
    }

    #[test]
    fn test_read_symbol() {
        let temp_dir = tempfile::tempdir_in(std::env::current_dir().unwrap()).unwrap();
        let temp_dir = temp_dir.path();
        let file_path = temp_dir.join("test_read_symbol.rs");
        let code = r#"
            struct Point { x: i32, y: i32 }
            impl Point {
                fn add_impl(a: i32, b: i32) -> i32 { a + b }
            }
            fn add(a: i32, b: i32) -> i32 { a + b }
        "#;
        std::fs::write(&file_path, code).unwrap();

        let result = read_symbol(file_path.to_str().unwrap(), "add").unwrap();
        let read_code = result.get("code").unwrap().as_str().unwrap();
        assert_eq!(read_code, "            fn add(a: i32, b: i32) -> i32 { a + b }");

        // Qualified impl method via :: and .
        let result_colon = read_symbol(file_path.to_str().unwrap(), "Point::add_impl").unwrap();
        assert_eq!(
            result_colon.get("code").unwrap().as_str().unwrap(),
            "                fn add_impl(a: i32, b: i32) -> i32 { a + b }"
        );
        assert_eq!(result_colon["qualified_name"], "Point.add_impl");

        let result_dot = read_symbol(file_path.to_str().unwrap(), "Point.add_impl").unwrap();
        assert_eq!(
            result_dot.get("code").unwrap().as_str().unwrap(),
            "                fn add_impl(a: i32, b: i32) -> i32 { a + b }"
        );

        // Wrong qualifier must fail instead of falling back to bare tail name
        let result_wrong_qual = read_symbol(file_path.to_str().unwrap(), "OtherStruct::add");
        assert!(result_wrong_qual.is_err());

        let result_err = read_symbol(file_path.to_str().unwrap(), "non_existent");
        assert!(result_err.is_err());

        std::fs::remove_file(file_path).unwrap();
    }

    #[test]
    fn test_replace_symbol() {
        let temp_dir = tempfile::tempdir_in(std::env::current_dir().unwrap()).unwrap();
        let temp_dir = temp_dir.path();
        let file_path = temp_dir.join("test_replace_symbol.rs");
        let code = r#"
            struct Point { x: i32, y: i32 }
            fn add(a: i32, b: i32) -> i32 { a + b }
        "#;
        std::fs::write(&file_path, code).unwrap();

        // valid replacement
        let res = replace_symbol(file_path.to_str().unwrap(), "add", "fn add(a: i32, b: i32) -> i32 { a + b + 1 }");
        assert!(res.is_ok());

        let new_code = std::fs::read_to_string(&file_path).unwrap();
        assert!(new_code.contains("a + b + 1"));

        // invalid replacement should fail
        let res2 = replace_symbol(file_path.to_str().unwrap(), "Point", "struct Point { x: i32, y: i32, ");
        assert!(res2.is_err());
        assert_eq!(res2.unwrap_err().to_string(), "Syntax error introduced by replacement");

        std::fs::remove_file(file_path).unwrap();
    }

    #[test]
    fn test_manage_imports() {
        let temp_dir = tempfile::tempdir_in(std::env::current_dir().unwrap()).unwrap();
        let temp_dir = temp_dir.path();
        let file_path = temp_dir.join("test_imports.py");
        let initial_code = r#""""Module docstring."""
import sys

def main():
    print(sys.version)
"#;
        std::fs::write(&file_path, initial_code).unwrap();
        let path_str = file_path.to_str().unwrap();

        // 1. List imports
        let list_res = manage_imports(path_str, "list", None, None).unwrap();
        assert_eq!(list_res["total_imports"], 1);

        // 2. Add new import
        let add_res = manage_imports(path_str, "add", Some("import os"), None).unwrap();
        assert_eq!(add_res["status"], "success");

        let updated_code = std::fs::read_to_string(&file_path).unwrap();
        assert!(updated_code.contains("import os"));

        // 3. Add duplicate import (noop)
        let dup_res = manage_imports(path_str, "add", Some("import os"), None).unwrap();
        assert_eq!(dup_res["status"], "noop");

        // 4. Prune unused imports: 'os' is unused, 'sys' is used
        let prune_res = manage_imports(path_str, "prune", None, Some(false)).unwrap();
        let unused = prune_res["unused_imports"].as_array().unwrap();
        assert!(unused.iter().any(|u| u.as_str().unwrap() == "import os"));

        // 5. Auto-remove unused imports
        let remove_res = manage_imports(path_str, "prune", None, Some(true)).unwrap();
        assert_eq!(remove_res["status"], "pruned");

        let final_code = std::fs::read_to_string(&file_path).unwrap();
        assert!(!final_code.contains("import os"));
        assert!(final_code.contains("import sys"));

        std::fs::remove_file(file_path).unwrap();
    }

    #[test]
    fn test_javascript_arrow_functions_and_constants() {
        let temp_dir = tempfile::tempdir_in(std::env::current_dir().unwrap()).unwrap();
        let temp_dir = temp_dir.path();
        let file_path = temp_dir.join("test_js.js");
        let initial_code = r#"export const encode = (phrase, key) => {
  throw new Error('Remove encode statement');
};

export const decode = (phrase, key) => {
  throw new Error('Remove decode statement');
};

const LOCALES = {
  US: 'en-US'
};
"#;
        std::fs::write(&file_path, initial_code).unwrap();
        let path_str = file_path.to_str().unwrap();

        // 1. Outline symbols
        let outline = get_outline(path_str).unwrap();
        let symbols = outline["symbols"].as_array().unwrap();
        let names: Vec<&str> = symbols.iter().map(|s| s["name"].as_str().unwrap()).collect();
        assert!(names.contains(&"encode"), "Expected encode in outline: {:?}", names);
        assert!(names.contains(&"decode"), "Expected decode in outline: {:?}", names);
        assert!(names.contains(&"LOCALES"), "Expected LOCALES in outline: {:?}", names);

        // 2. Read symbol
        let encode_sym = read_symbol(path_str, "encode").unwrap();
        assert!(encode_sym["code"].as_str().unwrap().contains("export const encode"));

        let locales_sym = read_symbol(path_str, "LOCALES").unwrap();
        assert!(locales_sym["code"].as_str().unwrap().contains("const LOCALES"));

        // 3. Read symbol with prefix
        let encode_with_prefix = read_symbol(path_str, "export const encode").unwrap();
        assert!(encode_with_prefix["code"].as_str().unwrap().contains("export const encode"));

        // 4. Replace symbol
        let new_encode = r#"export const encode = (phrase, key) => {
  return phrase;
};"#;
        let replace_res = replace_symbol(path_str, "encode", new_encode);
        assert!(replace_res.is_ok(), "Failed to replace encode: {:?}", replace_res);

        let updated_code = std::fs::read_to_string(&file_path).unwrap();
        assert!(updated_code.contains("return phrase;"));
        assert!(!updated_code.contains("Remove encode statement"));
        assert!(updated_code.contains("Remove decode statement"));

        // 5. Replace non-exported constant
        let new_locales = r#"const LOCALES = {
  US: 'en-US',
  NL: 'nl-NL'
};"#;
        let replace_locales_res = replace_symbol(path_str, "LOCALES", new_locales);
        assert!(replace_locales_res.is_ok());

        let final_code = std::fs::read_to_string(&file_path).unwrap();
        assert!(final_code.contains("NL: 'nl-NL'"));

        std::fs::remove_file(file_path).unwrap();
    }

    #[test]
    fn test_python_qualified_symbol_disambiguation() {
        let temp_dir = tempfile::tempdir_in(std::env::current_dir().unwrap()).unwrap();
        let file_path = temp_dir.path().join("multi_class.py");
        let initial_code = "\
class ClassA:
    def __init__(self, a):
        self.a = a

    def _setup(self):
        return 'A'


class ClassB:
    def __init__(self, b):
        self.b = b

    def _setup(self):
        return 'B'
";
        std::fs::write(&file_path, initial_code).unwrap();
        let path_str = file_path.to_str().unwrap();

        // 1. Outline exposes qualified_name
        let outline = get_outline(path_str).unwrap();
        let qnames: Vec<&str> = outline["symbols"]
            .as_array()
            .unwrap()
            .iter()
            .map(|s| s["qualified_name"].as_str().unwrap())
            .collect();
        assert!(qnames.contains(&"ClassA.__init__"), "qnames: {:?}", qnames);
        assert!(qnames.contains(&"ClassB.__init__"), "qnames: {:?}", qnames);
        assert!(qnames.contains(&"ClassA._setup"), "qnames: {:?}", qnames);
        assert!(qnames.contains(&"ClassB._setup"), "qnames: {:?}", qnames);

        // 2. Bare ambiguous symbol must error with candidates
        let ambig_read = read_symbol(path_str, "__init__");
        assert!(ambig_read.is_err());
        let err_msg = ambig_read.unwrap_err().to_string();
        assert!(err_msg.contains("Ambiguous"), "err: {}", err_msg);
        assert!(err_msg.contains("ClassA.__init__"), "err: {}", err_msg);
        assert!(err_msg.contains("ClassB.__init__"), "err: {}", err_msg);

        let ambig_replace = replace_symbol(
            path_str,
            "__init__",
            "def __init__(self):\n    pass",
        );
        assert!(ambig_replace.is_err());
        assert_eq!(std::fs::read_to_string(&file_path).unwrap(), initial_code);

        // 3. Wrong qualifier must NOT touch ClassA
        let wrong_qual = replace_symbol(
            path_str,
            "ClassC.__init__",
            "def __init__(self):\n    pass",
        );
        assert!(wrong_qual.is_err());
        let wrong_msg = wrong_qual.unwrap_err().to_string();
        assert!(wrong_msg.contains("ClassA.__init__"), "err: {}", wrong_msg);
        assert_eq!(std::fs::read_to_string(&file_path).unwrap(), initial_code);

        // 4. Qualified ClassB.__init__ replaces only ClassB.__init__
        let ok_replace = replace_symbol(
            path_str,
            "ClassB.__init__",
            "    def __init__(self, b, extra=1):\n        self.b = b + extra",
        );
        assert!(ok_replace.is_ok(), "replace failed: {:?}", ok_replace);

        let updated = std::fs::read_to_string(&file_path).unwrap();
        assert!(updated.contains("    def __init__(self, a):\n        self.a = a"));
        assert!(updated.contains("    def __init__(self, b, extra=1):\n        self.b = b + extra"));
        assert!(!updated.contains("        def __init__"), "Indentation doubled!\n{}", updated);

        // 5. read_symbol on ClassB.__init__ returns consistent 4-space indentation
        let sym_b = read_symbol(path_str, "ClassB.__init__").unwrap();
        assert_eq!(
            sym_b["code"].as_str().unwrap(),
            "    def __init__(self, b, extra=1):\n        self.b = b + extra"
        );
    }

    #[test]
    fn test_python_replace_symbol_indentation_no_doubling() {
        let temp_dir = tempfile::tempdir_in(std::env::current_dir().unwrap()).unwrap();
        let file_path = temp_dir.path().join("indent_cases.py");
        let initial_code = "\
class MyClass:
    def method_one(self):
        return 1

    def method_two(self):
        return 2

    def method_doc(self):
        return 3

    @property
    def value(self):
        return 4
";
        std::fs::write(&file_path, initial_code).unwrap();
        let path_str = file_path.to_str().unwrap();

        // Case 1: Already 4-space indented replacement -> stays 4 spaces (NOT 8)
        replace_symbol(
            path_str,
            "MyClass.method_one",
            "    def method_one(self):\n        x = 10\n        return x",
        )
        .unwrap();

        // Case 2: 0-indented replacement -> normalized to 4 spaces / 8 spaces
        replace_symbol(
            path_str,
            "MyClass.method_two",
            "def method_two(self):\n    y = 20\n    return y",
        )
        .unwrap();

        // Case 3: Already 4-space indented with column-0 multiline string literal
        replace_symbol(
            path_str,
            "MyClass.method_doc",
            "    def method_doc(self):\n        return \"\"\"line1\ncolumn_zero_literal\n\"\"\"",
        )
        .unwrap();

        // Case 4: Decorated @property method is not duplicated and replaces cleanly
        let outline = get_outline(path_str).unwrap();
        let value_count = outline["symbols"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|s| s["qualified_name"] == "MyClass.value")
            .count();
        assert_eq!(value_count, 1, "Decorated method should appear once in outline");

        replace_symbol(
            path_str,
            "MyClass.value",
            "    @property\n    def value(self):\n        return 42",
        )
        .unwrap();

        let final_code = std::fs::read_to_string(&file_path).unwrap();
        let expected = "\
class MyClass:
    def method_one(self):
        x = 10
        return x

    def method_two(self):
        y = 20
        return y

    def method_doc(self):
        return \"\"\"line1
column_zero_literal
\"\"\"

    @property
    def value(self):
        return 42
";
        assert_eq!(final_code, expected);
    }
}
