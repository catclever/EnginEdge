use serde_json::{json, Value};
use std::time::{SystemTime, UNIX_EPOCH};
use std::env;
use std::fs;
use ignore::WalkBuilder;

use crate::protocol::*;
use crate::ast;
use crate::bridge::CloudBridge;

// --- AST Tools ---

pub fn get_outline_tool_def() -> Tool {
    Tool {
        name: "get_outline".to_string(),
        description: Some("Extracts high-level symbols (functions, structs, etc) from a file".to_string()),
        input_schema: json!({
            "type": "object",
            "properties": {
                "file_path": {
                    "type": "string"
                }
            },
            "required": ["file_path"]
        }),
    }
}

pub fn execute_get_outline(args: Option<Value>) -> Result<CallToolResult, JsonRpcError> {
    if let Some(args_obj) = args {
        if let Some(file_path) = args_obj.get("file_path").and_then(|m| m.as_str()) {
            match ast::get_outline(file_path) {
                Ok(outline) => {
                    return Ok(CallToolResult {
                        content: vec![Content::Text {
                            text: outline.to_string(),
                        }],
                        is_error: None,
                    });
                }
                Err(e) => {
                    return Err(JsonRpcError {
                        code: -32603,
                        message: format!("Failed to get outline: {}", e),
                        data: None,
                    });
                }
            }
        }
    }

    Err(JsonRpcError {
        code: -32602,
        message: "Missing required argument 'file_path'".to_string(),
        data: None,
    })
}

pub fn read_symbol_tool_def() -> Tool {
    Tool {
        name: "read_symbol".to_string(),
        description: Some("Extracts the exact code block for a specific target symbol".to_string()),
        input_schema: json!({
            "type": "object",
            "properties": {
                "file_path": {
                    "type": "string"
                },
                "symbol_path": {
                    "type": "string"
                }
            },
            "required": ["file_path", "symbol_path"]
        }),
    }
}

pub fn execute_read_symbol(args: Option<Value>) -> Result<CallToolResult, JsonRpcError> {
    if let Some(args_obj) = args {
        let file_path = args_obj.get("file_path").and_then(|m| m.as_str());
        let symbol_path = args_obj.get("symbol_path").and_then(|m| m.as_str());

        if let (Some(fp), Some(sp)) = (file_path, symbol_path) {
            match ast::read_symbol(fp, sp) {
                Ok(symbol) => {
                    return Ok(CallToolResult {
                        content: vec![Content::Text {
                            text: symbol.to_string(),
                        }],
                        is_error: None,
                    });
                }
                Err(e) => {
                    return Err(JsonRpcError {
                        code: -32603,
                        message: format!("Failed to read symbol: {}", e),
                        data: None,
                    });
                }
            }
        }
    }

    Err(JsonRpcError {
        code: -32602,
        message: "Missing required arguments 'file_path' and 'symbol_path'".to_string(),
        data: None,
    })
}

pub fn replace_symbol_tool_def() -> Tool {
    Tool {
        name: "replace_symbol".to_string(),
        description: Some("Atomically replaces the target AST node's span with new_code (preserving target indentation). Use qualified paths like ClassName.method_name or Type::method when multiple classes/impls share a method name.".to_string()),
        input_schema: json!({
            "type": "object",
            "properties": {
                "file_path": {
                    "type": "string"
                },
                "symbol_path": {
                    "type": "string"
                },
                "new_code": {
                    "type": "string"
                }
            },
            "required": ["file_path", "symbol_path", "new_code"]
        }),
    }
}

pub fn execute_replace_symbol(args: Option<Value>) -> Result<CallToolResult, JsonRpcError> {
    if let Some(args_obj) = args {
        let file_path = args_obj.get("file_path").and_then(|m| m.as_str());
        let symbol_path = args_obj.get("symbol_path").and_then(|m| m.as_str());
        let new_code = args_obj.get("new_code").and_then(|m| m.as_str());

        if let (Some(fp), Some(sp), Some(nc)) = (file_path, symbol_path, new_code) {
            match ast::replace_symbol(fp, sp, nc) {
                Ok(result) => {
                    return Ok(CallToolResult {
                        content: vec![Content::Text {
                            text: result.to_string(),
                        }],
                        is_error: None,
                    });
                }
                Err(e) => {
                    return Err(JsonRpcError {
                        code: -32603,
                        message: format!("Failed to replace symbol: {}", e),
                        data: None,
                    });
                }
            }
        }
    }

    Err(JsonRpcError {
        code: -32602,
        message: "Missing required arguments 'file_path', 'symbol_path', 'new_code'".to_string(),
        data: None,
    })
}

pub fn manage_imports_tool_def() -> Tool {
    Tool {
        name: "manage_imports".to_string(),
        description: Some("AST-aware import and reference manager across Rust, Go, Python, and TypeScript. Supports listing imports, idempotent adding/merging, and pruning dead/unused imports.".to_string()),
        input_schema: json!({
            "type": "object",
            "properties": {
                "file_path": {
                    "type": "string",
                    "description": "Path to the code file"
                },
                "action": {
                    "type": "string",
                    "enum": ["list", "add", "prune"],
                    "description": "Action to perform: 'list' (view all imports), 'add' (insert or merge import), 'prune' (detect and optionally remove unused imports)"
                },
                "statement": {
                    "type": "string",
                    "description": "The import statement to add (e.g. 'use std::collections::HashMap;' or 'from collections import defaultdict'). Required for action 'add'."
                },
                "auto_remove": {
                    "type": "boolean",
                    "description": "For action 'prune', whether to automatically remove detected unused imports (default false, reporting only)"
                }
            },
            "required": ["file_path", "action"]
        }),
    }
}

pub fn execute_manage_imports(args: Option<Value>) -> Result<CallToolResult, JsonRpcError> {
    let args_obj = args.ok_or_else(|| JsonRpcError {
        code: -32602,
        message: "Missing arguments".to_string(),
        data: None,
    })?;

    let file_path = args_obj.get("file_path").and_then(|f| f.as_str()).ok_or_else(|| JsonRpcError {
        code: -32602,
        message: "Missing required argument 'file_path'".to_string(),
        data: None,
    })?;

    let action = args_obj.get("action").and_then(|a| a.as_str()).unwrap_or("list");
    let statement = args_obj.get("statement").and_then(|s| s.as_str());
    let auto_remove = args_obj.get("auto_remove").and_then(|r| r.as_bool());

    match ast::manage_imports(file_path, action, statement, auto_remove) {
        Ok(result) => Ok(CallToolResult {
            content: vec![Content::Text {
                text: result.to_string(),
            }],
            is_error: None,
        }),
        Err(e) => Err(JsonRpcError {
            code: -32603,
            message: format!("Failed to manage imports: {}", e),
            data: None,
        }),
    }
}

// --- New Local Tools (list_files, grep_search, write_file, run_verification) ---

pub fn list_files_tool_def() -> Tool {
    Tool {
        name: "list_files".to_string(),
        description: Some("Lists files recursively in the workspace, respecting security jail and ignoring VCS/build artifacts".to_string()),
        input_schema: json!({
            "type": "object",
            "properties": {
                "path": {
                    "type": "string",
                    "description": "Optional relative directory path to list. Defaults to workspace root."
                },
                "max_depth": {
                    "type": "integer",
                    "description": "Optional maximum traversal depth (default 10)"
                }
            }
        }),
    }
}

pub fn execute_list_files(args: Option<Value>) -> Result<CallToolResult, JsonRpcError> {
    let cwd = env::current_dir().map_err(|e| JsonRpcError {
        code: -32603,
        message: format!("Failed to get current directory: {}", e),
        data: None,
    })?;

    let relative_path = args.as_ref()
        .and_then(|a| a.get("path"))
        .and_then(|p| p.as_str())
        .unwrap_or(".");

    let max_depth = args.as_ref()
        .and_then(|a| a.get("max_depth"))
        .and_then(|d| d.as_u64())
        .unwrap_or(10) as usize;

    let target_dir = cwd.join(relative_path);
    let validated_dir = crate::security::validate_path(&target_dir).map_err(|e| JsonRpcError {
        code: -32602,
        message: format!("Security validation failed: {}", e),
        data: None,
    })?;

    let mut files = Vec::new();
    let walker = build_ignore_walker(&validated_dir, Some(max_depth));
    for entry in walker.build().flatten() {
        if entry.file_type().is_some_and(|ft| ft.is_file()) && crate::security::validate_path(entry.path()).is_ok() {
            if let Ok(rel) = entry.path().strip_prefix(&cwd) {
                files.push(rel.to_string_lossy().to_string());
            }
        }
    }
    files.sort();

    Ok(CallToolResult {
        content: vec![Content::Text {
            text: json!({ "files": files }).to_string(),
        }],
        is_error: None,
    })
}

fn build_ignore_walker(target_dir: &std::path::Path, max_depth: Option<usize>) -> WalkBuilder {
    let mut builder = WalkBuilder::new(target_dir);
    builder.hidden(true); // Ignore hidden files like .git
    builder.git_ignore(true); // Respect .gitignore
    builder.git_global(true);
    builder.git_exclude(true);
    builder.ignore(true); // Respect .ignore
    if let Some(depth) = max_depth {
        builder.max_depth(Some(depth));
    }
    builder
}

pub fn grep_search_tool_def() -> Tool {
    Tool {
        name: "grep_search".to_string(),
        description: Some("Fast regex and text search across workspace files powered by ripgrep engine, respecting .gitignore and security jail".to_string()),
        input_schema: json!({
            "type": "object",
            "properties": {
                "query": {
                    "type": "string",
                    "description": "Regex or text pattern to search for"
                },
                "path": {
                    "type": "string",
                    "description": "Optional subpath or file to restrict search"
                },
                "max_results": {
                    "type": "integer",
                    "description": "Maximum number of matched lines to return (default: 50, max: 200)"
                }
            },
            "required": ["query"]
        }),
    }
}

pub fn execute_grep_search(args: Option<Value>) -> Result<CallToolResult, JsonRpcError> {
    let args_obj = args.ok_or_else(|| JsonRpcError {
        code: -32602,
        message: "Missing arguments".to_string(),
        data: None,
    })?;

    let query_str = args_obj.get("query")
        .or_else(|| args_obj.get("pattern"))
        .and_then(|q| q.as_str())
        .ok_or_else(|| JsonRpcError {
            code: -32602,
            message: "Missing required argument 'query' (or 'pattern')".to_string(),
            data: None,
        })?;

    let max_results = args_obj.get("max_results")
        .and_then(|m| m.as_u64())
        .unwrap_or(50)
        .min(200) as usize;

    let regex = regex::Regex::new(query_str).map_err(|e| JsonRpcError {
        code: -32602,
        message: format!("Invalid regular expression: {}", e),
        data: None,
    })?;

    let cwd = env::current_dir().map_err(|e| JsonRpcError {
        code: -32603,
        message: format!("Failed to get current directory: {}", e),
        data: None,
    })?;

    let sub_path = args_obj.get("path").and_then(|p| p.as_str()).unwrap_or(".");
    let target = cwd.join(sub_path);

    let validated = crate::security::validate_path(&target).map_err(|e| JsonRpcError {
        code: -32602,
        message: format!("Security validation failed: {}", e),
        data: None,
    })?;

    let mut matches = Vec::new();

    if validated.is_file() {
        search_file(&validated, &cwd, &regex, &mut matches, max_results);
    } else {
        let walker = build_ignore_walker(&validated, None);
        for entry in walker.build().flatten() {
            if entry.file_type().is_some_and(|ft| ft.is_file()) && crate::security::validate_path(entry.path()).is_ok() {
                search_file(entry.path(), &cwd, &regex, &mut matches, max_results);
                if matches.len() >= max_results {
                    break;
                }
            }
        }
    }

    let out_json = json!({
        "query": query_str,
        "matches_count": matches.len(),
        "matches": matches
    });

    let redacted = crate::security::redact_secrets(&out_json.to_string());

    Ok(CallToolResult {
        content: vec![Content::Text { text: redacted }],
        is_error: None,
    })
}

fn search_file(
    file_path: &std::path::Path,
    root: &std::path::Path,
    regex: &regex::Regex,
    matches: &mut Vec<Value>,
    max_results: usize,
) {
    if matches.len() >= max_results {
        return;
    }
    if let Ok(content) = std::fs::read_to_string(file_path) {
        let rel_path = file_path.strip_prefix(root).unwrap_or(file_path).to_string_lossy().to_string();
        for (idx, line) in content.lines().enumerate() {
            if regex.is_match(line) {
                matches.push(json!({
                    "file": rel_path,
                    "line": idx + 1,
                    "content": line.trim()
                }));
                if matches.len() >= max_results {
                    return;
                }
            }
        }
    }
}

pub fn read_file_tool_def() -> Tool {
    Tool {
        name: "read_file".to_string(),
        description: Some("Reads full or partial content of a file within the workspace (text files, config files, Markdown, source code, etc.).".to_string()),
        input_schema: json!({
            "type": "object",
            "properties": {
                "path": {
                    "type": "string",
                    "description": "Relative file path within workspace"
                },
                "file_path": {
                    "type": "string",
                    "description": "Alias for path"
                },
                "start_line": {
                    "type": "integer",
                    "description": "Optional 1-based start line number (inclusive)"
                },
                "end_line": {
                    "type": "integer",
                    "description": "Optional 1-based end line number (inclusive)"
                }
            },
            "required": ["path"]
        }),
    }
}

pub fn execute_read_file(args: Option<Value>) -> Result<CallToolResult, JsonRpcError> {
    let args_obj = args.ok_or_else(|| JsonRpcError {
        code: -32602,
        message: "Missing arguments".to_string(),
        data: None,
    })?;

    let path_str = args_obj.get("path")
        .or_else(|| args_obj.get("file_path"))
        .and_then(|p| p.as_str())
        .ok_or_else(|| JsonRpcError {
            code: -32602,
            message: "Missing required argument 'path' (or 'file_path')".to_string(),
            data: None,
        })?;

    let validated = crate::security::validate_path(path_str).map_err(|e| JsonRpcError {
        code: -32602,
        message: format!("Security error: {}", e),
        data: None,
    })?;

    if !validated.exists() {
        return Err(JsonRpcError {
            code: -32602,
            message: format!("File not found: {}", path_str),
            data: None,
        });
    }

    if !validated.is_file() {
        return Err(JsonRpcError {
            code: -32602,
            message: format!("Target is not a file: {}", path_str),
            data: None,
        });
    }

    let file_content = fs::read_to_string(&validated).map_err(|e| JsonRpcError {
        code: -32603,
        message: format!("Failed to read file: {}", e),
        data: None,
    })?;

    let lines: Vec<&str> = file_content.lines().collect();
    let total_lines = lines.len();

    let start_line = args_obj.get("start_line").and_then(|v| v.as_u64()).map(|v| v as usize).unwrap_or(1);
    let end_line = args_obj.get("end_line").and_then(|v| v.as_u64()).map(|v| v as usize).unwrap_or(total_lines);

    let effective_start = if start_line == 0 { 1 } else { start_line.min(total_lines.max(1)) };
    let effective_end = end_line.min(total_lines).max(effective_start.saturating_sub(1));

    let sliced_content = if total_lines == 0 || effective_start > total_lines {
        String::new()
    } else {
        lines[effective_start - 1..effective_end].join("\n")
    };

    let redacted_content = crate::security::redact_secrets(&sliced_content);

    let result_json = json!({
        "path": path_str,
        "total_lines": total_lines,
        "start_line": effective_start,
        "end_line": effective_end,
        "content": redacted_content
    });

    Ok(CallToolResult {
        content: vec![Content::Text {
            text: result_json.to_string(),
        }],
        is_error: None,
    })
}

pub fn write_file_tool_def() -> Tool {
    Tool {
        name: "write_file".to_string(),
        description: Some("Writes or updates a file atomically at the specified path within workspace. Supports appending.".to_string()),
        input_schema: json!({
            "type": "object",
            "properties": {
                "path": {
                    "type": "string",
                    "description": "Relative file path within workspace"
                },
                "content": {
                    "type": "string",
                    "description": "Full file content to write or append"
                },
                "append": {
                    "type": "boolean",
                    "description": "If true, appends content to the end of the file instead of overwriting. Defaults to false."
                }
            },
            "required": ["path", "content"]
        }),
    }
}

pub fn append_file_tool_def() -> Tool {
    Tool {
        name: "append_file".to_string(),
        description: Some("Appends content to the end of a specified file within workspace. Recommended for chunked writes or adding definitions/tests to large files (>3KB) to prevent token truncation.".to_string()),
        input_schema: json!({
            "type": "object",
            "properties": {
                "path": {
                    "type": "string",
                    "description": "Relative file path within workspace"
                },
                "content": {
                    "type": "string",
                    "description": "Content chunk to append to the end of the file"
                }
            },
            "required": ["path", "content"]
        }),
    }
}

pub fn execute_append_file(args: Option<Value>) -> Result<CallToolResult, JsonRpcError> {
    let mut args_obj = args.ok_or_else(|| JsonRpcError {
        code: -32602,
        message: "Missing arguments".to_string(),
        data: None,
    })?;

    // Auto-decode if arguments arrived as a JSON string from LLM/Hub
    if let Value::String(ref s) = args_obj {
        if let Ok(parsed) = serde_json::from_str::<Value>(s) {
            args_obj = parsed;
        }
    }

    if let Value::Object(ref mut map) = args_obj {
        map.insert("append".to_string(), Value::Bool(true));
    }

    execute_write_file(Some(args_obj))
}

pub fn execute_write_file(args: Option<Value>) -> Result<CallToolResult, JsonRpcError> {
    let mut args_obj = args.ok_or_else(|| JsonRpcError {
        code: -32602,
        message: "Missing arguments".to_string(),
        data: None,
    })?;

    // Auto-decode if arguments arrived as a JSON string from LLM/Hub
    if let Value::String(ref s) = args_obj {
        if let Ok(parsed) = serde_json::from_str::<Value>(s) {
            args_obj = parsed;
        }
    }

    let path_str = args_obj.get("path").and_then(|p| p.as_str()).ok_or_else(|| JsonRpcError {
        code: -32602,
        message: "Missing required argument 'path'. Tip: If your tool call was truncated by token limits, split file into smaller chunks using 'append: true' or use 'replace_symbol'.".to_string(),
        data: None,
    })?;

    let content = args_obj.get("content").and_then(|c| c.as_str()).ok_or_else(|| JsonRpcError {
        code: -32602,
        message: "Missing required argument 'content'".to_string(),
        data: None,
    })?;

    let append = args_obj.get("append").and_then(|a| a.as_bool()).unwrap_or(false);

    let validated = crate::security::validate_path(path_str).map_err(|e| JsonRpcError {
        code: -32602,
        message: format!("Security validation failed: {}", e),
        data: None,
    })?;

    if let Some(parent) = validated.parent() {
        std::fs::create_dir_all(parent).map_err(|e| JsonRpcError {
            code: -32603,
            message: format!("Failed to create parent directories: {}", e),
            data: None,
        })?;
    }

    if append {
        use std::io::Write;
        let mut file = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&validated)
            .map_err(|e| JsonRpcError {
                code: -32603,
                message: format!("Failed to open file for append: {}", e),
                data: None,
            })?;

        file.write_all(content.as_bytes()).map_err(|e| JsonRpcError {
            code: -32603,
            message: format!("Failed to append to file: {}", e),
            data: None,
        })?;
    } else {
        std::fs::write(&validated, content).map_err(|e| JsonRpcError {
            code: -32603,
            message: format!("Failed to write file: {}", e),
            data: None,
        })?;
    }

    Ok(CallToolResult {
        content: vec![Content::Text {
            text: json!({
                "file": path_str,
                "status": "written",
                "bytes": content.len()
            }).to_string(),
        }],
        is_error: None,
    })
}

pub fn edit_file_tool_def() -> Tool {
    Tool {
        name: "edit_file".to_string(),
        description: Some("Precisely replaces an exact text block (old_string -> new_string) in an existing file within the workspace. Preferred for surgical edits to large files, class methods, or non-AST regions. Requires old_string to match uniquely unless replace_all is true.".to_string()),
        input_schema: json!({
            "type": "object",
            "properties": {
                "path": {
                    "type": "string",
                    "description": "Relative file path within workspace"
                },
                "old_string": {
                    "type": "string",
                    "description": "Exact existing text block to locate and replace"
                },
                "new_string": {
                    "type": "string",
                    "description": "Replacement text block"
                },
                "replace_all": {
                    "type": "boolean",
                    "description": "If true, replaces all occurrences of old_string. Defaults to false (requires unique match)."
                }
            },
            "required": ["path", "old_string", "new_string"]
        }),
    }
}

fn byte_offset_to_line(content: &str, byte_idx: usize) -> usize {
    content[..byte_idx].bytes().filter(|&b| b == b'\n').count() + 1
}

fn span_end_line(start_line: usize, text: &str) -> usize {
    let body = text
        .strip_suffix("\r\n")
        .or_else(|| text.strip_suffix('\n'))
        .unwrap_or(text);
    start_line + body.bytes().filter(|&b| b == b'\n').count()
}

pub fn execute_edit_file(args: Option<Value>) -> Result<CallToolResult, JsonRpcError> {
    let mut args_obj = args.ok_or_else(|| JsonRpcError {
        code: -32602,
        message: "Missing arguments".to_string(),
        data: None,
    })?;

    if let Value::String(ref s) = args_obj {
        if let Ok(parsed) = serde_json::from_str::<Value>(s) {
            args_obj = parsed;
        }
    }

    let path_str = args_obj
        .get("path")
        .or_else(|| args_obj.get("file_path"))
        .and_then(|p| p.as_str())
        .ok_or_else(|| JsonRpcError {
            code: -32602,
            message: "Missing required argument 'path'".to_string(),
            data: None,
        })?;

    let old_string = args_obj
        .get("old_string")
        .and_then(|s| s.as_str())
        .ok_or_else(|| JsonRpcError {
            code: -32602,
            message: "Missing required argument 'old_string'".to_string(),
            data: None,
        })?;

    let new_string = args_obj
        .get("new_string")
        .and_then(|s| s.as_str())
        .ok_or_else(|| JsonRpcError {
            code: -32602,
            message: "Missing required argument 'new_string'".to_string(),
            data: None,
        })?;

    let replace_all = args_obj
        .get("replace_all")
        .and_then(|b| b.as_bool())
        .unwrap_or(false);

    if old_string.is_empty() {
        return Err(JsonRpcError {
            code: -32602,
            message: "'old_string' must not be empty".to_string(),
            data: None,
        });
    }

    if old_string == new_string {
        return Err(JsonRpcError {
            code: -32602,
            message: "'new_string' must differ from 'old_string'".to_string(),
            data: None,
        });
    }

    let validated = crate::security::validate_path(path_str).map_err(|e| JsonRpcError {
        code: -32602,
        message: format!("Security validation failed: {}", e),
        data: None,
    })?;

    if !validated.exists() {
        return Err(JsonRpcError {
            code: -32603,
            message: format!("File '{}' does not exist", path_str),
            data: None,
        });
    }

    let content = std::fs::read_to_string(&validated).map_err(|e| JsonRpcError {
        code: -32603,
        message: format!("Failed to read file '{}': {}", path_str, e),
        data: None,
    })?;

    let mut effective_old = old_string.to_string();
    let mut effective_new = new_string.to_string();
    let mut matches: Vec<(usize, usize)> = content
        .match_indices(&effective_old)
        .map(|(idx, matched)| (idx, matched.len()))
        .collect();

    if matches.is_empty() && content.contains("\r\n") && !old_string.contains("\r\n") {
        let crlf_old = old_string.replace('\n', "\r\n");
        let crlf_matches: Vec<(usize, usize)> = content
            .match_indices(&crlf_old)
            .map(|(idx, matched)| (idx, matched.len()))
            .collect();
        if !crlf_matches.is_empty() {
            effective_old = crlf_old;
            if !new_string.contains("\r\n") {
                effective_new = new_string.replace('\n', "\r\n");
            }
            matches = crlf_matches;
        }
    }

    if matches.is_empty() {
        return Err(JsonRpcError {
            code: -32603,
            message: format!(
                "old_string not found in '{}'. Use read_file to inspect exact text, indentation, and whitespace.",
                path_str
            ),
            data: None,
        });
    }

    let matched_lines: Vec<usize> = matches
        .iter()
        .map(|(idx, _)| byte_offset_to_line(&content, *idx))
        .collect();

    if matches.len() > 1 && !replace_all {
        let line_list = matched_lines
            .iter()
            .take(10)
            .map(|l| l.to_string())
            .collect::<Vec<_>>()
            .join(", ");
        let suffix = if matched_lines.len() > 10 { ", ..." } else { "" };
        return Err(JsonRpcError {
            code: -32603,
            message: format!(
                "old_string matched {} times in '{}' (at lines: {}{}). Provide more surrounding context lines to make the match unique, or set replace_all=true.",
                matches.len(),
                path_str,
                line_list,
                suffix
            ),
            data: None,
        });
    }

    let new_content = if replace_all {
        content.replace(&effective_old, &effective_new)
    } else {
        let (start, len) = matches[0];
        let mut out = String::with_capacity(
            content.len() - len + effective_new.len(),
        );
        out.push_str(&content[..start]);
        out.push_str(&effective_new);
        out.push_str(&content[start + len..]);
        out
    };

    if let Some(validated_str) = validated.to_str() {
        if let Ok(language) = crate::ast::get_language_for_file(validated_str) {
            let mut parser = tree_sitter::Parser::new();
            if parser.set_language(&language).is_ok() {
                if let (Some(old_tree), Some(new_tree)) = (
                    parser.parse(content.as_bytes(), None),
                    parser.parse(new_content.as_bytes(), None),
                ) {
                    if !old_tree.root_node().has_error() && new_tree.root_node().has_error() {
                        return Err(JsonRpcError {
                            code: -32603,
                            message: format!(
                                "Edit rejected: syntax error introduced in '{}' (check indentation and syntax).",
                                path_str
                            ),
                            data: None,
                        });
                    }
                }
            }
        }
    }

    std::fs::write(&validated, &new_content).map_err(|e| JsonRpcError {
        code: -32603,
        message: format!("Failed to write edited file '{}': {}", path_str, e),
        data: None,
    })?;

    let mut payload = json!({
        "status": "edited",
        "path": path_str,
        "replacements": matches.len(),
        "matched_lines": matched_lines,
    });

    if matches.len() == 1 {
        let start_line = matched_lines[0];
        let old_end = span_end_line(start_line, &effective_old);
        let new_end = span_end_line(start_line, &effective_new);
        payload["old_line_range"] = json!([start_line, old_end]);
        payload["new_line_range"] = json!([start_line, new_end]);
    }

    Ok(CallToolResult {
        content: vec![Content::Text {
            text: payload.to_string(),
        }],
        is_error: None,
    })
}

pub fn run_verification_tool_def() -> Tool {
    let summary = crate::policy::get_policy_summary();
    Tool {
        name: "run_verification".to_string(),
        description: Some(format!(
            "Executes test and build verification commands evaluated by security policy. Policy: [{}]",
            summary
        )),
        input_schema: json!({
            "type": "object",
            "properties": {
                "command": {
                    "type": "string",
                    "description": "Verification command or safe '&&' chain evaluated by security policy engine (Eval mode also supports ';' chains, safe pipes, /tmp or /dev/null or 2>&1 redirects, read-only POSIX inspection tools, workspace mkdir/touch/rm -f/git clean -f, workspace cd including /testbed, and benign Python env prefixes like PYTHONPATH=. or PYTHONUNBUFFERED=1)"
                },
                "timeout_secs": {
                    "type": "integer",
                    "description": "Optional per-command timeout in seconds (default: 120, max: 300)"
                }
            },
            "required": ["command"]
        }),
    }
}

pub fn execute_run_verification(args: Option<Value>) -> Result<CallToolResult, JsonRpcError> {
    execute_run_verification_with_policy(
        args,
        crate::policy::get_current_mode(),
        crate::policy::get_max_weight(),
    )
}

#[cfg(test)]
fn execute_run_verification_with_weight(
    args: Option<Value>,
    max_weight_override: Option<u32>,
) -> Result<CallToolResult, JsonRpcError> {
    match max_weight_override {
        Some(w) => execute_run_verification_with_policy(args, crate::policy::PolicyMode::Dev, w),
        None => execute_run_verification_with_policy(
            args,
            crate::policy::get_current_mode(),
            crate::policy::get_max_weight(),
        ),
    }
}

fn execute_run_verification_with_policy(
    args: Option<Value>,
    mode: crate::policy::PolicyMode,
    max_weight: u32,
) -> Result<CallToolResult, JsonRpcError> {
    let args_obj = args.ok_or_else(|| JsonRpcError {
        code: -32602,
        message: "Missing arguments".to_string(),
        data: None,
    })?;

    let cmd_str = args_obj.get("command")
        .or_else(|| args_obj.get("cmd"))
        .and_then(|c| c.as_str())
        .ok_or_else(|| JsonRpcError {
            code: -32602,
            message: "Missing required argument 'command' (or 'cmd')".to_string(),
            data: None,
        })?;

    let timeout_secs = args_obj.get("timeout_secs")
        .and_then(|v| v.as_u64())
        .or_else(|| {
            std::env::var("ENGINEDGE_VERIFY_TIMEOUT_SECS")
                .ok()
                .and_then(|s| s.parse::<u64>().ok())
        })
        .unwrap_or(120)
        .clamp(1, 300);
    let sub_timeout = std::time::Duration::from_secs(timeout_secs);

    let policy_res = crate::policy::evaluate_command_with_policy(cmd_str, mode, max_weight);

    let (assigned_weight, sub_commands, use_shell) = match policy_res {
        crate::policy::PolicyCheckResult::Allowed {
            weight,
            sub_commands,
            use_shell,
        } => (weight, sub_commands, use_shell),
        crate::policy::PolicyCheckResult::Denied { weight, reason } => {
            return Err(JsonRpcError {
                code: -32602,
                message: format!("Security policy rejected: {}", reason),
                data: Some(json!({
                    "command_weight": weight,
                    "current_mode": mode.as_str(),
                    "max_allowed_weight": max_weight,
                })),
            });
        }
    };

    let mut all_stdout = String::new();
    let mut all_stderr = String::new();
    let mut overall_success = true;
    let mut last_exit_code = 0;

    if use_shell && mode == crate::policy::PolicyMode::Eval {
        let (exit_code, succeeded, stdout_str, stderr_str) =
            run_shell_command_bounded(cmd_str.trim(), sub_timeout).map_err(|e| JsonRpcError {
                code: -32603,
                message: format!("Failed to execute verification shell command: {}", e),
                data: None,
            })?;
        all_stdout = stdout_str;
        all_stderr = stderr_str;
        last_exit_code = exit_code;
        overall_success = succeeded;
    } else {
        for sub_cmd in &sub_commands {
            let tokens = crate::policy::tokenize_subcommand(sub_cmd).map_err(|e| JsonRpcError {
                code: -32602,
                message: format!("Invalid verification sub-command '{}': {}", sub_cmd, e),
                data: None,
            })?;
            if tokens.is_empty() {
                continue;
            }

            let program = tokens[0].as_str();
            let mut cmd_args: Vec<String> = tokens[1..].to_vec();
            if program == "go"
                && tokens.get(1).map(|s| s.as_str()) == Some("test")
                && !tokens.iter().any(|t| t.starts_with("-timeout"))
            {
                cmd_args.insert(1, "-timeout=30s".to_string());
            }

            let (exit_code, succeeded, stdout_str, stderr_str) =
                run_subcommand_bounded(program, &cmd_args, sub_timeout).map_err(|e| JsonRpcError {
                    code: -32603,
                    message: format!("Failed to execute sub-command '{}': {}", sub_cmd, e),
                    data: None,
                })?;

            if !all_stdout.is_empty() && !stdout_str.is_empty() {
                all_stdout.push('\n');
            }
            all_stdout.push_str(&stdout_str);

            if !all_stderr.is_empty() && !stderr_str.is_empty() {
                all_stderr.push('\n');
            }
            all_stderr.push_str(&stderr_str);

            last_exit_code = exit_code;
            if !succeeded {
                overall_success = false;
                break; // Stop sequential chain on first failure
            }
        }
    }

    let result_json = json!({
        "command": cmd_str,
        "weight": assigned_weight,
        "exit_code": last_exit_code,
        "success": overall_success,
        "stdout": crate::security::redact_secrets(&all_stdout),
        "stderr": crate::security::redact_secrets(&all_stderr),
    });

    Ok(CallToolResult {
        content: vec![Content::Text {
            text: result_json.to_string(),
        }],
        is_error: if overall_success { None } else { Some(true) },
    })
}

/// Executes a policy-approved Eval-mode command via `bash -c` (falling back to `sh -c`
/// if `bash` is unavailable) with closed `stdin` and bounded timeout cleanup.
fn run_shell_command_bounded(
    cmd_str: &str,
    timeout: std::time::Duration,
) -> Result<(i32, bool, String, String), String> {
    let args = vec!["-c".to_string(), cmd_str.to_string()];
    match run_subcommand_bounded_inner("bash", &args, timeout) {
        Ok(res) => Ok(res),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            run_subcommand_bounded_inner("sh", &args, timeout).map_err(|e| e.to_string())
        }
        Err(err) => Err(err.to_string()),
    }
}

/// Spawns a sub-command directly via `execvp` (no shell) with closed `stdin`,
/// concurrent stdout/stderr reader threads, and a strict wall-clock timeout.
fn run_subcommand_bounded(
    program: &str,
    args: &[String],
    timeout: std::time::Duration,
) -> Result<(i32, bool, String, String), String> {
    run_subcommand_bounded_inner(program, args, timeout).map_err(|e| e.to_string())
}

#[cfg(unix)]
fn kill_process_group(pid: u32) {
    extern "C" {
        fn kill(pid: i32, sig: i32) -> i32;
    }
    if let Ok(pid_i32) = i32::try_from(pid) {
        if pid_i32 > 0 {
            // Send SIGKILL (9) to the entire process group (-pgid) so piped grandchildren exit too.
            unsafe {
                kill(-pid_i32, 9);
            }
        }
    }
}

#[cfg(not(unix))]
fn kill_process_group(_pid: u32) {}

fn run_subcommand_bounded_inner(
    program: &str,
    args: &[String],
    timeout: std::time::Duration,
) -> Result<(i32, bool, String, String), std::io::Error> {
    use std::io::Read;
    use std::process::{Command, Stdio};
    use std::time::{Duration, Instant};

    let mut cmd = Command::new(program);
    cmd.args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());

    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        cmd.process_group(0);
    }

    let mut child = cmd.spawn()?;
    let child_pid = child.id();

    let stdout_pipe = child.stdout.take();
    let stderr_pipe = child.stderr.take();

    let stdout_handle = std::thread::spawn(move || -> Vec<u8> {
        let mut buf = Vec::new();
        if let Some(mut pipe) = stdout_pipe {
            let _ = pipe.read_to_end(&mut buf);
        }
        buf
    });

    let stderr_handle = std::thread::spawn(move || -> Vec<u8> {
        let mut buf = Vec::new();
        if let Some(mut pipe) = stderr_pipe {
            let _ = pipe.read_to_end(&mut buf);
        }
        buf
    });

    let deadline = Instant::now() + timeout;
    let mut timed_out = false;
    let status = loop {
        match child.try_wait() {
            Ok(Some(st)) => break Some(st),
            Ok(None) => {
                if Instant::now() >= deadline {
                    timed_out = true;
                    kill_process_group(child_pid);
                    let _ = child.kill();
                    break child.wait().ok();
                }
                std::thread::sleep(Duration::from_millis(25));
            }
            Err(e) => {
                kill_process_group(child_pid);
                let _ = child.kill();
                let _ = child.wait();
                let _ = stdout_handle.join();
                let _ = stderr_handle.join();
                return Err(e);
            }
        }
    };

    let stdout_bytes = stdout_handle.join().unwrap_or_default();
    let stderr_bytes = stderr_handle.join().unwrap_or_default();

    let stdout_str = String::from_utf8_lossy(&stdout_bytes).into_owned();
    let mut stderr_str = String::from_utf8_lossy(&stderr_bytes).into_owned();

    if timed_out {
        stderr_str.push_str(&format!(
            "\n[EnginEdge] Sub-command timed out and was terminated after {}s.",
            timeout.as_secs()
        ));
        return Ok((-1, false, stdout_str, stderr_str));
    }

    let exit_code = status.and_then(|s| s.code()).unwrap_or(-1);
    let succeeded = status.map(|s| s.success()).unwrap_or(false);
    Ok((exit_code, succeeded, stdout_str, stderr_str))
}

// --- Diagnostic Tools ---

pub fn ping_tool_def() -> Tool {
    Tool {
        name: "ping".to_string(),
        description: Some("Returns pong and the current timestamp".to_string()),
        input_schema: json!({
            "type": "object",
            "properties": {}
        }),
    }
}

pub fn execute_ping() -> Result<CallToolResult, JsonRpcError> {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis();

    Ok(CallToolResult {
        content: vec![Content::Text {
            text: format!("pong: {}", now),
        }],
        is_error: None,
    })
}

pub fn echo_tool_def() -> Tool {
    Tool {
        name: "echo".to_string(),
        description: Some("Echoes the provided message".to_string()),
        input_schema: json!({
            "type": "object",
            "properties": {
                "message": {
                    "type": "string"
                }
            },
            "required": ["message"]
        }),
    }
}

pub fn execute_echo(args: Option<Value>) -> Result<CallToolResult, JsonRpcError> {
    if let Some(args_obj) = args {
        if let Some(msg) = args_obj.get("message").and_then(|m| m.as_str()) {
            return Ok(CallToolResult {
                content: vec![Content::Text {
                    text: msg.to_string(),
                }],
                is_error: None,
            });
        }
    }

    Err(JsonRpcError {
        code: -32602,
        message: "Missing required argument 'message'".to_string(),
        data: None,
    })
}

pub fn get_status_tool_def() -> Tool {
    Tool {
        name: "get_status".to_string(),
        description: Some("Returns server status, current directory, and version".to_string()),
        input_schema: json!({
            "type": "object",
            "properties": {}
        }),
    }
}

pub fn execute_get_status() -> Result<CallToolResult, JsonRpcError> {
    let version = env!("CARGO_PKG_VERSION");
    let current_dir = env::current_dir()
        .map(|d| d.to_string_lossy().to_string())
        .unwrap_or_else(|_| "unknown".to_string());

    let status_info = json!({
        "status": "running",
        "version": version,
        "current_directory": current_dir,
        "policy": {
            "mode": crate::policy::get_current_mode().as_str(),
            "max_weight": crate::policy::get_max_weight(),
            "summary": crate::policy::get_policy_summary(),
        }
    });

    Ok(CallToolResult {
        content: vec![Content::Text {
            text: status_info.to_string(),
        }],
        is_error: None,
    })
}

// --- Cloud Intelligence Tools (Real WebSocket Calls to Dalembert Hub) ---

pub fn survey_architecture_tool_def() -> Tool {
    Tool {
        name: "survey_architecture".to_string(),
        description: Some("Discovers open-source repo blueprints via Dalembert Cloud Hub".to_string()),
        input_schema: json!({
            "type": "object",
            "properties": {
                "query": { "type": "string" },
                "repo_full_name": { "type": "string" }
            },
            "required": ["query"]
        }),
    }
}

pub async fn execute_survey_architecture(args: Option<Value>, bridge: &CloudBridge) -> Result<CallToolResult, JsonRpcError> {
    let result = bridge.call_remote_tool("survey_architecture", args.unwrap_or(json!({}))).await?;
    let redacted = crate::security::redact_secrets(&result);

    Ok(CallToolResult {
        content: vec![Content::Text { text: redacted }],
        is_error: None,
    })
}

pub fn search_code_examples_tool_def() -> Tool {
    Tool {
        name: "search_code_examples".to_string(),
        description: Some("Retrieves real-world production code snippets via Dalembert Cloud Hub".to_string()),
        input_schema: json!({
            "type": "object",
            "properties": {
                "query": { "type": "string" },
                "repo": { "type": "string" },
                "language": { "type": "string" }
            },
            "required": ["query"]
        }),
    }
}

pub async fn execute_search_code_examples(args: Option<Value>, bridge: &CloudBridge) -> Result<CallToolResult, JsonRpcError> {
    let result = bridge.call_remote_tool("search_code_examples", args.unwrap_or(json!({}))).await?;
    let redacted = crate::security::redact_secrets(&result);

    Ok(CallToolResult {
        content: vec![Content::Text { text: redacted }],
        is_error: None,
    })
}

pub fn fetch_doc_tool_def() -> Tool {
    Tool {
        name: "fetch_doc".to_string(),
        description: Some("Pulls sanitized Markdown documentation via Dalembert Cloud Hub".to_string()),
        input_schema: json!({
            "type": "object",
            "properties": {
                "url": { "type": "string" }
            },
            "required": ["url"]
        }),
    }
}

pub async fn execute_fetch_doc(args: Option<Value>, bridge: &CloudBridge) -> Result<CallToolResult, JsonRpcError> {
    let result = bridge.call_remote_tool("fetch_doc", args.unwrap_or(json!({}))).await?;
    let redacted = crate::security::redact_secrets(&result);

    Ok(CallToolResult {
        content: vec![Content::Text { text: redacted }],
        is_error: None,
    })
}

pub fn inspect_spec_tool_def() -> Tool {
    Tool {
        name: "inspect_spec".to_string(),
        description: Some("Retrieves test specs as executable living documentation via Dalembert Cloud Hub".to_string()),
        input_schema: json!({
            "type": "object",
            "properties": {
                "spec_url": { "type": "string" }
            },
            "required": ["spec_url"]
        }),
    }
}

pub async fn execute_inspect_spec(args: Option<Value>, bridge: &CloudBridge) -> Result<CallToolResult, JsonRpcError> {
    let result = bridge.call_remote_tool("inspect_spec", args.unwrap_or(json!({}))).await?;
    let redacted = crate::security::redact_secrets(&result);

    Ok(CallToolResult {
        content: vec![Content::Text { text: redacted }],
        is_error: None,
    })
}

// --- Dispatchers and Schemas for Cloud / Headless Integration ---

pub async fn execute_local_tool_by_name(name: &str, mut args: Value) -> String {
    // If args arrived as a serialized JSON string, parse it into an Object/Value
    if let Value::String(ref s) = args {
        if let Ok(parsed) = serde_json::from_str::<Value>(s) {
            args = parsed;
        }
    }
    let args_opt = Some(args);
    let res = match name {
        "get_outline" => execute_get_outline(args_opt),
        "read_symbol" => execute_read_symbol(args_opt),
        "replace_symbol" => execute_replace_symbol(args_opt),
        "read_file" => execute_read_file(args_opt),
        "list_files" => execute_list_files(args_opt),
        "grep_search" => execute_grep_search(args_opt),
        "write_file" => execute_write_file(args_opt),
        "edit_file" => execute_edit_file(args_opt),
        "append_file" => execute_append_file(args_opt),
        "run_verification" => execute_run_verification(args_opt),
        "ping" => execute_ping(),
        "echo" => execute_echo(args_opt),
        "get_status" => execute_get_status(),
        "manage_imports" => execute_manage_imports(args_opt),
        _ => Err(JsonRpcError {
            code: -32601,
            message: format!("Unknown local tool: {}", name),
            data: None,
        }),
    };

    match res {
        Ok(call_result) => {
            if let Some(Content::Text { text }) = call_result.content.into_iter().next() {
                text
            } else {
                "ok".to_string()
            }
        }
        Err(e) => format!("Error: {}", e.message),
    }
}

pub fn all_local_tool_schemas(enable_kb: bool) -> Vec<Value> {
    let mut tools = vec![
        get_outline_tool_def(),
        read_symbol_tool_def(),
        replace_symbol_tool_def(),
        read_file_tool_def(),
        list_files_tool_def(),
        grep_search_tool_def(),
        write_file_tool_def(),
        edit_file_tool_def(),
        append_file_tool_def(),
        run_verification_tool_def(),
        ping_tool_def(),
        echo_tool_def(),
        get_status_tool_def(),
        manage_imports_tool_def(),
    ];

    if enable_kb {
        tools.push(get_kb_search_tool_def());
        tools.push(get_kb_read_tool_def());
        tools.push(get_kb_record_tool_def());
        tools.push(get_kb_audit_tool_def());
    }

    tools
    .into_iter()
    .map(|t| {
        json!({
            "name": t.name,
            "description": t.description,
            "parameters": t.input_schema,
            "inputSchema": t.input_schema,
        })
    })
    .collect()
}

pub fn all_mcp_tools(enable_kb: bool) -> Vec<Tool> {
    let mut tools = vec![
        get_outline_tool_def(),
        read_symbol_tool_def(),
        replace_symbol_tool_def(),
        read_file_tool_def(),
        list_files_tool_def(),
        grep_search_tool_def(),
        write_file_tool_def(),
        edit_file_tool_def(),
        append_file_tool_def(),
        run_verification_tool_def(),
        ping_tool_def(),
        echo_tool_def(),
        get_status_tool_def(),
        manage_imports_tool_def(),
        survey_architecture_tool_def(),
        search_code_examples_tool_def(),
        fetch_doc_tool_def(),
        inspect_spec_tool_def(),
    ];

    if enable_kb {
        tools.push(get_kb_search_tool_def());
        tools.push(get_kb_read_tool_def());
        tools.push(get_kb_record_tool_def());
        tools.push(get_kb_audit_tool_def());
    }

    tools
}

pub fn tool_by_name(name: &str) -> Option<Tool> {
    match name {
        "get_outline" => Some(get_outline_tool_def()),
        "read_symbol" => Some(read_symbol_tool_def()),
        "replace_symbol" => Some(replace_symbol_tool_def()),
        "read_file" => Some(read_file_tool_def()),
        "list_files" => Some(list_files_tool_def()),
        "grep_search" => Some(grep_search_tool_def()),
        "write_file" => Some(write_file_tool_def()),
        "edit_file" => Some(edit_file_tool_def()),
        "append_file" => Some(append_file_tool_def()),
        "run_verification" => Some(run_verification_tool_def()),
        "ping" => Some(ping_tool_def()),
        "echo" => Some(echo_tool_def()),
        "get_status" => Some(get_status_tool_def()),
        "survey_architecture" => Some(survey_architecture_tool_def()),
        "search_code_examples" => Some(search_code_examples_tool_def()),
        "fetch_doc" => Some(fetch_doc_tool_def()),
        "inspect_spec" => Some(inspect_spec_tool_def()),
        "manage_imports" => Some(manage_imports_tool_def()),
        "kb_search" => Some(get_kb_search_tool_def()),
        "kb_read" => Some(get_kb_read_tool_def()),
        "kb_record" => Some(get_kb_record_tool_def()),
        "kb_audit" => Some(get_kb_audit_tool_def()),
        _ => None,
    }
}

/// Computes the filtered list of MCP tools based on preset, include list, and exclude list.
///
/// Presets:
/// - "full" | "all" (default): All 18 tools
/// - "light" | "plugin": 9 core tools (AST + Cloud Intelligence + Telemetry/Verification)
/// - "ast" | "ast-only": 3 AST structural manipulation tools only
pub fn get_filtered_mcp_tools(
    preset: Option<&str>,
    include: Option<&str>,
    exclude: Option<&str>,
    enable_kb: bool,
) -> Vec<Tool> {
    let preset_norm = preset
        .map(|s| s.trim().to_lowercase())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "full".to_string());

    let mut tools = match preset_norm.as_str() {
        "light" | "plugin" => vec![
            get_outline_tool_def(),
            read_symbol_tool_def(),
            replace_symbol_tool_def(),
            survey_architecture_tool_def(),
            search_code_examples_tool_def(),
            fetch_doc_tool_def(),
            inspect_spec_tool_def(),
            get_status_tool_def(),
            run_verification_tool_def(),
        ],
        "ast" | "ast-only" | "ast_only" => vec![
            get_outline_tool_def(),
            read_symbol_tool_def(),
            replace_symbol_tool_def(),
        ],
        "kb" | "knowledge" => vec![
            get_kb_search_tool_def(),
            get_kb_read_tool_def(),
            get_kb_record_tool_def(),
            get_kb_audit_tool_def(),
        ],
        _ => all_mcp_tools(enable_kb),
    };

    if enable_kb && preset_norm != "kb" && preset_norm != "knowledge" && preset_norm != "full" {
        tools.push(get_kb_search_tool_def());
        tools.push(get_kb_read_tool_def());
        tools.push(get_kb_record_tool_def());
        tools.push(get_kb_audit_tool_def());
    }

    // Apply include (force add tool if not already present)
    if let Some(inc_str) = include {
        for name in inc_str.split(',').map(|s| s.trim()).filter(|s| !s.is_empty()) {
            if !tools.iter().any(|t| t.name == name) {
                if let Some(tool) = tool_by_name(name) {
                    tools.push(tool);
                }
            }
        }
    }

    // Apply exclude (force remove tool if present)
    if let Some(exc_str) = exclude {
        let exclude_set: std::collections::HashSet<&str> = exc_str
            .split(',')
            .map(|s| s.trim())
            .filter(|s| !s.is_empty())
            .collect();
        tools.retain(|t| !exclude_set.contains(t.name.as_str()));
    }

    tools
}



pub fn get_kb_search_tool_def() -> Tool {
    Tool {
        name: "kb_search".to_string(),
        description: Some("Search the project's knowledge base and anti-pattern graveyard.".to_string()),
        input_schema: json!({
            "type": "object",
            "properties": {
                "query": {
                    "type": "string",
                    "description": "The search query."
                },
                "scope": {
                    "type": "string",
                    "description": "Optional. Scope to search. One of 'active', 'grave', or 'all'. Defaults to 'all'."
                },
                "limit": {
                    "type": "integer",
                    "description": "Optional. Maximum number of results to return. Defaults to 5."
                }
            },
            "required": ["query"]
        })
    }
}

pub fn get_kb_read_tool_def() -> Tool {
    Tool {
        name: "kb_read".to_string(),
        description: Some("Reads a document from the project's knowledge base.".to_string()),
        input_schema: json!({
            "type": "object",
            "properties": {
                "path": {
                    "type": "string",
                    "description": "The path to the document, relative to the kb/ directory (e.g. 'graveyard/grave.md')."
                }
            },
            "required": ["path"]
        })
    }
}

pub fn get_kb_record_tool_def() -> Tool {
    Tool {
        name: "kb_record".to_string(),
        description: Some("Records a new document to the knowledge base or graveyard.".to_string()),
        input_schema: json!({
            "type": "object",
            "properties": {
                "scope": {
                    "type": "string",
                    "description": "Scope of the document. One of 'active' (default) or 'grave'."
                },
                "title": {
                    "type": "string",
                    "description": "Title of the document."
                },
                "summary": {
                    "type": "string",
                    "description": "Brief summary of the document."
                },
                "content": {
                    "type": "string",
                    "description": "The markdown content to record."
                }
            },
            "required": ["title", "summary", "content"]
        })
    }
}

pub fn get_kb_audit_tool_def() -> Tool {
    Tool {
        name: "kb_audit".to_string(),
        description: Some("Audits a technical proposal against known anti-patterns in the graveyard.".to_string()),
        input_schema: json!({
            "type": "object",
            "properties": {
                "proposal": {
                    "type": "string",
                    "description": "The technical proposal text to audit."
                }
            },
            "required": ["proposal"]
        })
    }
}

pub fn execute_kb_search(args: Value) -> Result<CallToolResult, JsonRpcError> {
    let query = args.get("query")
        .and_then(|v| v.as_str())
        .ok_or_else(|| JsonRpcError {
            code: -32602,
            message: "Missing required parameter: query".to_string(),
            data: None,
        })?;

    let scope = args.get("scope").and_then(|v| v.as_str());
    let limit = args.get("limit")
        .and_then(|v| v.as_u64())
        .map(|v| v as usize)
        .unwrap_or(5);

    let result = crate::knowledge::kb_search(query, scope, limit)
        .map_err(|e| JsonRpcError {
            code: -32000,
            message: format!("Error: {}", e),
            data: None,
        })?;

    Ok(CallToolResult {
        content: vec![Content::Text {
            text: result,
        }],
        is_error: Some(false),
    })
}

pub fn execute_kb_read(args: Value) -> Result<CallToolResult, JsonRpcError> {
    let path = args.get("path")
        .and_then(|v| v.as_str())
        .ok_or_else(|| JsonRpcError {
            code: -32602,
            message: "Missing required parameter: path".to_string(),
            data: None,
        })?;

    let result = crate::knowledge::kb_read(path)
        .unwrap_or_else(|e| format!("Error: {}", e));

    Ok(CallToolResult {
        content: vec![Content::Text {
            text: result,
        }],
        is_error: Some(false),
    })
}

pub fn execute_kb_record(args: Value) -> Result<CallToolResult, JsonRpcError> {
    let scope = args.get("scope").and_then(|v| v.as_str()).unwrap_or("active");
    let title = args.get("title").and_then(|v| v.as_str()).ok_or_else(|| JsonRpcError {
        code: -32602,
        message: "Missing required parameter: title".to_string(),
        data: None,
    })?;
    let summary = args.get("summary").and_then(|v| v.as_str()).ok_or_else(|| JsonRpcError {
        code: -32602,
        message: "Missing required parameter: summary".to_string(),
        data: None,
    })?;
    let content = args.get("content").and_then(|v| v.as_str()).ok_or_else(|| JsonRpcError {
        code: -32602,
        message: "Missing required parameter: content".to_string(),
        data: None,
    })?;

    let result = crate::knowledge::kb_record(scope, title, summary, content)
        .unwrap_or_else(|e| format!("Error: {}", e));

    Ok(CallToolResult {
        content: vec![Content::Text {
            text: result,
        }],
        is_error: Some(false),
    })
}

pub fn execute_kb_audit(args: Value) -> Result<CallToolResult, JsonRpcError> {
    let proposal = args.get("proposal").and_then(|v| v.as_str()).ok_or_else(|| JsonRpcError {
        code: -32602,
        message: "Missing required parameter: proposal".to_string(),
        data: None,
    })?;

    let result = crate::knowledge::kb_audit(proposal)
        .unwrap_or_else(|e| format!("Error: {}", e));

    Ok(CallToolResult {
        content: vec![Content::Text {
            text: result,
        }],
        is_error: Some(false),
    })
}


#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_echo_success() {
        let args = json!({"message": "hello world"});
        let result = execute_echo(Some(args)).unwrap();
        assert_eq!(result.content.len(), 1);
        let Content::Text { text } = &result.content[0];
        assert_eq!(text, "hello world");
    }

    #[test]
    fn test_echo_missing_args() {
        let result = execute_echo(None);
        assert!(result.is_err());
        let err = result.unwrap_err();
        assert_eq!(err.code, -32602);
    }

    #[test]
    fn test_ping_execution() {
        let result = execute_ping().unwrap();
        let Content::Text { text } = &result.content[0];
        assert!(text.starts_with("pong: "));
    }

    #[test]
    fn test_get_status_execution() {
        let result = execute_get_status().unwrap();
        let Content::Text { text } = &result.content[0];
        let parsed: Value = serde_json::from_str(text).unwrap();
        assert_eq!(parsed.get("status").unwrap().as_str().unwrap(), "running");
        assert!(parsed.get("version").is_some());
        assert!(parsed.get("current_directory").is_some());
    }

    #[test]
    fn test_list_files_execution() {
        let result = execute_list_files(None).unwrap();
        let Content::Text { text } = &result.content[0];
        let parsed: Value = serde_json::from_str(text).unwrap();
        let files = parsed.get("files").unwrap().as_array().unwrap();
        assert!(!files.is_empty());
        let has_cargo = files.iter().any(|f| f.as_str().unwrap() == "Cargo.toml");
        assert!(has_cargo);
    }

    #[test]
    fn test_write_and_grep_file() {
        let _temp_dir = std::env::temp_dir();
        let test_file = "test_run_file.txt";
        let target_path = format!("target/{}", test_file);

        // write
        let write_args = json!({
            "path": target_path,
            "content": "Line 1: EnginEdge is ultra fast\nLine 2: Tree-sitter AST engine\nLine 3: Secret token ghp_111111111111111111111111111111111111"
        });
        let write_res = execute_write_file(Some(write_args)).unwrap();
        let Content::Text { text: w_text } = &write_res.content[0];
        assert!(w_text.contains("written"));

        // grep
        let grep_args = json!({
            "query": "Tree-sitter",
            "path": target_path
        });
        let grep_res = execute_grep_search(Some(grep_args)).unwrap();
        let Content::Text { text: g_text } = &grep_res.content[0];
        assert!(g_text.contains("Tree-sitter AST engine"));

        // append
        let append_args = json!({
            "path": target_path,
            "content": "\nLine 4: Appended chunk successfully",
            "append": true
        });
        let append_res = execute_write_file(Some(append_args)).unwrap();
        let Content::Text { text: app_text } = &append_res.content[0];
        assert!(app_text.contains("written"));

        let read_args = json!({
            "path": target_path
        });
        let read_res = execute_read_file(Some(read_args)).unwrap();
        let Content::Text { text: r_text } = &read_res.content[0];
        assert!(r_text.contains("Line 4: Appended chunk successfully"));

        // cleanup
        let _ = std::fs::remove_file(target_path);
    }

    #[test]
    fn test_append_file_tool_execution() {
        let target_path = "target/test_append_tool_file.txt";

        // Initial write using write_file
        let write_args = json!({
            "path": target_path,
            "content": "Line 1: Primary component\n"
        });
        let write_res = execute_write_file(Some(write_args)).unwrap();
        assert_eq!(write_res.is_error, None);

        // Append using append_file
        let append_args = json!({
            "path": target_path,
            "content": "Line 2: Secondary test suite\n"
        });
        let append_res = execute_append_file(Some(append_args)).unwrap();
        assert_eq!(append_res.is_error, None);

        // Read and verify
        let read_args = json!({
            "path": target_path
        });
        let read_res = execute_read_file(Some(read_args)).unwrap();
        let Content::Text { text } = &read_res.content[0];
        assert!(text.contains("Line 1: Primary component"));
        assert!(text.contains("Line 2: Secondary test suite"));

        // Cleanup
        let _ = std::fs::remove_file(target_path);
    }

    #[test]
    fn test_read_file_execution() {
        let args = json!({
            "path": "Cargo.toml",
            "start_line": 1,
            "end_line": 5
        });
        let res = execute_read_file(Some(args)).unwrap();
        assert_eq!(res.is_error, None);
        let Content::Text { text } = &res.content[0];
        assert!(text.contains("Cargo.toml"));
        assert!(text.contains("total_lines"));
        assert!(text.contains("[package]"));
    }

    #[test]
    fn test_run_verification_whitelist() {
        // Dev mode: cargo check (weight 15) is allowed
        let res = execute_run_verification_with_policy(
            Some(json!({
                "command": "cargo check"
            })),
            crate::policy::PolicyMode::Dev,
            40,
        )
        .unwrap();
        assert_eq!(res.is_error, None);

        // Dev mode: cmake (weight 60), pipes, cd, python --version, and git stash are denied
        for cmd in [
            "cmake -B build",
            "cargo check | grep error",
            "cd src && cargo check",
            "python3 --version",
            "git stash",
        ] {
            let dev_res = execute_run_verification_with_policy(
                Some(json!({ "command": cmd })),
                crate::policy::PolicyMode::Dev,
                40,
            );
            assert!(dev_res.is_err(), "Expected Dev mode to reject '{}'", cmd);
        }

        // Eval mode: disallowed dangerous commands and unsafe redirects remain rejected
        for cmd in [
            "rm -rf /",
            "cargo check && rm -rf /",
            "cargo check > out.txt",
        ] {
            let eval_bad = execute_run_verification_with_policy(
                Some(json!({ "command": cmd })),
                crate::policy::PolicyMode::Eval,
                75,
            );
            assert!(eval_bad.is_err(), "Expected Eval mode to reject '{}'", cmd);
        }
    }

    #[tokio::test]
    async fn test_cloud_tools_offline_fallback() {
        let bridge = CloudBridge::new(None);

        let survey_res = execute_survey_architecture(Some(json!({"query": "test"})), &bridge).await;
        assert!(survey_res.is_err());
        assert_eq!(survey_res.unwrap_err().code, -32000);

        let search_res = execute_search_code_examples(Some(json!({"query": "test", "lang": "rust"})), &bridge).await;
        assert!(search_res.is_err());
        assert_eq!(search_res.unwrap_err().code, -32000);

        let fetch_res = execute_fetch_doc(Some(json!({"url": "test"})), &bridge).await;
        assert!(fetch_res.is_err());
        assert_eq!(fetch_res.unwrap_err().code, -32000);

        let inspect_res = execute_inspect_spec(Some(json!({"spec_url": "test"})), &bridge).await;
        assert!(inspect_res.is_err());
        assert_eq!(inspect_res.unwrap_err().code, -32000);
    }

    #[test]
    fn test_tools_preset_full() {
        let tools = get_filtered_mcp_tools(Some("full"), None, None, false);
        assert_eq!(tools.len(), 18);
        assert!(tools.iter().any(|t| t.name == "edit_file"));

        let default_tools = get_filtered_mcp_tools(None, None, None, false);
        assert_eq!(default_tools.len(), 18);

        let kb_tools = get_filtered_mcp_tools(Some("full"), None, None, true);
        assert_eq!(kb_tools.len(), 22);
    }

    #[test]
    fn test_tools_preset_light() {
        let tools = get_filtered_mcp_tools(Some("light"), None, None, false);
        assert_eq!(tools.len(), 9);

        // Verify duplicates and overlaps are stripped
        let names: Vec<&str> = tools.iter().map(|t| t.name.as_str()).collect();
        assert!(!names.contains(&"read_file"));
        assert!(!names.contains(&"write_file"));
        assert!(!names.contains(&"edit_file"));
        assert!(!names.contains(&"append_file"));
        assert!(!names.contains(&"list_files"));
        assert!(!names.contains(&"grep_search"));
        assert!(!names.contains(&"ping"));
        assert!(!names.contains(&"echo"));

        // Verify core differentiators are present
        assert!(names.contains(&"get_outline"));
        assert!(names.contains(&"read_symbol"));
        assert!(names.contains(&"replace_symbol"));
        assert!(names.contains(&"survey_architecture"));
        assert!(names.contains(&"get_status"));
        assert!(names.contains(&"run_verification"));
    }

    #[test]
    fn test_tools_preset_ast_only() {
        let tools = get_filtered_mcp_tools(Some("ast-only"), None, None, false);
        assert_eq!(tools.len(), 3);
        let names: Vec<&str> = tools.iter().map(|t| t.name.as_str()).collect();
        assert_eq!(names, vec!["get_outline", "read_symbol", "replace_symbol"]);
    }

    #[test]
    fn test_tools_preset_light_with_include_and_exclude() {
        // Include read_file into light preset
        let tools_with_inc = get_filtered_mcp_tools(Some("light"), Some("read_file"), None, false);
        assert_eq!(tools_with_inc.len(), 10);
        let names_inc: Vec<&str> = tools_with_inc.iter().map(|t| t.name.as_str()).collect();
        assert!(names_inc.contains(&"read_file"));

        // Exclude run_verification from light preset
        let tools_with_exc = get_filtered_mcp_tools(Some("light"), None, Some("run_verification"), false);
        assert_eq!(tools_with_exc.len(), 8);
        let names_exc: Vec<&str> = tools_with_exc.iter().map(|t| t.name.as_str()).collect();
        assert!(!names_exc.contains(&"run_verification"));

        // Combined include & exclude
        let tools_combined = get_filtered_mcp_tools(Some("light"), Some("ping,echo"), Some("survey_architecture"), false);
        let names_comb: Vec<&str> = tools_combined.iter().map(|t| t.name.as_str()).collect();
        assert_eq!(names_comb.len(), 10); // 9 + 2 - 1 = 10
        assert!(names_comb.contains(&"ping"));
        assert!(names_comb.contains(&"echo"));
        assert!(!names_comb.contains(&"survey_architecture"));
    }

    #[test]
    fn test_run_verification_quoted_args_and_eval_python() {
        let cmd = json!({
            "command": r#"python3 -c "import sys; print('hello world')""#
        });

        // Dev mode (weight 40) denies python3 -c (weight 60)
        let dev_res = execute_run_verification_with_weight(Some(cmd.clone()), Some(40));
        assert!(dev_res.is_err());

        // Eval mode (weight 75) executes python3 -c cleanly with quoted spaces & semicolons
        let eval_res = execute_run_verification_with_weight(Some(cmd), Some(75)).unwrap();
        assert_eq!(eval_res.is_error, None);
        let Content::Text { text } = &eval_res.content[0];
        let parsed: Value = serde_json::from_str(text).unwrap();
        assert_eq!(parsed["success"], true);
        assert_eq!(parsed["exit_code"], 0);
        assert!(parsed["stdout"].as_str().unwrap().contains("hello world"));

        // Bounded timeout terminates runaway process cleanly
        let timeout_res = execute_run_verification_with_weight(
            Some(json!({
                "command": "python3 -c \"import time; time.sleep(5)\"",
                "timeout_secs": 1
            })),
            Some(75),
        )
        .unwrap();
        assert_eq!(timeout_res.is_error, Some(true));
        let Content::Text { text } = &timeout_res.content[0];
        let parsed_timeout: Value = serde_json::from_str(text).unwrap();
        assert_eq!(parsed_timeout["success"], false);
        assert!(parsed_timeout["stderr"]
            .as_str()
            .unwrap()
            .contains("timed out and was terminated"));
    }

    #[test]
    fn test_run_verification_eval_shell_features() {
        let eval_mode = crate::policy::PolicyMode::Eval;
        let dev_mode = crate::policy::PolicyMode::Dev;

        // 1. python3 --version in Eval mode
        let ver_res = execute_run_verification_with_policy(
            Some(json!({ "command": "python3 --version" })),
            eval_mode,
            75,
        )
        .unwrap();
        assert_eq!(ver_res.is_error, None);
        let Content::Text { text } = &ver_res.content[0];
        let ver_json: Value = serde_json::from_str(text).unwrap();
        assert_eq!(ver_json["success"], true);
        let version_out = format!(
            "{}{}",
            ver_json["stdout"].as_str().unwrap(),
            ver_json["stderr"].as_str().unwrap()
        );
        assert!(version_out.contains("Python"));

        // 2. Multiline python3 -c "..." in Eval mode
        let multiline_cmd = json!({ "command": "python3 -c \"a=1\nprint(a + 41)\"" });
        assert!(execute_run_verification_with_policy(Some(multiline_cmd.clone()), dev_mode, 40).is_err());
        let multi_res = execute_run_verification_with_policy(Some(multiline_cmd), eval_mode, 75).unwrap();
        let Content::Text { text } = &multi_res.content[0];
        let multi_json: Value = serde_json::from_str(text).unwrap();
        assert_eq!(multi_json["success"], true);
        assert_eq!(multi_json["stdout"].as_str().unwrap().trim(), "42");

        // 3. Pipe + 2>&1 in Eval mode (rejected in Dev mode)
        let pipe_cmd = json!({
            "command": r#"python3 -u -c "import sys; print('line1'); print('line2'); print('errline', file=sys.stderr)" 2>&1 | tail -n 2"#
        });
        assert!(execute_run_verification_with_policy(Some(pipe_cmd.clone()), dev_mode, 40).is_err());
        let pipe_res = execute_run_verification_with_policy(Some(pipe_cmd), eval_mode, 75).unwrap();
        let Content::Text { text } = &pipe_res.content[0];
        let pipe_json: Value = serde_json::from_str(text).unwrap();
        assert_eq!(pipe_json["success"], true);
        let pipe_out = pipe_json["stdout"].as_str().unwrap();
        assert!(!pipe_out.contains("line1"), "stdout: {}", pipe_out);
        assert!(pipe_out.contains("line2"), "stdout: {}", pipe_out);
        assert!(pipe_out.contains("errline"), "stdout: {}", pipe_out);

        // 4. Relative workspace cd in Eval mode (rejected in Dev mode)
        let cd_cmd = json!({
            "command": r#"cd src && python3 -c "import os; print(os.path.basename(os.getcwd()))""#
        });
        assert!(execute_run_verification_with_policy(Some(cd_cmd.clone()), dev_mode, 40).is_err());
        let cd_res = execute_run_verification_with_policy(Some(cd_cmd), eval_mode, 75).unwrap();
        let Content::Text { text } = &cd_res.content[0];
        let cd_json: Value = serde_json::from_str(text).unwrap();
        assert_eq!(cd_json["success"], true);
        assert_eq!(cd_json["stdout"].as_str().unwrap().trim(), "src");

        // 5. Controlled /tmp redirect in Eval mode
        let tmp_file = format!("/tmp/enginedge_eval_redirect_{}.txt", std::process::id());
        let redir_cmd = json!({
            "command": format!("python3 -c \"print('saved_to_tmp')\" > {} 2>&1", tmp_file)
        });
        let redir_res = execute_run_verification_with_policy(Some(redir_cmd), eval_mode, 75).unwrap();
        let Content::Text { text } = &redir_res.content[0];
        let redir_json: Value = serde_json::from_str(text).unwrap();
        assert_eq!(redir_json["success"], true);
        let saved = std::fs::read_to_string(&tmp_file).unwrap();
        assert!(saved.contains("saved_to_tmp"));
        let _ = std::fs::remove_file(&tmp_file);

        // 6. Piped shell command timeout terminates process group cleanly without hanging
        let pipe_timeout_res = execute_run_verification_with_policy(
            Some(json!({
                "command": "python3 -c \"import time; time.sleep(5)\" 2>&1 | cat",
                "timeout_secs": 1
            })),
            eval_mode,
            75,
        )
        .unwrap();
        assert_eq!(pipe_timeout_res.is_error, Some(true));
        let Content::Text { text } = &pipe_timeout_res.content[0];
        let pipe_timeout_json: Value = serde_json::from_str(text).unwrap();
        assert_eq!(pipe_timeout_json["success"], false);
        assert!(pipe_timeout_json["stderr"]
            .as_str()
            .unwrap()
            .contains("timed out and was terminated"));

        // 7. Benign Python env prefixes in Eval mode (rejected in Dev mode)
        let env_cmd = json!({
            "command": r#"PYTHONPATH=. PYTHONUNBUFFERED=1 python3 -c "import os; print(os.getenv('PYTHONPATH'), os.getenv('PYTHONUNBUFFERED'))""#
        });
        assert!(execute_run_verification_with_policy(Some(env_cmd.clone()), dev_mode, 40).is_err());
        let env_res = execute_run_verification_with_policy(Some(env_cmd), eval_mode, 75).unwrap();
        assert_eq!(env_res.is_error, None);
        let Content::Text { text } = &env_res.content[0];
        let env_json: Value = serde_json::from_str(text).unwrap();
        assert_eq!(env_json["success"], true);
        assert_eq!(env_json["stdout"].as_str().unwrap().trim(), ". 1");

        // Verify `.env` boundary check does not false-positive on `os.environ[...]`
        let environ_cmd = json!({
            "command": r#"PYTHONPATH=. PYTHONUNBUFFERED=1 python3 -c "import os; print(os.environ['PYTHONPATH'], os.environ['PYTHONUNBUFFERED'])""#
        });
        assert!(execute_run_verification_with_policy(Some(environ_cmd.clone()), dev_mode, 40).is_err());
        let environ_res = execute_run_verification_with_policy(Some(environ_cmd), eval_mode, 75).unwrap();
        assert_eq!(environ_res.is_error, None);
        let Content::Text { text } = &environ_res.content[0];
        let environ_json: Value = serde_json::from_str(text).unwrap();
        assert_eq!(environ_json["success"], true);
        assert_eq!(environ_json["stdout"].as_str().unwrap().trim(), ". 1");

        // 8. Semicolon ';' chaining in Eval mode (rejected in Dev mode)
        let semi_cmd = json!({
            "command": r#"pwd; python3 -c "print('semi_ok')""#
        });
        assert!(execute_run_verification_with_policy(Some(semi_cmd.clone()), dev_mode, 40).is_err());
        let semi_res = execute_run_verification_with_policy(Some(semi_cmd), eval_mode, 75).unwrap();
        assert_eq!(semi_res.is_error, None);
        let Content::Text { text } = &semi_res.content[0];
        let semi_json: Value = serde_json::from_str(text).unwrap();
        assert_eq!(semi_json["success"], true);
        assert!(semi_json["stdout"].as_str().unwrap().contains("semi_ok"));

        // 9. Standalone POSIX inspection (`grep`) and safe `/tmp` `touch` + `rm -f` in Eval mode (rejected in Dev mode)
        let tmp_touch_file = format!("/tmp/enginedge_038_touch_{}.txt", std::process::id());
        let touch_cmd = json!({
            "command": format!("touch {}", tmp_touch_file)
        });
        assert!(execute_run_verification_with_policy(Some(touch_cmd.clone()), dev_mode, 40).is_err());
        let touch_res = execute_run_verification_with_policy(Some(touch_cmd), eval_mode, 75).unwrap();
        assert_eq!(touch_res.is_error, None);
        assert!(std::path::Path::new(&tmp_touch_file).exists());
        let rm_touch_res = execute_run_verification_with_policy(
            Some(json!({ "command": format!("rm -f {}", tmp_touch_file) })),
            eval_mode,
            75,
        )
        .unwrap();
        assert_eq!(rm_touch_res.is_error, None);
        assert!(!std::path::Path::new(&tmp_touch_file).exists());

        let tmp_posix_file = format!("/tmp/enginedge_038_test_{}.txt", std::process::id());
        std::fs::write(&tmp_posix_file, "alpha_038\nbeta_038\n").unwrap();

        let grep_cmd = json!({
            "command": format!("grep -n beta_038 {}", tmp_posix_file)
        });
        assert!(execute_run_verification_with_policy(Some(grep_cmd.clone()), dev_mode, 40).is_err());
        let grep_res = execute_run_verification_with_policy(Some(grep_cmd), eval_mode, 75).unwrap();
        assert_eq!(grep_res.is_error, None);
        let Content::Text { text } = &grep_res.content[0];
        let grep_json: Value = serde_json::from_str(text).unwrap();
        assert_eq!(grep_json["success"], true);
        assert!(grep_json["stdout"].as_str().unwrap().contains("2:beta_038"));

        let rm_cmd = json!({
            "command": format!("rm -f {}", tmp_posix_file)
        });
        assert!(execute_run_verification_with_policy(Some(rm_cmd.clone()), dev_mode, 40).is_err());
        let rm_res = execute_run_verification_with_policy(Some(rm_cmd), eval_mode, 75).unwrap();
        assert_eq!(rm_res.is_error, None);
        let Content::Text { text } = &rm_res.content[0];
        let rm_json: Value = serde_json::from_str(text).unwrap();
        assert_eq!(rm_json["success"], true);
        assert!(!std::path::Path::new(&tmp_posix_file).exists());
    }

    #[test]
    fn test_edit_file_tool_execution() {
        let target_path = "target/test_edit_tool_file.py";
        let initial = "\
class Alpha:
    def run(self):
        value = 1
        return value

class Beta:
    def run(self):
        value = 1
        return value
";
        std::fs::write(target_path, initial).unwrap();

        // 1. Unique exact replacement updates only Beta
        let res = execute_edit_file(Some(json!({
            "path": target_path,
            "old_string": "class Beta:\n    def run(self):\n        value = 1",
            "new_string": "class Beta:\n    def run(self):\n        value = 42"
        })))
        .unwrap();
        assert_eq!(res.is_error, None);
        let Content::Text { text } = &res.content[0];
        let parsed: Value = serde_json::from_str(text).unwrap();
        assert_eq!(parsed["status"], "edited");
        assert_eq!(parsed["replacements"], 1);
        assert_eq!(parsed["old_line_range"], json!([6, 8]));

        let after_one = std::fs::read_to_string(target_path).unwrap();
        assert!(after_one.contains("class Alpha:\n    def run(self):\n        value = 1"));
        assert!(after_one.contains("class Beta:\n    def run(self):\n        value = 42"));

        // 2. Non-existent old_string fails cleanly
        let not_found = execute_edit_file(Some(json!({
            "path": target_path,
            "old_string": "value = 999",
            "new_string": "value = 0"
        })));
        assert!(not_found.is_err());

        // 3. Ambiguous multiple matches fail with line numbers unless replace_all=true
        let ambig = execute_edit_file(Some(json!({
            "path": target_path,
            "old_string": "return value",
            "new_string": "return value + 1"
        })));
        assert!(ambig.is_err());
        let ambig_msg = ambig.unwrap_err().message;
        assert!(ambig_msg.contains("matched 2 times"), "msg: {}", ambig_msg);
        assert!(ambig_msg.contains("4, 9"), "msg: {}", ambig_msg);

        let replace_all_res = execute_edit_file(Some(json!({
            "path": target_path,
            "old_string": "return value",
            "new_string": "return value + 1",
            "replace_all": true
        })))
        .unwrap();
        let Content::Text { text: ra_text } = &replace_all_res.content[0];
        let ra_parsed: Value = serde_json::from_str(ra_text).unwrap();
        assert_eq!(ra_parsed["replacements"], 2);

        // 4. Empty old_string and identical old_string == new_string fail
        assert!(execute_edit_file(Some(json!({
            "path": target_path,
            "old_string": "",
            "new_string": "x"
        })))
        .is_err());
        assert!(execute_edit_file(Some(json!({
            "path": target_path,
            "old_string": "value = 42",
            "new_string": "value = 42"
        })))
        .is_err());

        // 5. Python syntax regression guard prevents syntax-breaking edits from being written
        let before_bad = std::fs::read_to_string(target_path).unwrap();
        let bad_syntax = execute_edit_file(Some(json!({
            "path": target_path,
            "old_string": "class Alpha:\n    def run(self):\n        value = 1",
            "new_string": "class Alpha:\n    def run(self):\n        value = ("
        })));
        assert!(bad_syntax.is_err());
        assert!(bad_syntax.unwrap_err().message.contains("syntax error"));
        assert_eq!(std::fs::read_to_string(target_path).unwrap(), before_bad);

        // 6. Deletion (new_string: "") succeeds when syntax remains valid
        let del_res = execute_edit_file(Some(json!({
            "path": target_path,
            "old_string": "\nclass Beta:\n    def run(self):\n        value = 42\n        return value + 1\n",
            "new_string": ""
        })));
        assert!(del_res.is_ok(), "deletion failed: {:?}", del_res);
        assert!(!std::fs::read_to_string(target_path).unwrap().contains("class Beta"));

        // 7. Security jail rejects traversal outside workspace
        let escape = execute_edit_file(Some(json!({
            "path": "../outside.txt",
            "old_string": "a",
            "new_string": "b"
        })));
        assert!(escape.is_err());

        let _ = std::fs::remove_file(target_path);
    }
}
