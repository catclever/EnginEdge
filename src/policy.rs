use std::path::{Component, Path};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::RwLock;
use once_cell::sync::Lazy;
use serde::{Deserialize, Serialize};

pub const DEFAULT_DEV_WEIGHT: u32 = 40;
pub const DEFAULT_EVAL_WEIGHT: u32 = 75;
pub const PERMANENT_BLOCK_WEIGHT: u32 = 100;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PolicyMode {
    Dev,
    Eval,
    Custom,
}

impl PolicyMode {
    pub fn as_str(&self) -> &'static str {
        match self {
            PolicyMode::Dev => "dev",
            PolicyMode::Eval => "eval",
            PolicyMode::Custom => "custom",
        }
    }

    pub fn default_weight(&self) -> u32 {
        match self {
            PolicyMode::Dev => DEFAULT_DEV_WEIGHT,
            PolicyMode::Eval => DEFAULT_EVAL_WEIGHT,
            PolicyMode::Custom => DEFAULT_DEV_WEIGHT,
        }
    }
}

static CURRENT_MODE: Lazy<RwLock<PolicyMode>> = Lazy::new(|| RwLock::new(PolicyMode::Dev));
static CURRENT_MAX_WEIGHT: AtomicU32 = AtomicU32::new(DEFAULT_DEV_WEIGHT);

pub fn init_policy(mode_str: &str, max_weight_override: Option<u32>) {
    let mode = match mode_str.to_ascii_lowercase().as_str() {
        "eval" | "benchmark" | "bench" => PolicyMode::Eval,
        "dev" | "development" => PolicyMode::Dev,
        _ => PolicyMode::Custom,
    };

    let weight = max_weight_override.unwrap_or_else(|| mode.default_weight()).min(99);

    if let Ok(mut lock) = CURRENT_MODE.write() {
        *lock = mode;
    }
    CURRENT_MAX_WEIGHT.store(weight, Ordering::SeqCst);
}

pub fn get_current_mode() -> PolicyMode {
    CURRENT_MODE.read().map(|l| *l).unwrap_or(PolicyMode::Dev)
}

pub fn get_max_weight() -> u32 {
    CURRENT_MAX_WEIGHT.load(Ordering::SeqCst)
}

pub fn set_max_weight(weight: u32) {
    let clamped = weight.min(99);
    CURRENT_MAX_WEIGHT.store(clamped, Ordering::SeqCst);
    if let Ok(mut lock) = CURRENT_MODE.write() {
        *lock = PolicyMode::Custom;
    }
}

pub fn get_policy_summary() -> String {
    let mode = get_current_mode();
    let weight = get_max_weight();
    match mode {
        PolicyMode::Dev => format!("Dev Mode (Max Weight: {}) - Safe development, unit tests & linting allowed", weight),
        PolicyMode::Eval => format!("Eval Mode (Max Weight: {}) - Benchmark extended: multi-language builds, multiline python -c, python -m, benign python env prefixes, git inspect/stash/rollback/clean -f, read-only POSIX tools (grep/rg/cat/head/tail/ls/find/wc/pwd/which/nl/sed -n), workspace mkdir/touch/rm -f, workspace cd (/testbed), ';'/&& chains, safe pipes & redirects allowed", weight),
        PolicyMode::Custom => format!("Custom Policy (Max Weight: {})", weight),
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum PolicyCheckResult {
    Allowed {
        weight: u32,
        sub_commands: Vec<String>,
        use_shell: bool,
    },
    Denied {
        weight: u32,
        reason: String,
    },
}

/// Bug fix: `lower_cmd.contains(".env")` produced false positives on Python attributes such as
/// `os.environ`, `sys.env`, `self.env`, and `my_obj.env_var`.
/// Method: inspect every `".env"` occurrence and require non-identifier preceding boundary and a
/// valid separator/suffix boundary after `".env"` (matching `.env`, `.env.local`, `.env_prod`,
/// `.env-dev`, `.env*`, etc. while ignoring `.environ`, `.environment`, `.envy`).
/// Caveat: expects an ASCII-lowercased command string so case variants like `.ENV` are also caught.
fn matches_dotenv_secret(lower_cmd: &str) -> bool {
    for (idx, _) in lower_cmd.match_indices(".env") {
        let prev_char = lower_cmd[..idx].chars().next_back();
        let next_char = lower_cmd[idx + 4..].chars().next();

        let prev_ok = prev_char.is_none_or(|c| !c.is_ascii_alphanumeric() && c != '_');
        let next_ok = next_char.is_none_or(|c| {
            c.is_ascii_whitespace()
                || matches!(
                    c,
                    '.' | '_'
                        | '-'
                        | '/'
                        | '*'
                        | '?'
                        | '\''
                        | '"'
                        | ')'
                        | ']'
                        | '}'
                        | ','
                        | ';'
                        | ':'
                        | '>'
                        | '<'
                        | '|'
                        | '&'
                )
        });

        if prev_ok && next_ok {
            return true;
        }
    }
    false
}

/// Evaluates command string against fixed, deterministic security rules (0-100 scale) using current mode and max weight.
pub fn evaluate_command(raw_cmd: &str) -> PolicyCheckResult {
    evaluate_command_with_policy(raw_cmd, get_current_mode(), get_max_weight())
}

/// Evaluates command string under strict `PolicyMode::Dev` rules with an explicit max weight threshold (backward-compatible).
pub fn evaluate_command_with_weight(raw_cmd: &str, max_allowed: u32) -> PolicyCheckResult {
    evaluate_command_with_policy(raw_cmd, PolicyMode::Dev, max_allowed)
}

/// Evaluates command string against deterministic security rules for an explicit `PolicyMode` and max weight threshold.
pub fn evaluate_command_with_policy(
    raw_cmd: &str,
    mode: PolicyMode,
    max_allowed: u32,
) -> PolicyCheckResult {
    let raw_cmd = raw_cmd.trim();
    if raw_cmd.is_empty() {
        return PolicyCheckResult::Denied {
            weight: PERMANENT_BLOCK_WEIGHT,
            reason: "Empty verification command".to_string(),
        };
    }

    // 1. Security Jail Path Escape Check
    if raw_cmd.contains("..") {
        let hint = if mode == PolicyMode::Eval {
            "Hint: use workspace-relative paths from the repo root or '/testbed/<subdir>' without '..'."
        } else {
            "Hint: use workspace-relative paths from the repo root without '..'."
        };
        return PolicyCheckResult::Denied {
            weight: PERMANENT_BLOCK_WEIGHT,
            reason: format!("Directory traversal '..' strictly blocked by policy. {}", hint),
        };
    }

    // 2. Sensitive file access check
    let lower_cmd = raw_cmd.to_ascii_lowercase();
    if matches_dotenv_secret(&lower_cmd) {
        return PolicyCheckResult::Denied {
            weight: PERMANENT_BLOCK_WEIGHT,
            reason: "Access to sensitive file or pattern '.env' blocked by policy. Hint: avoid accessing credentials, keys, or '.env' files.".to_string(),
        };
    }
    for sensitive in ["id_rsa", "id_ed25519", ".pem", ".key", ".aws", ".ssh", "credentials"] {
        if lower_cmd.contains(sensitive) {
            return PolicyCheckResult::Denied {
                weight: PERMANENT_BLOCK_WEIGHT,
                reason: format!(
                    "Access to sensitive file or pattern '{}' blocked by policy. Hint: avoid accessing credentials, keys, or '.env' files.",
                    sensitive
                ),
            };
        }
    }

    // 3. Red Line Metacharacter Check & Controlled '&&' / Eval ';' Chain Split (quote-aware)
    let (parts, needs_shell) = match split_and_chains_for_mode(raw_cmd, mode) {
        Ok(res) => res,
        Err(reason) => {
            return PolicyCheckResult::Denied {
                weight: PERMANENT_BLOCK_WEIGHT,
                reason,
            };
        }
    };

    let is_chained = parts.len() > 1;
    let chain_penalty = if is_chained { 10 } else { 0 };

    let mut highest_sub_weight = 0;
    let mut parsed_commands = Vec::new();
    let mut use_shell = needs_shell;

    for part in parts {
        if mode != PolicyMode::Eval {
            let tokens = match tokenize_subcommand(&part) {
                Ok(t) => t,
                Err(reason) => {
                    return PolicyCheckResult::Denied {
                        weight: PERMANENT_BLOCK_WEIGHT,
                        reason,
                    };
                }
            };
            if tokens.is_empty() {
                return PolicyCheckResult::Denied {
                    weight: PERMANENT_BLOCK_WEIGHT,
                    reason: "Empty command fragment".to_string(),
                };
            }

            let (sub_weight, _) = match evaluate_single_subcommand(&tokens, mode) {
                Ok(w) => w,
                Err(reason) => {
                    return PolicyCheckResult::Denied {
                        weight: PERMANENT_BLOCK_WEIGHT,
                        reason,
                    };
                }
            };

            if sub_weight > highest_sub_weight {
                highest_sub_weight = sub_weight;
            }
        } else {
            let stages = match split_eval_pipeline(&part) {
                Ok(s) => s,
                Err(reason) => {
                    return PolicyCheckResult::Denied {
                        weight: PERMANENT_BLOCK_WEIGHT,
                        reason,
                    };
                }
            };
            if stages.len() > 1 {
                use_shell = true;
            }

            for (stage_idx, stage) in stages.iter().enumerate() {
                let (cmd_tokens, had_redirect) = match tokenize_eval_stage(stage) {
                    Ok(res) => res,
                    Err(reason) => {
                        return PolicyCheckResult::Denied {
                            weight: PERMANENT_BLOCK_WEIGHT,
                            reason,
                        };
                    }
                };
                if cmd_tokens.is_empty() {
                    return PolicyCheckResult::Denied {
                        weight: PERMANENT_BLOCK_WEIGHT,
                        reason: "Empty command fragment".to_string(),
                    };
                }
                if had_redirect {
                    use_shell = true;
                }

                let sub_weight = if stage_idx == 0 {
                    match evaluate_single_subcommand(&cmd_tokens, mode) {
                        Ok((w, cmd_needs_shell)) => {
                            if cmd_needs_shell {
                                use_shell = true;
                            }
                            w
                        }
                        Err(reason) => {
                            return PolicyCheckResult::Denied {
                                weight: PERMANENT_BLOCK_WEIGHT,
                                reason,
                            };
                        }
                    }
                } else {
                    match evaluate_eval_pipe_filter(&cmd_tokens) {
                        Ok(w) => w,
                        Err(reason) => {
                            return PolicyCheckResult::Denied {
                                weight: PERMANENT_BLOCK_WEIGHT,
                                reason,
                            };
                        }
                    }
                };

                if sub_weight > highest_sub_weight {
                    highest_sub_weight = sub_weight;
                }
            }
        }
        parsed_commands.push(part);
    }

    let final_weight = (highest_sub_weight + chain_penalty).min(PERMANENT_BLOCK_WEIGHT);

    if final_weight > max_allowed {
        PolicyCheckResult::Denied {
            weight: final_weight,
            reason: format!(
                "Command weight {} exceeds current limit {} ({}). Required weight: {}",
                final_weight,
                max_allowed,
                mode.as_str(),
                final_weight
            ),
        }
    } else {
        PolicyCheckResult::Allowed {
            weight: final_weight,
            sub_commands: parsed_commands,
            use_shell,
        }
    }
}

/// Validates red-line metacharacters and splits controlled `'&&'` (and in Eval mode unquoted `';'`)
/// chains while respecting single- and double-quoted arguments (so `;` inside quoted
/// `python -c "..."` snippets is preserved without setting `needs_shell`, and in Eval mode quoted
/// `\n` as well as unquoted `|` / safe redirects are permitted for stage validation).
fn split_and_chains_for_mode(
    raw_cmd: &str,
    mode: PolicyMode,
) -> Result<(Vec<String>, bool), String> {
    if raw_cmd.contains('`') {
        return Err(
            "Forbidden shell metacharacter '`' strictly blocked by policy. Hint: avoid command substitution; run separate commands or use inline python -c."
                .to_string(),
        );
    }
    if raw_cmd.contains('$') {
        return Err(
            "Forbidden shell metacharacter '$' strictly blocked by policy. Hint: avoid shell variable expansion or '$()'; pass literal paths/values or use inline python -c."
                .to_string(),
        );
    }
    if raw_cmd.contains('\r') {
        return Err(
            "Forbidden shell metacharacter '\\r' strictly blocked by policy. Hint: remove carriage returns and chain commands with '&&'."
                .to_string(),
        );
    }
    if mode != PolicyMode::Eval && raw_cmd.contains('\n') {
        return Err(
            "Forbidden shell metacharacter '\\n' strictly blocked by policy. Hint: chain commands with '&&' on a single line."
                .to_string(),
        );
    }

    let mut parts = Vec::new();
    let mut current = String::new();
    let mut in_single = false;
    let mut in_double = false;
    let mut needs_shell = false;
    let mut chars = raw_cmd.chars().peekable();

    while let Some(ch) = chars.next() {
        if in_single {
            current.push(ch);
            if ch == '\'' {
                in_single = false;
            }
            continue;
        }

        if in_double {
            current.push(ch);
            if ch == '\\' {
                if let Some(escaped) = chars.next() {
                    current.push(escaped);
                }
            } else if ch == '"' {
                in_double = false;
            }
            continue;
        }

        match ch {
            '\'' => {
                in_single = true;
                current.push(ch);
            }
            '"' => {
                in_double = true;
                current.push(ch);
            }
            '\n' => {
                return Err(
                    "Forbidden shell metacharacter '\\n' outside quotes strictly blocked by policy. Hint: chain commands with '&&', or quote multiline snippets inside python -c \"...\"."
                        .to_string(),
                );
            }
            ';' => {
                if mode != PolicyMode::Eval {
                    return Err(
                        "Forbidden shell metacharacter ';' strictly blocked by policy. Hint: use '&&' to chain allowed commands, or put ';' inside quoted python -c \"...\"."
                            .to_string(),
                    );
                }
                parts.push(current.trim().to_string());
                current.clear();
                needs_shell = true;
            }
            '<' => {
                return Err(
                    "Forbidden shell metacharacter '<' strictly blocked by policy. Hint: avoid stdin redirection/heredocs; use write_file/edit_file or pass inline python -c."
                        .to_string(),
                );
            }
            '|' => {
                if mode != PolicyMode::Eval {
                    return Err(
                        "Forbidden shell metacharacter '|' strictly blocked by policy. Hint: use read_file/grep_search or run commands directly without pipes in dev mode."
                            .to_string(),
                    );
                }
                if chars.peek() == Some(&'|') {
                    return Err(
                        "Forbidden shell metacharacter '||' strictly blocked by policy. Hint: use '&&' to chain allowed commands or run commands separately."
                            .to_string(),
                    );
                }
                current.push(ch);
            }
            '>' => {
                if mode != PolicyMode::Eval {
                    return Err(
                        "Forbidden shell metacharacter '>' strictly blocked by policy. Hint: use write_file/edit_file or pass inline python -c instead of shell redirection."
                            .to_string(),
                    );
                }
                current.push(ch);
                if chars.peek() == Some(&'&') {
                    if let Some(amp) = chars.next() {
                        current.push(amp);
                    }
                }
            }
            '&' => {
                if chars.peek() == Some(&'&') {
                    chars.next();
                    parts.push(current.trim().to_string());
                    current.clear();
                } else if mode == PolicyMode::Eval && chars.peek() == Some(&'>') {
                    current.push('&');
                    if let Some(gt) = chars.next() {
                        current.push(gt);
                    }
                } else {
                    return Err(
                        "Forbidden shell metacharacter '&' strictly blocked by policy. Hint: background execution is blocked; use '&&' to chain allowed commands."
                            .to_string(),
                    );
                }
            }
            _ => current.push(ch),
        }
    }

    if in_single || in_double {
        return Err("Unclosed quote in verification command".to_string());
    }

    parts.push(current.trim().to_string());
    if parts.iter().any(|p| p.is_empty()) {
        return Err("Empty sub-command in '&&' chain".to_string());
    }

    Ok((parts, needs_shell))
}

/// Splits a single chain segment on unquoted `|` into pipeline stages.
fn split_eval_pipeline(part: &str) -> Result<Vec<String>, String> {
    let mut stages = Vec::new();
    let mut current = String::new();
    let mut in_single = false;
    let mut in_double = false;
    let mut chars = part.chars();

    while let Some(ch) = chars.next() {
        if in_single {
            current.push(ch);
            if ch == '\'' {
                in_single = false;
            }
            continue;
        }

        if in_double {
            current.push(ch);
            if ch == '\\' {
                if let Some(escaped) = chars.next() {
                    current.push(escaped);
                }
            } else if ch == '"' {
                in_double = false;
            }
            continue;
        }

        match ch {
            '\'' => {
                in_single = true;
                current.push(ch);
            }
            '"' => {
                in_double = true;
                current.push(ch);
            }
            '|' => {
                stages.push(current.trim().to_string());
                current.clear();
            }
            _ => current.push(ch),
        }
    }

    if in_single || in_double {
        return Err("Unclosed quote in verification command".to_string());
    }

    stages.push(current.trim().to_string());
    if stages.iter().any(|s| s.is_empty()) {
        return Err("Empty stage in '|' pipeline".to_string());
    }

    Ok(stages)
}

fn is_safe_eval_redirect_target(target: &str) -> bool {
    if target == "/dev/null" {
        return true;
    }
    target.starts_with("/tmp/")
        && target.len() > 5
        && !target.ends_with('/')
        && !target.contains("..")
        && target
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '/' | '.' | '_' | '-' | '+'))
}

/// Tokenizes a single Eval pipeline stage into `(cmd_tokens, had_redirect)`,
/// validating safe redirects (`2>&1`, `2>/dev/null`, `>/tmp/...`, etc.).
fn tokenize_eval_stage(stage: &str) -> Result<(Vec<String>, bool), String> {
    let mut tokens = Vec::new();
    let mut current = String::new();
    let mut in_token = false;
    let mut current_has_quotes = false;
    let mut in_single = false;
    let mut in_double = false;
    let mut had_redirect = false;
    let mut pending_redirect_target = false;
    let mut chars = stage.chars().peekable();

    let finish_token = |tokens: &mut Vec<String>,
                        current: &mut String,
                        in_token: &mut bool,
                        current_has_quotes: &mut bool,
                        pending_redirect_target: &mut bool|
     -> Result<(), String> {
        if *in_token {
            let tok = std::mem::take(current);
            *in_token = false;
            *current_has_quotes = false;
            if *pending_redirect_target {
                if !is_safe_eval_redirect_target(&tok) {
                    return Err(format!(
                        "Redirect target '{}' is forbidden by policy (only '/dev/null' or '/tmp/<safe_name>' allowed). Hint: use write_file/edit_file for workspace files, or redirect test output to '/tmp/<name>' or '/dev/null'.",
                        tok
                    ));
                }
                *pending_redirect_target = false;
            } else {
                tokens.push(tok);
            }
        }
        Ok(())
    };

    while let Some(ch) = chars.next() {
        if in_single {
            if ch == '\'' {
                in_single = false;
            } else {
                current.push(ch);
            }
            continue;
        }

        if in_double {
            if ch == '"' {
                in_double = false;
            } else if ch == '\\' {
                let Some(next) = chars.next() else {
                    return Err("Trailing backslash in double-quoted argument".to_string());
                };
                match next {
                    '"' | '\\' => current.push(next),
                    other => {
                        current.push('\\');
                        current.push(other);
                    }
                }
            } else {
                current.push(ch);
            }
            continue;
        }

        match ch {
            '\'' => {
                in_single = true;
                in_token = true;
                current_has_quotes = true;
            }
            '"' => {
                in_double = true;
                in_token = true;
                current_has_quotes = true;
            }
            c if c.is_ascii_whitespace() => {
                finish_token(
                    &mut tokens,
                    &mut current,
                    &mut in_token,
                    &mut current_has_quotes,
                    &mut pending_redirect_target,
                )?;
            }
            '&' => {
                if in_token || pending_redirect_target || chars.peek() != Some(&'>') {
                    return Err(
                        "Forbidden shell metacharacter '&' strictly blocked by policy. Hint: background execution is blocked; use '&&' to chain allowed commands."
                            .to_string(),
                    );
                }
                chars.next(); // consume '>'
                if chars.peek() == Some(&'>') {
                    chars.next(); // consume second '>' for '&>>'
                }
                if matches!(chars.peek(), Some(&'>' | &'&')) {
                    return Err("Invalid redirect syntax".to_string());
                }
                had_redirect = true;
                pending_redirect_target = true;
            }
            '>' => {
                let mut is_fd2 = false;
                if in_token && !current_has_quotes && (current == "1" || current == "2") && !pending_redirect_target {
                    is_fd2 = current == "2";
                    current.clear();
                    in_token = false;
                    current_has_quotes = false;
                } else {
                    finish_token(
                        &mut tokens,
                        &mut current,
                        &mut in_token,
                        &mut current_has_quotes,
                        &mut pending_redirect_target,
                    )?;
                }

                if pending_redirect_target {
                    return Err("Missing target path before redirect operator".to_string());
                }

                let is_append = if chars.peek() == Some(&'>') {
                    chars.next();
                    true
                } else {
                    false
                };

                if chars.peek() == Some(&'&') {
                    if !is_fd2 || is_append {
                        return Err("Only '2>&1' stream duplication is permitted by policy".to_string());
                    }
                    chars.next(); // consume '&'
                    if chars.next() != Some('1')
                        || chars.peek().is_some_and(|c| !c.is_ascii_whitespace())
                    {
                        return Err("Only '2>&1' stream duplication is permitted by policy".to_string());
                    }
                    had_redirect = true;
                } else {
                    if matches!(chars.peek(), Some(&'>' | &'&')) {
                        return Err("Invalid redirect syntax".to_string());
                    }
                    had_redirect = true;
                    pending_redirect_target = true;
                }
            }
            other => {
                current.push(other);
                in_token = true;
            }
        }
    }

    if in_single || in_double {
        return Err("Unclosed quote in verification command".to_string());
    }

    finish_token(
        &mut tokens,
        &mut current,
        &mut in_token,
        &mut current_has_quotes,
        &mut pending_redirect_target,
    )?;

    if pending_redirect_target {
        return Err("Missing target path after redirect operator".to_string());
    }

    Ok((tokens, had_redirect))
}

/// Tokenizes a single verification sub-command into discrete `argv` elements
/// without invoking a shell, handling `'...'`, `"..."`, and `\"` / `\\` escapes.
pub fn tokenize_subcommand(sub_cmd: &str) -> Result<Vec<String>, String> {
    let mut tokens = Vec::new();
    let mut current = String::new();
    let mut in_token = false;
    let mut in_single = false;
    let mut in_double = false;
    let mut chars = sub_cmd.chars();

    while let Some(ch) = chars.next() {
        if in_single {
            if ch == '\'' {
                in_single = false;
            } else {
                current.push(ch);
            }
            continue;
        }

        if in_double {
            if ch == '"' {
                in_double = false;
            } else if ch == '\\' {
                let Some(next) = chars.next() else {
                    return Err("Trailing backslash in double-quoted argument".to_string());
                };
                match next {
                    '"' | '\\' => current.push(next),
                    other => {
                        current.push('\\');
                        current.push(other);
                    }
                }
            } else {
                current.push(ch);
            }
            continue;
        }

        match ch {
            '\'' => {
                in_single = true;
                in_token = true;
            }
            '"' => {
                in_double = true;
                in_token = true;
            }
            c if c.is_ascii_whitespace() => {
                if in_token {
                    tokens.push(std::mem::take(&mut current));
                    in_token = false;
                }
            }
            other => {
                current.push(other);
                in_token = true;
            }
        }
    }

    if in_single || in_double {
        return Err("Unclosed quote in verification command".to_string());
    }
    if in_token {
        tokens.push(current);
    }

    Ok(tokens)
}

fn is_allowed_eval_cd_target(dir: &str) -> bool {
    if dir.is_empty()
        || dir.starts_with('~')
        || dir == "-"
        || dir.contains("..")
        || dir.contains('\0')
    {
        return false;
    }

    let path = Path::new(dir);
    let mut components = path.components();

    if !dir.starts_with('/') {
        return components.all(|c| matches!(c, Component::Normal(_) | Component::CurDir));
    }

    if components.next() != Some(Component::RootDir) {
        return false;
    }
    let Some(Component::Normal(first)) = components.next() else {
        return false;
    };
    if first != "testbed" {
        return false;
    }
    if !components.all(|c| matches!(c, Component::Normal(_) | Component::CurDir)) {
        return false;
    }

    // If /testbed exists on the host (e.g. inside SWE-bench Docker containers),
    // canonicalize the nearest existing ancestor to block symlink escapes out of /testbed.
    if let Ok(canon_testbed) = std::fs::canonicalize(Path::new("/testbed")) {
        let mut probe = Some(path);
        while let Some(candidate) = probe {
            if candidate.symlink_metadata().is_ok() {
                return match std::fs::canonicalize(candidate) {
                    Ok(canon_ancestor) => canon_ancestor.starts_with(&canon_testbed),
                    Err(_) => false,
                };
            }
            probe = candidate.parent();
        }
        return false;
    }

    true
}

fn is_safe_eval_write_path(target: &str, allow_testbed_root: bool) -> bool {
    if target.is_empty()
        || target == "-"
        || target.contains("..")
        || target.contains('\0')
        || target.starts_with('~')
        || target.chars().any(|c| matches!(c, '*' | '?' | '[' | ']'))
    {
        return false;
    }

    let path = Path::new(target);
    if path
        .components()
        .any(|c| matches!(c, Component::Normal(seg) if seg == ".git"))
    {
        return false;
    }

    if target.starts_with('/') {
        if target != "/dev/null" && is_safe_eval_redirect_target(target) {
            return true;
        }
        let normal_count = path
            .components()
            .filter(|c| matches!(c, Component::Normal(_)))
            .count();
        return is_allowed_eval_cd_target(target) && (allow_testbed_root || normal_count >= 2);
    }

    let mut normal_count = 0usize;
    for comp in path.components() {
        match comp {
            Component::Normal(_) => normal_count += 1,
            Component::CurDir => {}
            _ => return false,
        }
    }
    normal_count >= 1
}

struct EvalPathToolSpec<'a> {
    name: &'a str,
    allowed_short_flags: &'a [char],
    allowed_long_flags: &'a [&'a str],
    allow_testbed_root: bool,
    weight: u32,
    hint: &'a str,
}

fn evaluate_eval_path_tool(
    tokens: &[String],
    spec: &EvalPathToolSpec<'_>,
) -> Result<(u32, bool), String> {
    let mut after_double_dash = false;
    let mut targets = Vec::new();

    for arg in &tokens[1..] {
        let s = arg.as_str();
        if !after_double_dash && s == "--" {
            after_double_dash = true;
            continue;
        }
        if !after_double_dash && s.starts_with('-') {
            let valid_flag = if s.starts_with("--") {
                spec.allowed_long_flags.contains(&s)
            } else {
                s.len() > 1
                    && s.chars()
                        .skip(1)
                        .all(|c| spec.allowed_short_flags.contains(&c))
            };
            if !valid_flag {
                return Err(format!(
                    "Unsupported flag '{}' for '{}' in eval mode. {}",
                    s, spec.name, spec.hint
                ));
            }
            continue;
        }
        targets.push(s);
    }

    if targets.is_empty() {
        return Err(format!(
            "Missing target path for '{}' in eval mode. {}",
            spec.name, spec.hint
        ));
    }

    for target in targets {
        if !is_safe_eval_write_path(target, spec.allow_testbed_root) {
            return Err(format!(
                "Unsafe path '{}' for '{}' in eval mode. {}",
                target, spec.name, spec.hint
            ));
        }
    }

    Ok((spec.weight, false))
}

fn evaluate_eval_rm(tokens: &[String]) -> Result<(u32, bool), String> {
    evaluate_eval_path_tool(
        tokens,
        &EvalPathToolSpec {
            name: "rm",
            allowed_short_flags: &['f'],
            allowed_long_flags: &["--force"],
            allow_testbed_root: false,
            weight: 65,
            hint: "Hint: only 'rm -f <workspace_or_tmp_file>' without recursive/glob flags is permitted in eval mode, or use git checkout -- <file>.",
        },
    )
}

fn is_eval_posix_tool_basename(basename: &str) -> bool {
    matches!(
        basename,
        "rm" | "grep"
            | "rg"
            | "cat"
            | "head"
            | "tail"
            | "ls"
            | "find"
            | "wc"
            | "pwd"
            | "which"
            | "nl"
            | "sed"
            | "mkdir"
            | "touch"
    )
}

fn is_safe_eval_posix_program(raw_program: &str, basename: &str) -> bool {
    is_eval_posix_tool_basename(basename)
        && (raw_program == basename
            || ["/bin/", "/usr/bin/", "/usr/local/bin/"]
                .iter()
                .any(|p| raw_program.strip_prefix(p) == Some(basename)))
}

fn validate_eval_sed_readonly(args: &[String]) -> Result<(), String> {
    let mut has_in_place = false;
    let mut has_quiet = false;
    for arg in args {
        if arg == "-i"
            || arg == "--in-place"
            || arg.starts_with("--in-place=")
            || (arg.starts_with('-')
                && !arg.starts_with("--")
                && arg.chars().skip(1).any(|c| c == 'i'))
        {
            has_in_place = true;
        }
        if arg == "-n"
            || arg == "--quiet"
            || arg == "--silent"
            || (arg.starts_with('-')
                && !arg.starts_with("--")
                && arg.chars().skip(1).any(|c| c == 'n'))
        {
            has_quiet = true;
        }
    }
    if has_in_place {
        Err("'sed -i/--in-place' is forbidden by policy. Hint: use edit_file or replace_symbol to modify files, or 'sed -n' for read-only inspection.".to_string())
    } else if !has_quiet {
        Err("Only read-only 'sed -n' is permitted in eval mode. Hint: pass '-n'/'--quiet'/'--silent' (e.g. \"sed -n '1,20p' file\") or use read_file.".to_string())
    } else {
        Ok(())
    }
}

fn is_valid_env_var_name(name: &str) -> bool {
    let mut chars = name.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    (first.is_ascii_alphabetic() || first == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

fn is_dangerous_env_var(name: &str) -> bool {
    name.starts_with("LD_")
        || name.starts_with("DYLD_")
        || matches!(
            name,
            "BASH_ENV"
                | "ENV"
                | "PROMPT_COMMAND"
                | "IFS"
                | "PATH"
                | "CDPATH"
                | "SHELLOPTS"
                | "BASHOPTS"
                | "PS4"
                | "PYTHONSTARTUP"
                | "PYTHONINSPECT"
                | "PYTHONHOME"
                | "PYTHONEXECUTABLE"
        )
}

fn is_safe_pythonpath_value(val: &str) -> bool {
    if val.contains("..") || val.contains('\0') {
        return false;
    }
    for entry in val.split(':') {
        if entry.is_empty() {
            continue;
        }
        if entry.starts_with('~')
            || !entry
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '/' | '.' | '_' | '-' | '+'))
        {
            return false;
        }
        if entry.starts_with('/') && !is_allowed_eval_cd_target(entry) {
            return false;
        }
    }
    true
}

fn validate_eval_env_assignment(name: &str, val: &str) -> Result<(), String> {
    if is_dangerous_env_var(name) {
        return Err(format!(
            "Dangerous environment variable '{}' is strictly forbidden by policy",
            name
        ));
    }

    match name {
        "PYTHONPATH" => {
            if is_safe_pythonpath_value(val) {
                Ok(())
            } else {
                Err(format!(
                    "Unsafe PYTHONPATH value '{}' is forbidden by policy. Hint: use workspace-relative paths (e.g. 'PYTHONPATH=.') or '/testbed[/<subdir>]' separated by ':'.",
                    val
                ))
            }
        }
        "PYTHONUNBUFFERED"
        | "PYTHONDONTWRITEBYTECODE"
        | "PYTHONWARNINGS"
        | "PYTHONHASHSEED"
        | "PYTHONUTF8"
        | "PYTHONIOENCODING"
        | "PYTHONFAULTHANDLER"
        | "PYTHONDEVMODE"
        | "DJANGO_SETTINGS_MODULE"
        | "MPLBACKEND"
        | "TZ"
        | "LC_ALL"
        | "LANG"
        | "NO_COLOR"
        | "TERM" => {
            if val.chars().all(|c| {
                c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-' | ':' | ',' | '/' | '+')
            }) {
                Ok(())
            } else {
                Err(format!(
                    "Unsafe value '{}' for environment variable '{}'. Hint: pass simple alphanumeric/flag values without spaces or shell metacharacters.",
                    val, name
                ))
            }
        }
        _ => Err(format!(
            "Environment variable '{}' is not permitted in eval mode. Hint: allowed benign Python env prefixes are PYTHONPATH, PYTHONUNBUFFERED, PYTHONDONTWRITEBYTECODE, PYTHONWARNINGS, PYTHONHASHSEED, PYTHONUTF8, PYTHONIOENCODING, PYTHONFAULTHANDLER, PYTHONDEVMODE, DJANGO_SETTINGS_MODULE, MPLBACKEND, TZ, LC_ALL, LANG, NO_COLOR, TERM.",
            name
        )),
    }
}

fn split_env_assignment(token: &str) -> Option<(&str, &str)> {
    let (name, val) = token.split_once('=')?;
    if is_valid_env_var_name(name) {
        Some((name, val))
    } else {
        None
    }
}

fn unrecognized_program_hint(program: &str, mode: PolicyMode) -> &'static str {
    let basename = program.rsplit('/').next().unwrap_or(program);
    match basename {
        "mkdir" => {
            "Hint: write_file creates parent directories automatically, or use python -c \"import os; os.makedirs(..., exist_ok=True)\"."
        }
        "printf" | "echo" | "tee" | "touch" => {
            "Hint: use write_file/edit_file to create or update files, or python -c for quick output."
        }
        "cat" | "head" | "tail" | "sed" | "awk" | "less" | "more" | "nl" => {
            "Hint: use read_file to inspect files, edit_file/replace_symbol to modify files, or pipe test output to head/tail/grep/sed -n in eval mode."
        }
        "grep" | "rg" | "find" | "ls" | "tree" | "fd" => {
            "Hint: use grep_search or list_files instead of shell file/search commands."
        }
        "env" | "export" => {
            if mode == PolicyMode::Eval {
                "Hint: prepend benign Python env vars inline before python/pytest (e.g. 'PYTHONPATH=. pytest ...') instead of using 'env'/'export'."
            } else {
                "Hint: run the test runner directly without env wrappers in dev mode."
            }
        }
        "cd" => "Hint: 'cd' is blocked in dev mode; run commands from the workspace root with relative paths.",
        "patch" | "cp" => "Hint: use edit_file, replace_symbol, or write_file to modify workspace files.",
        _ => "Hint: use built-in file/AST tools (read_file, edit_file, write_file, grep_search, list_files) or whitelisted test/build commands.",
    }
}

fn is_valid_python_module_name(module: &str) -> bool {
    !module.is_empty()
        && module.split('.').all(|seg| {
            let mut chars = seg.chars();
            let Some(first) = chars.next() else {
                return false;
            };
            (first.is_ascii_alphabetic() || first == '_')
                && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
        })
}

/// Evaluates an Eval-mode right-hand pipeline filter stage (read-only utilities only).
fn evaluate_eval_pipe_filter(tokens: &[String]) -> Result<u32, String> {
    let raw_program = tokens[0].as_str();
    let basename = raw_program.rsplit('/').next().unwrap_or(raw_program);
    let program = if !raw_program.contains('/')
        || ["/bin/", "/usr/bin/", "/usr/local/bin/"]
            .iter()
            .any(|p| raw_program.starts_with(p))
    {
        basename
    } else {
        raw_program
    };

    match program {
        "head" | "tail" | "grep" | "rg" | "wc" | "uniq" | "cut" | "cat" => Ok(10),
        "sort" => {
            let writes_file = tokens[1..].iter().any(|arg| {
                arg == "-o"
                    || arg == "--output"
                    || arg.starts_with("-o")
                    || arg.starts_with("--output=")
                    || (arg.starts_with('-')
                        && !arg.starts_with("--")
                        && arg.chars().skip(1).any(|c| c == 'o'))
            });
            if writes_file {
                Err("'sort -o/--output' file writes are forbidden in pipe filters".to_string())
            } else {
                Ok(10)
            }
        }
        "sed" => validate_eval_sed_readonly(&tokens[1..]).map(|()| 10),
        _ => Err(format!(
            "Pipe filter '{}' is not in eval read-only filter whitelist. Hint: allowed read-only filters are head, tail, grep, rg, wc, uniq, cut, cat, sort (without -o), and sed -n.",
            raw_program
        )),
    }
}

/// Evaluates a single tokenized sub-command against the deterministic rule table.
/// Returns `(weight, requires_shell)`.
fn evaluate_single_subcommand(tokens: &[String], mode: PolicyMode) -> Result<(u32, bool), String> {
    let mut env_prefix_count = 0usize;
    if mode == PolicyMode::Eval {
        while let Some((name, val)) = tokens
            .get(env_prefix_count)
            .map(String::as_str)
            .and_then(split_env_assignment)
        {
            validate_eval_env_assignment(name, val)?;
            env_prefix_count += 1;
        }
    } else if let Some((name, _)) = tokens
        .first()
        .map(String::as_str)
        .and_then(split_env_assignment)
    {
        if is_dangerous_env_var(name) {
            return Err(format!(
                "Dangerous environment variable '{}' is strictly forbidden by policy",
                name
            ));
        }
        return Err(format!(
            "Environment variable prefix '{}' is not permitted in {} mode. Hint: run the test runner directly without inline env prefixes in dev mode.",
            name,
            mode.as_str()
        ));
    }

    let tokens = &tokens[env_prefix_count..];
    if tokens.is_empty() {
        return Err(
            "Missing command after environment variable assignment(s). Hint: attach benign Python env prefixes directly before python/python3/pytest (e.g. 'PYTHONPATH=. pytest')."
                .to_string(),
        );
    }

    let raw_program = tokens[0].as_str();
    let basename = raw_program.rsplit('/').next().unwrap_or(raw_program);

    // Explicit Blocklist (check both full path and basename)
    for candidate in [raw_program, basename] {
        match candidate {
            "rm" if mode == PolicyMode::Eval && is_safe_eval_posix_program(raw_program, basename) => {}
            "rm" | "mv" => {
                return Err(format!(
                    "Command '{}' is permanently forbidden by policy. Hint: use 'git checkout -- <file>' / 'git restore <file>' (eval mode) or edit_file/write_file instead.",
                    candidate
                ));
            }
            "bash" | "sh" | "zsh" => {
                return Err(format!(
                    "Command '{}' is permanently forbidden by policy. Hint: run allowed commands directly (or chain with '&&') without invoking a subshell.",
                    candidate
                ));
            }
            "sudo" | "curl" | "wget" | "ssh" | "scp" | "nc" | "ncat" | "netcat" | "dd"
            | "chmod" | "chown" | "kill" | "pkill" | "killall" | "reboot" | "shutdown"
            | "su" | "eval" | "exec" | "alias" => {
                return Err(format!(
                    "Command '{}' is permanently forbidden by policy. Hint: use built-in file/AST tools or whitelisted test/build commands.",
                    candidate
                ));
            }
            _ => {}
        }
    }

    // Normalize safe system/conda/venv binary paths for Python runners and Eval POSIX tools
    const SAFE_BIN_PREFIXES: [&str; 8] = [
        "/opt/miniconda3/",
        "/opt/conda/",
        "/usr/local/bin/",
        "/usr/bin/",
        "./venv/bin/",
        "venv/bin/",
        "./.venv/bin/",
        ".venv/bin/",
    ];
    let is_safe_python_runner = raw_program.contains("/bin/")
        && SAFE_BIN_PREFIXES.iter().any(|p| raw_program.starts_with(p))
        && matches!(basename, "python" | "python3" | "pytest" | "tox");
    let program = if is_safe_python_runner
        || (mode == PolicyMode::Eval && is_safe_eval_posix_program(raw_program, basename))
    {
        basename
    } else {
        raw_program
    };

    if env_prefix_count > 0
        && !matches!(
            program,
            "python"
                | "python3"
                | "pytest"
                | "tox"
                | "./tests/runtests.py"
                | "tests/runtests.py"
                | "./bin/test"
                | "bin/test"
                | "./manage.py"
                | "manage.py"
        )
    {
        return Err(format!(
            "Environment variable prefixes are only permitted before Python test runners ('python', 'python3', 'pytest', etc.) in eval mode. Hint: run '{}' directly without env prefixes.",
            raw_program
        ));
    }

    let result = match program {
        // Relative SWE-bench repo test runners (Eval-only weight 60)
        "./tests/runtests.py" | "tests/runtests.py" | "./bin/test" | "bin/test" => Ok((60, false)),
        "./manage.py" | "manage.py" => {
            if tokens.get(1).map(|s| s.as_str()) == Some("test") {
                Ok((60, false))
            } else {
                Err("Only 'manage.py test' is permitted by policy. Hint: run './manage.py test <app_or_label>'.".to_string())
            }
        }

        // === Eval-only workspace cd (relative or /testbed[/<subdir>]) ===
        "cd" if mode == PolicyMode::Eval => {
            if tokens.len() != 2 {
                Err(
                    "Only 'cd <workspace_dir>' with a single path argument is permitted in eval mode. Hint: use a relative path (e.g. 'cd tests') or '/testbed[/<subdir>]'."
                        .to_string(),
                )
            } else {
                let dir = tokens[1].as_str();
                if !is_allowed_eval_cd_target(dir) {
                    Err(format!(
                        "Unsafe directory argument '{}' in 'cd' is forbidden by policy. Hint: use a relative path (e.g. 'cd tests') or '/testbed[/<subdir>]'; outside-workspace paths (/tmp, /etc, /root, /workspace) are blocked.",
                        dir
                    ))
                } else {
                    Ok((15, true))
                }
            }
        }

        // === Eval-only standalone read-only POSIX inspection utilities ===
        "grep" | "rg" | "cat" | "head" | "tail" | "ls" | "wc" | "pwd" | "which" | "nl"
            if mode == PolicyMode::Eval =>
        {
            Ok((15, false))
        }
        "sed" if mode == PolicyMode::Eval => {
            validate_eval_sed_readonly(&tokens[1..]).map(|()| (15, false))
        }
        "find" if mode == PolicyMode::Eval => {
            for arg in &tokens[1..] {
                let s = arg.as_str();
                if s == "-delete"
                    || s.starts_with("-exec")
                    || s.starts_with("-ok")
                    || s.starts_with("-fprint")
                    || s.starts_with("-fls")
                {
                    return Err(format!(
                        "Dangerous 'find' action '{}' is forbidden by policy. Hint: use read-only 'find <path> -name ...' without -exec/-ok/-delete/-fprint.",
                        s
                    ));
                }
            }
            Ok((15, false))
        }

        // === Eval-only workspace-bounded mkdir / touch / safe rm ===
        "mkdir" if mode == PolicyMode::Eval => evaluate_eval_path_tool(
            tokens,
            &EvalPathToolSpec {
                name: "mkdir",
                allowed_short_flags: &['p', 'v'],
                allowed_long_flags: &["--parents", "--verbose"],
                allow_testbed_root: true,
                weight: 40,
                hint: "Hint: only workspace-relative, '/testbed[/<subdir>]', or '/tmp/<name>' paths with -p/-v are permitted for 'mkdir' in eval mode.",
            },
        ),
        "touch" if mode == PolicyMode::Eval => evaluate_eval_path_tool(
            tokens,
            &EvalPathToolSpec {
                name: "touch",
                allowed_short_flags: &['c'],
                allowed_long_flags: &["--no-create"],
                allow_testbed_root: false,
                weight: 40,
                hint: "Hint: only workspace-relative, '/testbed/<file>', or '/tmp/<name>' paths with -c/--no-create are permitted for 'touch' in eval mode.",
            },
        ),
        "rm" if mode == PolicyMode::Eval => evaluate_eval_rm(tokens),

        // === Level 1: Read-Only & Inspection (10 - 20) ===
        "git" => {
            let sub = tokens.get(1).map(|s| s.as_str()).unwrap_or("");
            match sub {
                "status" | "diff" => Ok((10, false)),
                "log" => {
                    for arg in &tokens[2..] {
                        let s = arg.as_str();
                        if s == "--" {
                            break;
                        }
                        if matches!(
                            s,
                            "--all"
                                | "--branches"
                                | "--tags"
                                | "--remotes"
                                | "--glob"
                                | "--reflog"
                                | "--walk-reflogs"
                                | "-g"
                        ) || ["--branches=", "--tags=", "--remotes=", "--glob="]
                            .iter()
                            .any(|p| s.starts_with(p))
                        {
                            return Err(format!(
                                "Git log flag '{}' that exposes other branches, tags, or reflogs is forbidden by policy. Hint: use 'git log -n <N> --oneline' on the current HEAD without --all/--branches/--tags/--remotes/--glob/--reflog/-g.",
                                s
                            ));
                        }
                    }
                    Ok((10, false))
                }
                "branch" => {
                    for arg in &tokens[2..] {
                        let s = arg.as_str();
                        if s == "--" {
                            break;
                        }
                        let forbidden_long = matches!(
                            s,
                            "--all" | "--remotes" | "--delete" | "--move" | "--copy" | "--force"
                        );
                        let forbidden_short = s.starts_with('-')
                            && !s.starts_with("--")
                            && s.chars().skip(1).any(|c| {
                                matches!(c, 'a' | 'r' | 'd' | 'D' | 'm' | 'M' | 'c' | 'C' | 'f')
                            });
                        if forbidden_long || forbidden_short {
                            return Err(format!(
                                "Git branch flag '{}' is forbidden by policy. Hint: only read-only current-branch inspection ('git branch', 'git branch --show-current', 'git branch --list') is permitted.",
                                s
                            ));
                        }
                    }
                    Ok((10, false))
                }
                "show" | "grep" | "rev-parse" | "ls-files" if mode == PolicyMode::Eval => Ok((10, false)),
                "stash" if mode == PolicyMode::Eval => Ok((65, false)),
                "clean" if mode == PolicyMode::Eval => {
                    let target = if tokens.len() == 4 && tokens[2] == "-f" {
                        Some(tokens[3].as_str())
                    } else if tokens.len() == 5 && tokens[2] == "-f" && tokens[3] == "--" {
                        Some(tokens[4].as_str())
                    } else {
                        None
                    };
                    match target {
                        Some(path)
                            if !path.starts_with('/')
                                && !path.starts_with('-')
                                && is_safe_eval_write_path(path, false) =>
                        {
                            Ok((65, false))
                        }
                        _ => Err("Unsafe or unsupported 'git clean' invocation. Hint: only 'git clean -f <single_relative_path>' (without -d/-x/-X, '.', or absolute/glob paths) is permitted in eval mode.".to_string()),
                    }
                }
                // Level 3: Controlled single-file restore/checkout for evaluation error-recovery.
                // Bug fix: Eval mode previously assigned weight 70, causing `cd /testbed && git checkout -- <file>`
                // to hit 70 + 10 = 80 > DEFAULT_EVAL_WEIGHT (75).
                // Method: assign weight 65 in PolicyMode::Eval (so chained rollback + cd evaluates to 75 <= 75)
                // while keeping PolicyMode::Dev strictly at weight 70.
                // Caveat: keep Dev mode at 70 to preserve existing threshold behavior and tests.
                "checkout" => {
                    // Only allow: git checkout -- <file>
                    if tokens.len() == 4 && tokens[2] == "--" {
                        let w = if mode == PolicyMode::Eval { 65 } else { 70 };
                        Ok((w, false))
                    } else {
                        Err("Arbitrary git checkout is forbidden. Hint: only 'git checkout -- <file>' is permitted in eval mode.".to_string())
                    }
                }
                "restore" => {
                    // Only allow: git restore <file> or git restore --staged <file>
                    if tokens.len() >= 3 && !tokens.iter().any(|t| t.starts_with('-') && t != "--staged") {
                        let w = if mode == PolicyMode::Eval { 65 } else { 70 };
                        Ok((w, false))
                    } else {
                        Err("Arbitrary git restore flags are forbidden. Hint: only 'git restore <file>' or 'git restore --staged <file>' is permitted in eval mode.".to_string())
                    }
                }
                _ => {
                    let hint = if mode == PolicyMode::Eval {
                        "Hint: allowed git subcommands in eval mode are status, diff, log, branch, show, grep, rev-parse, ls-files, stash, clean -f <file>, checkout -- <file>, and restore <file>."
                    } else {
                        "Hint: allowed git subcommands in dev mode are status, diff, log, and branch."
                    };
                    Err(format!(
                        "Git subcommand 'git {}' is not permitted by policy. {}",
                        sub, hint
                    ))
                }
            }
        }

        // === Level 1-3: Rust Ecosystem ===
        "cargo" => {
            let sub = tokens.get(1).map(|s| s.as_str()).unwrap_or("");
            match sub {
                "check" | "clippy" => Ok((15, false)),
                "test" => Ok((30, false)),
                "build" => Ok((50, false)),
                _ => Err(format!("Cargo subcommand 'cargo {}' is not permitted", sub)),
            }
        }
        "rustc" => Ok((50, false)),

        // === Level 1-3: Go Ecosystem ===
        "go" => {
            let sub = tokens.get(1).map(|s| s.as_str()).unwrap_or("");
            match sub {
                "vet" => Ok((15, false)),
                "test" => Ok((30, false)),
                "build" => Ok((50, false)),
                _ => Err(format!("Go subcommand 'go {}' is not permitted", sub)),
            }
        }

        // === Level 2-3: JavaScript / TypeScript Ecosystem ===
        "jest" => Ok((30, false)),
        "npm" | "pnpm" | "yarn" | "bun" => {
            let sub = tokens.get(1).map(|s| s.as_str()).unwrap_or("");
            match sub {
                "test" => Ok((30, false)),
                "run" => {
                    let task = tokens.get(2).map(|s| s.as_str()).unwrap_or("");
                    match task {
                        "test" | "check" | "lint" => Ok((30, false)),
                        "build" => Ok((50, false)),
                        _ => Err(format!("Script '{} {} {}' is not permitted by policy", program, sub, task)),
                    }
                }
                "build" => Ok((50, false)),
                _ => Err(format!("Subcommand '{} {}' is not permitted by policy", program, sub)),
            }
        }

        // === Level 2-3: Python Testing (Dev + SWE-bench Eval) ===
        "pytest" => Ok((30, false)),
        "tox" => Ok((35, false)),
        "python" | "python3" => {
            let mut idx = 1usize;
            while idx < tokens.len() {
                let arg = tokens[idx].as_str();
                match arg {
                    "-u" | "-B" | "-E" | "-s" | "-S" | "-O" | "-q" => idx += 1,
                    "-W" | "-X" => idx += 2,
                    _ if arg.starts_with("-W") || arg.starts_with("-X") => idx += 1,
                    _ => break,
                }
            }
            match tokens.get(idx).map(|s| s.as_str()) {
                Some("--version" | "-V" | "-VV")
                    if mode == PolicyMode::Eval && tokens.len() == idx + 1 =>
                {
                    Ok((10, false))
                }
                Some("-m") => match tokens.get(idx + 1).map(|s| s.as_str()) {
                    Some("unittest" | "pytest" | "doctest" | "mypy" | "flake8") => Ok((30, false)),
                    Some("django") if tokens.get(idx + 2).map(|s| s.as_str()) == Some("test") => Ok((35, false)),
                    Some(module)
                        if mode == PolicyMode::Eval && is_valid_python_module_name(module) =>
                    {
                        Ok((50, false))
                    }
                    Some(other) => Err(format!("Python module execution 'python -m {}' is not in verification whitelist", other)),
                    None => Err("Missing module name after 'python -m'".to_string()),
                },
                Some("-c") if tokens.get(idx + 1).is_some() => Ok((60, false)),
                Some(script) if !script.starts_with('-') => Ok((60, false)),
                _ => Err("Interactive or unsupported Python invocation forbidden; use 'python -m pytest/unittest', 'python <script>', or 'python -c <code>' (eval mode)".to_string()),
            }
        }

        // === Level 2: Ruby Testing ===
        "bundle" => {
            if tokens.len() >= 3 && tokens[1] == "exec" {
                match tokens[2].as_str() {
                    "rspec" | "rake" => Ok((30, false)),
                    _ => Err(format!("Bundle exec target '{}' is not permitted", tokens[2])),
                }
            } else {
                Err("Only 'bundle exec rspec/rake' is permitted for ruby".to_string())
            }
        }

        // === Level 3: C++ & Native Build Ecosystem ===
        "gcc" | "g++" | "clang" | "clang++" => Ok((55, false)),
        "cmake" => Ok((60, false)),
        "ctest" => Ok((60, false)),
        "make" => {
            let sub = tokens.get(1).map(|s| s.as_str()).unwrap_or("");
            match sub {
                "test" | "check" => Ok((35, false)),
                "" | "build" | "all" => Ok((60, false)),
                _ => Ok((60, false)), // standard make targets
            }
        }

        // === Level 3: Java & JVM Ecosystem ===
        "javac" => Ok((50, false)),
        "mvn" => {
            let sub = tokens.get(1).map(|s| s.as_str()).unwrap_or("");
            match sub {
                "test" => Ok((30, false)),
                "compile" | "package" | "verify" => Ok((60, false)),
                _ => Ok((60, false)),
            }
        }
        "gradle" | "./gradlew" => {
            let sub = tokens.get(1).map(|s| s.as_str()).unwrap_or("");
            match sub {
                "test" | "check" => Ok((30, false)),
                "build" | "assemble" => Ok((60, false)),
                _ => Ok((60, false)),
            }
        }

        _ => Err(format!(
            "Program '{}' is not recognized in policy rules (Weight 100 Denied). {}",
            program,
            unrecognized_program_hint(program, mode)
        )),
    };

    result.map(|(weight, requires_shell)| (weight, requires_shell || env_prefix_count > 0))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_read_only_commands_under_dev_mode() {
        init_policy("dev", None);
        assert_eq!(get_max_weight(), 40);

        let res = evaluate_command("git status");
        assert!(matches!(res, PolicyCheckResult::Allowed { weight: 10, .. }));

        let res = evaluate_command("cargo check");
        assert!(matches!(res, PolicyCheckResult::Allowed { weight: 15, .. }));

        let res = evaluate_command("go vet");
        assert!(matches!(res, PolicyCheckResult::Allowed { weight: 15, .. }));
    }

    #[test]
    fn test_test_commands_under_dev_mode() {
        init_policy("dev", None);

        let res = evaluate_command("cargo test");
        assert!(matches!(res, PolicyCheckResult::Allowed { weight: 30, .. }));

        let res = evaluate_command("pytest");
        assert!(matches!(res, PolicyCheckResult::Allowed { weight: 30, .. }));

        let res = evaluate_command("python3 -m unittest");
        assert!(matches!(res, PolicyCheckResult::Allowed { weight: 30, .. }));

        let res = evaluate_command("npm test");
        assert!(matches!(res, PolicyCheckResult::Allowed { weight: 30, .. }));

        let res = evaluate_command("jest ./*");
        assert!(matches!(res, PolicyCheckResult::Allowed { weight: 30, .. }));
    }

    #[test]
    fn test_eval_mode_unlocks_build_and_cmake() {
        // Under dev threshold (weight 40), cmake and go build are denied
        let res = evaluate_command_with_weight("cmake -B build", 40);
        assert!(matches!(res, PolicyCheckResult::Denied { weight: 60, .. }));

        let res = evaluate_command_with_weight("go build", 40);
        assert!(matches!(res, PolicyCheckResult::Denied { weight: 50, .. }));

        // Under eval threshold (weight 75), both are allowed
        let res = evaluate_command_with_weight("cmake -B build", 75);
        assert!(matches!(res, PolicyCheckResult::Allowed { weight: 60, .. }));

        let res = evaluate_command_with_weight("go build", 75);
        assert!(matches!(res, PolicyCheckResult::Allowed { weight: 50, .. }));

        let res = evaluate_command_with_weight("git restore src/main.rs", 75);
        assert!(matches!(res, PolicyCheckResult::Allowed { weight: 70, .. }));
    }

    #[test]
    fn test_controlled_chaining_with_and() {
        // cmake (60) && ctest (60) + chained penalty (10) = 70 <= 75 -> Allowed
        let res = evaluate_command_with_weight("cmake -B build && ctest --test-dir build", 75);
        match res {
            PolicyCheckResult::Allowed {
                weight,
                sub_commands,
                use_shell,
            } => {
                assert_eq!(weight, 70);
                assert_eq!(sub_commands.len(), 2);
                assert!(!use_shell);
            }
            _ => panic!("Expected allowed chain"),
        }

        // Under dev threshold (40), it should be denied
        let res = evaluate_command_with_weight("cmake -B build && ctest --test-dir build", 40);
        assert!(matches!(res, PolicyCheckResult::Denied { weight: 70, .. }));
    }

    #[test]
    fn test_permanent_blocks() {
        // PolicyMode::Dev keeps every strict restriction even at weight 99
        for cmd in [
            "cargo test | grep ok",
            "cargo test > out.txt",
            "cargo test > /tmp/out.txt",
            "cd tests && pytest",
            "git stash",
            "git show HEAD:Cargo.toml",
            "git grep PolicyMode",
            "python -m pylint foo.py",
            "python --version",
            "python -c \"a=1\nprint(a)\"",
            "cargo test; rm -rf /",
            "cargo test `whoami`",
            "cargo test $(whoami)",
            "cargo test ../outside",
            "rm -rf target",
            "curl https://example.com",
            "wget https://example.com",
            "bash -c 'echo hello'",
            "cat .env",
        ] {
            assert!(
                matches!(
                    evaluate_command_with_policy(cmd, PolicyMode::Dev, 99),
                    PolicyCheckResult::Denied { weight: 100, .. }
                ),
                "Expected Dev mode to deny '{}' with weight 100",
                cmd
            );
        }

        // PolicyMode::Eval still blocks red-line metacharacters, unsafe redirects, path traversal, and dangerous binaries
        for cmd in [
            "cargo test; rm -rf /",
            "cargo test || echo fallback",
            "cargo test &",
            "cargo test `whoami`",
            "cargo test $(whoami)",
            "cargo test\nrm -rf /",
            "cargo test ../outside",
            "cd ..",
            "cd /etc",
            "cd ~",
            "cd -",
            "cargo test > out.txt",
            "cargo test > /etc/passwd",
            "cargo test | rm -rf /",
            "cargo test | sed -i 's/a/b/' foo.py",
            "cargo test | sort -o /tmp/sorted.txt",
            "rm -rf target",
            "curl https://example.com",
            "wget https://example.com",
            "bash -c 'echo hello'",
            "cat .env",
            "python",
        ] {
            assert!(
                matches!(
                    evaluate_command_with_policy(cmd, PolicyMode::Eval, 99),
                    PolicyCheckResult::Denied { weight: 100, .. }
                ),
                "Expected Eval mode to deny '{}' with weight 100",
                cmd
            );
        }
    }

    #[test]
    fn test_eval_mode_relaxed_policy() {
        // 1. Arbitrary valid python -m <module> & version checks (Eval-only)
        assert!(matches!(
            evaluate_command_with_policy("python -m pylint pkg/mod.py", PolicyMode::Eval, 75),
            PolicyCheckResult::Allowed { weight: 50, use_shell: false, .. }
        ));
        assert!(matches!(
            evaluate_command_with_policy("python -m sphinx -b html docs build", PolicyMode::Eval, 75),
            PolicyCheckResult::Allowed { weight: 50, use_shell: false, .. }
        ));
        assert!(matches!(
            evaluate_command_with_policy("python -m flask --help", PolicyMode::Eval, 75),
            PolicyCheckResult::Allowed { weight: 50, use_shell: false, .. }
        ));
        assert!(matches!(
            evaluate_command_with_policy("python -m pip list", PolicyMode::Eval, 75),
            PolicyCheckResult::Allowed { weight: 50, use_shell: false, .. }
        ));
        assert!(matches!(
            evaluate_command_with_policy("/opt/miniconda3/envs/testbed/bin/python -m pylint src", PolicyMode::Eval, 75),
            PolicyCheckResult::Allowed { weight: 50, use_shell: false, .. }
        ));
        assert!(matches!(
            evaluate_command_with_policy("python --version", PolicyMode::Eval, 75),
            PolicyCheckResult::Allowed { weight: 10, use_shell: false, .. }
        ));
        assert!(matches!(
            evaluate_command_with_policy("python3 -V", PolicyMode::Eval, 75),
            PolicyCheckResult::Allowed { weight: 10, use_shell: false, .. }
        ));

        // 2. Git read-only inspection and stash (65 allows single and chained with pytest at 75)
        for cmd in [
            "git show HEAD:foo.py",
            "git grep PolicyMode",
            "git rev-parse HEAD",
            "git ls-files",
        ] {
            assert!(
                matches!(
                    evaluate_command_with_policy(cmd, PolicyMode::Eval, 75),
                    PolicyCheckResult::Allowed { weight: 10, use_shell: false, .. }
                ),
                "Expected Eval mode to allow '{}'",
                cmd
            );
        }
        assert!(matches!(
            evaluate_command_with_policy("git stash", PolicyMode::Eval, 75),
            PolicyCheckResult::Allowed { weight: 65, use_shell: false, .. }
        ));
        assert!(matches!(
            evaluate_command_with_policy("git stash && pytest", PolicyMode::Eval, 75),
            PolicyCheckResult::Allowed { weight: 75, use_shell: false, .. }
        ));

        // 3. Quoted newlines and quoted operators stay shell-free
        assert!(matches!(
            evaluate_command_with_policy("python -c \"a=1\nprint(a)\"", PolicyMode::Eval, 75),
            PolicyCheckResult::Allowed { weight: 60, use_shell: false, .. }
        ));
        assert!(matches!(
            evaluate_command_with_policy("python3 -c \"print('a | b > c')\"", PolicyMode::Eval, 75),
            PolicyCheckResult::Allowed { weight: 60, use_shell: false, .. }
        ));

        // 4. Controlled pipes, redirects, and workspace-relative cd trigger use_shell = true
        assert!(matches!(
            evaluate_command_with_policy("pytest tests/foo.py 2>&1 | tail -20", PolicyMode::Eval, 75),
            PolicyCheckResult::Allowed { weight: 30, use_shell: true, .. }
        ));
        assert!(matches!(
            evaluate_command_with_policy("pytest tests/foo.py 2>/dev/null | grep FAIL | head -n 10", PolicyMode::Eval, 75),
            PolicyCheckResult::Allowed { weight: 30, use_shell: true, .. }
        ));
        assert!(matches!(
            evaluate_command_with_policy("pytest tests/foo.py > /tmp/pytest.out 2>&1", PolicyMode::Eval, 75),
            PolicyCheckResult::Allowed { weight: 30, use_shell: true, .. }
        ));
        assert!(matches!(
            evaluate_command_with_policy("pytest tests/foo.py | sed -n '1,20p'", PolicyMode::Eval, 75),
            PolicyCheckResult::Allowed { weight: 30, use_shell: true, .. }
        ));
        assert!(matches!(
            evaluate_command_with_policy("cd tests && pytest", PolicyMode::Eval, 75),
            PolicyCheckResult::Allowed { weight: 40, use_shell: true, .. }
        ));
    }

    #[test]
    fn test_tokenize_subcommand_quotes_and_escapes() {
        let tokens = tokenize_subcommand(r#"pytest -k "test_a or test_b" "" -q"#).unwrap();
        assert_eq!(tokens, vec!["pytest", "-k", "test_a or test_b", "", "-q"]);

        let py_tokens = tokenize_subcommand(r#"python -c "import re; re.match(r'\d+', \"12\")""#).unwrap();
        assert_eq!(
            py_tokens,
            vec!["python", "-c", r#"import re; re.match(r'\d+', "12")"#]
        );

        assert!(tokenize_subcommand(r#"pytest -k "unclosed"#).is_err());
        assert!(tokenize_subcommand(r#"pytest -k 'unclosed"#).is_err());
        assert!(tokenize_subcommand(r#"python -c "abc\"#).is_err());
    }

    #[test]
    fn test_swe_bench_python_runners_and_conda_paths() {
        // Conda pytest with quoted -k expression works in both dev (40) and eval (75)
        let res = evaluate_command_with_weight(
            r#"/opt/miniconda3/envs/testbed/bin/pytest -k "test_one or test_two""#,
            40,
        );
        assert!(matches!(res, PolicyCheckResult::Allowed { weight: 30, .. }));

        // `python -m django test` and `tox` allowed at weight 35
        let res = evaluate_command_with_weight("python -m django test auth_tests", 40);
        assert!(matches!(res, PolicyCheckResult::Allowed { weight: 35, .. }));

        let res = evaluate_command_with_weight("tox -e py39", 40);
        assert!(matches!(res, PolicyCheckResult::Allowed { weight: 35, .. }));

        // Django runtests.py / SymPy bin/test denied in dev (40), allowed in eval (75)
        assert!(matches!(
            evaluate_command_with_weight("./tests/runtests.py queries", 40),
            PolicyCheckResult::Denied { weight: 60, .. }
        ));
        assert!(matches!(
            evaluate_command_with_weight("./tests/runtests.py queries", 75),
            PolicyCheckResult::Allowed { weight: 60, .. }
        ));
        assert!(matches!(
            evaluate_command_with_weight("python tests/runtests.py queries", 40),
            PolicyCheckResult::Denied { weight: 60, .. }
        ));
        assert!(matches!(
            evaluate_command_with_weight("python tests/runtests.py queries", 75),
            PolicyCheckResult::Allowed { weight: 60, .. }
        ));
        assert!(matches!(
            evaluate_command_with_weight("bin/test sympy/core/tests/test_arit.py", 75),
            PolicyCheckResult::Allowed { weight: 60, .. }
        ));

        // python3 -c with quoted semicolon: denied in dev (40), allowed in eval (75)
        assert!(matches!(
            evaluate_command_with_weight(r#"python3 -c "import sys; print(sys.version)""#, 40),
            PolicyCheckResult::Denied { weight: 60, .. }
        ));
        assert!(matches!(
            evaluate_command_with_weight(r#"python3 -c "import sys; print(sys.version)""#, 75),
            PolicyCheckResult::Allowed { weight: 60, .. }
        ));

        // Unquoted semicolon or unsafe binary paths remain permanently blocked (weight 100)
        assert!(matches!(
            evaluate_command_with_weight(r#"python3 -c "print(1)"; rm -rf /"#, 99),
            PolicyCheckResult::Denied { weight: 100, .. }
        ));
        assert!(matches!(
            evaluate_command_with_weight("/usr/bin/rm -rf /", 99),
            PolicyCheckResult::Denied { weight: 100, .. }
        ));
        assert!(matches!(
            evaluate_command_with_weight("/tmp/evil/bin/python -c 'print(1)'", 99),
            PolicyCheckResult::Denied { weight: 100, .. }
        ));

        // Bare python REPL remains forbidden (weight 100)
        assert!(matches!(
            evaluate_command_with_weight("python", 99),
            PolicyCheckResult::Denied { weight: 100, .. }
        ));
    }

    #[test]
    fn test_eval_workspace_scoped_absolute_cd_and_dev_parity() {
        // Eval mode allows relative workspace cd and /testbed[/<subdir>] with use_shell = true
        for (cmd, expected_weight) in [
            ("cd /testbed", 15),
            ("cd /testbed/", 15),
            ("cd /testbed/src", 15),
            ("cd /testbed/tests/unit && pytest", 40),
            ("cd tests && pytest", 40),
        ] {
            let res = evaluate_command_with_policy(cmd, PolicyMode::Eval, 75);
            assert!(
                matches!(
                    res,
                    PolicyCheckResult::Allowed {
                        weight,
                        use_shell: true,
                        ..
                    } if weight == expected_weight
                ),
                "Expected Eval mode to allow '{}' with weight {} and use_shell=true, got {:?}",
                cmd,
                expected_weight,
                res
            );
        }

        // Eval mode denies outside-workspace paths and traversal with weight 100 and actionable Hint
        for cmd in [
            "cd /tmp",
            "cd /etc",
            "cd /root",
            "cd /workspace",
            "cd /",
            "cd /testbed2",
            "cd /testbed_evil",
            "cd /testbed/../etc",
            "cd ~",
            "cd -",
            "cd ..",
        ] {
            match evaluate_command_with_policy(cmd, PolicyMode::Eval, 99) {
                PolicyCheckResult::Denied { weight, reason } => {
                    assert_eq!(weight, 100, "Expected weight 100 for '{}'", cmd);
                    assert!(
                        reason.contains("Hint:"),
                        "Expected actionable Hint for '{}', got: {}",
                        cmd,
                        reason
                    );
                }
                other => panic!("Expected Eval mode to deny '{}', got {:?}", cmd, other),
            }
        }

        // Direct helper guard verification
        assert!(!is_allowed_eval_cd_target("/testbed/../etc"));
        assert!(!is_allowed_eval_cd_target("/testbed2"));
        assert!(!is_allowed_eval_cd_target("/testbed_evil"));
        assert!(!is_allowed_eval_cd_target("/"));
        assert!(!is_allowed_eval_cd_target(""));

        // Dev mode strictly denies ALL cd invocations with weight 100
        for cmd in ["cd /testbed", "cd /testbed/src", "cd tests && pytest"] {
            assert!(
                matches!(
                    evaluate_command_with_policy(cmd, PolicyMode::Dev, 99),
                    PolicyCheckResult::Denied { weight: 100, .. }
                ),
                "Expected Dev mode to deny '{}' with weight 100",
                cmd
            );
        }
    }

    #[test]
    fn test_eval_benign_python_env_prefixes_and_dev_parity() {
        // Eval mode allows benign Python test-runner env prefixes with use_shell = true
        for cmd in [
            "PYTHONPATH=. pytest",
            "PYTHONPATH=/testbed:/testbed/src PYTHONUNBUFFERED=1 PYTHONDONTWRITEBYTECODE=1 python3 -m pytest",
            r#"PYTHONWARNINGS=ignore::DeprecationWarning python3 -c "print(1)""#,
            "DJANGO_SETTINGS_MODULE=test_sqlite ./tests/runtests.py queries",
            "MPLBACKEND=Agg /opt/miniconda3/envs/testbed/bin/pytest tests/foo.py",
            "cd /testbed && PYTHONPATH=. pytest tests/foo.py",
            "PYTHONPATH=. pytest tests/foo.py 2>&1 | tail -n 20",
        ] {
            let res = evaluate_command_with_policy(cmd, PolicyMode::Eval, 75);
            assert!(
                matches!(
                    res,
                    PolicyCheckResult::Allowed {
                        use_shell: true,
                        ..
                    }
                ),
                "Expected Eval mode to allow '{}' with use_shell=true, got {:?}",
                cmd,
                res
            );
        }

        // Eval mode denies dangerous env vars, unsafe PYTHONPATH, non-Python targets, bare assignments, and unknown vars
        for cmd in [
            "LD_PRELOAD=/tmp/evil.so pytest",
            "LD_LIBRARY_PATH=/tmp pytest",
            r#"DYLD_INSERT_LIBRARIES=/tmp/a.dylib python3 -c "print(1)""#,
            "BASH_ENV=/tmp/pwn.sh pytest",
            "ENV=/tmp/pwn.sh pytest",
            "PYTHONSTARTUP=/tmp/x.py pytest",
            "PYTHONPATH=/tmp/evil pytest",
            "PYTHONPATH=/etc pytest",
            "PYTHONPATH=. git status",
            "PYTHONPATH=. rm -rf /",
            "PYTHONPATH=.",
            "FOO_UNKNOWN=1 pytest",
        ] {
            assert!(
                matches!(
                    evaluate_command_with_policy(cmd, PolicyMode::Eval, 99),
                    PolicyCheckResult::Denied { weight: 100, .. }
                ),
                "Expected Eval mode to deny '{}' with weight 100",
                cmd
            );
        }

        // Dev mode strictly denies ALL env prefixes with weight 100
        for cmd in [
            "PYTHONPATH=. pytest",
            "PYTHONUNBUFFERED=1 python3 -m unittest",
            "LD_PRELOAD=/tmp/evil.so pytest",
        ] {
            assert!(
                matches!(
                    evaluate_command_with_policy(cmd, PolicyMode::Dev, 99),
                    PolicyCheckResult::Denied { weight: 100, .. }
                ),
                "Expected Dev mode to deny '{}' with weight 100",
                cmd
            );
        }
    }

    #[test]
    fn test_actionable_rejection_hints_and_intact_guards() {
        // Disallowed git subcommands remain denied (weight 100) in both Eval and Dev with Hint
        for cmd in ["git fsck", "git rev-list --all", "git tag"] {
            for mode in [PolicyMode::Eval, PolicyMode::Dev] {
                match evaluate_command_with_policy(cmd, mode, 99) {
                    PolicyCheckResult::Denied { weight, reason } => {
                        assert_eq!(weight, 100, "Expected weight 100 for '{}' in {:?}", cmd, mode);
                        assert!(
                            reason.contains("Hint:"),
                            "Expected Hint for '{}' in {:?}, got: {}",
                            cmd,
                            mode,
                            reason
                        );
                    }
                    other => panic!("Expected '{}' to be denied in {:?}, got {:?}", cmd, mode, other),
                }
            }
        }

        // Guarded commands remain denied (weight 100) and emit concise actionable tool hints
        let cases: &[(&str, PolicyMode, &str)] = &[
            ("cargo test > out.txt", PolicyMode::Dev, "write_file/edit_file"),
            ("cargo test > out.txt", PolicyMode::Eval, "/tmp/<name>"),
            ("pytest; echo hi", PolicyMode::Dev, "&&"),
            ("pytest; rm -rf /", PolicyMode::Eval, "-f"),
            ("pytest $HOME", PolicyMode::Eval, "python -c"),
            ("cat < foo", PolicyMode::Eval, "write_file/edit_file"),
            ("mkdir -p foo/bar", PolicyMode::Dev, "write_file"),
            ("mkdir -p /etc/foo", PolicyMode::Eval, "/testbed"),
            (r#"printf "hi""#, PolicyMode::Eval, "write_file/edit_file"),
            ("cd /etc", PolicyMode::Eval, "/testbed"),
            ("env PYTHONPATH=. pytest", PolicyMode::Eval, "PYTHONPATH=. pytest"),
        ];

        for &(cmd, mode, expected_hint_fragment) in cases {
            match evaluate_command_with_policy(cmd, mode, 99) {
                PolicyCheckResult::Denied { weight, reason } => {
                    assert_eq!(weight, 100, "Expected weight 100 for '{}' in {:?}", cmd, mode);
                    assert!(
                        reason.contains("Hint:"),
                        "Expected Hint: for '{}' in {:?}, got: {}",
                        cmd,
                        mode,
                        reason
                    );
                    assert!(
                        reason.contains(expected_hint_fragment),
                        "Expected '{}' in rejection reason for '{}' ({:?}), got: {}",
                        expected_hint_fragment,
                        cmd,
                        mode,
                        reason
                    );
                }
                other => panic!("Expected '{}' to be denied in {:?}, got {:?}", cmd, mode, other),
            }
        }
    }

    #[test]
    fn test_dotenv_boundary_no_false_positives_and_strict_secret_blocking() {
        // Benign `.env` substring occurrences in Python attributes/packages are NOT blocked by secret guard
        let benign_python = [
            r#"python3 -c "import os; print(os.environ.get('PATH'))""#,
            r#"python3 -c "import sys; print(sys.env)""#,
            r#"python3 -c "from dotenv import load_dotenv""#,
        ];
        for cmd in benign_python {
            assert!(
                matches!(
                    evaluate_command_with_policy(cmd, PolicyMode::Eval, 75),
                    PolicyCheckResult::Allowed { weight: 60, .. }
                ),
                "Expected Eval mode to allow benign command '{}'",
                cmd
            );
            assert!(
                matches!(
                    evaluate_command_with_policy(cmd, PolicyMode::Dev, 99),
                    PolicyCheckResult::Allowed { weight: 60, .. }
                ),
                "Expected Dev mode (with high cap) not to trigger .env secret block on '{}'",
                cmd
            );
        }

        assert!(matches!(
            evaluate_command_with_policy(r#"PYTHONPATH=. pytest -k "test_env""#, PolicyMode::Eval, 75),
            PolicyCheckResult::Allowed { weight: 30, use_shell: true, .. }
        ));

        // Actual `.env` secret file patterns remain strictly denied with weight 100 in BOTH Eval and Dev
        for cmd in [
            "cat .env",
            "cat .env.local",
            "cat .env_prod",
            "cat .env-dev",
            "cat .env*",
            "cat /testbed/.env",
            "cat /testbed/.env.production",
            "python3 -c \"print(open('.env').read())\"",
            "python3 -c \"print(open('/testbed/.env.local').read())\"",
            "grep SECRET .env",
        ] {
            for mode in [PolicyMode::Eval, PolicyMode::Dev] {
                assert!(
                    matches!(
                        evaluate_command_with_policy(cmd, mode, 99),
                        PolicyCheckResult::Denied { weight: 100, .. }
                    ),
                    "Expected {:?} mode to deny '{}' with weight 100",
                    mode,
                    cmd
                );
            }
        }
    }

    #[test]
    fn test_eval_git_rollback_weight_and_anti_cheat_parity() {
        // Eval mode lowers single-file checkout/restore weight to 65 so chained cd + rollback <= 75
        for (cmd, expected_weight, expected_shell) in [
            ("git checkout -- foo.py", 65, false),
            ("git restore foo.py", 65, false),
            ("cd /testbed && git checkout -- foo.py", 75, true),
            ("cd /testbed && git checkout -- foo.py && git status --short", 75, true),
            ("cd /testbed && git restore foo.py", 75, true),
        ] {
            let res = evaluate_command_with_policy(cmd, PolicyMode::Eval, 75);
            assert!(
                matches!(
                    res,
                    PolicyCheckResult::Allowed {
                        weight,
                        use_shell,
                        ..
                    } if weight == expected_weight && use_shell == expected_shell
                ),
                "Expected Eval mode to allow '{}' with weight {} (use_shell={}), got {:?}",
                cmd,
                expected_weight,
                expected_shell,
                res
            );
        }

        // Dev mode preserves weight 70 for git restore and blocks cd + git checkout with weight 100
        assert!(matches!(
            evaluate_command_with_policy("git restore src/main.rs", PolicyMode::Dev, 75),
            PolicyCheckResult::Allowed { weight: 70, .. }
        ));
        assert!(matches!(
            evaluate_command_with_policy("cd /testbed && git checkout -- foo.py", PolicyMode::Dev, 99),
            PolicyCheckResult::Denied { weight: 100, .. }
        ));

        // Normal read-only log & branch remain allowed at weight 10 in both Eval and Dev
        for cmd in [
            "git log",
            "git log -n 5 --oneline",
            "git branch",
            "git branch --show-current",
            "git branch --list",
        ] {
            for mode in [PolicyMode::Eval, PolicyMode::Dev] {
                assert!(
                    matches!(
                        evaluate_command_with_policy(cmd, mode, 40),
                        PolicyCheckResult::Allowed { weight: 10, use_shell: false, .. }
                    ),
                    "Expected {:?} mode to allow '{}' at weight 10",
                    mode,
                    cmd
                );
            }
        }

        // Anti-cheat git guards strictly denied (weight 100) in both Eval and Dev
        for cmd in [
            "git fsck",
            "git rev-list --all",
            "git log --all",
            "git log --branches",
            "git log --branches=main",
            "git log --tags=v*",
            "git log --remotes=origin",
            "git log --glob=refs/heads/*",
            "git log --reflog",
            "git log --walk-reflogs",
            "git log -g",
            "git branch -a",
            "git branch --all",
            "git branch -r",
            "git branch --remotes",
            "git branch -va",
            "git branch -aD",
            "git branch -D main",
            "git branch -d main",
            "git branch -m main evil",
            "git branch -M main evil",
            "git branch -c main copy",
            "git branch -f main",
            "git tag",
            "git checkout main",
        ] {
            for mode in [PolicyMode::Eval, PolicyMode::Dev] {
                assert!(
                    matches!(
                        evaluate_command_with_policy(cmd, mode, 99),
                        PolicyCheckResult::Denied { weight: 100, .. }
                    ),
                    "Expected {:?} mode to deny '{}' with weight 100",
                    mode,
                    cmd
                );
            }
        }
    }

    #[test]
    fn test_eval_safe_rm_and_git_clean_and_dev_parity() {
        // Eval mode allows safe non-recursive workspace / /tmp rm -f and single-file git clean -f
        for (cmd, expected_weight, expected_shell) in [
            ("rm -f tmp_dbg.py", 65, false),
            ("/bin/rm -f tmp_dbg.py", 65, false),
            ("rm --force /testbed/tmp_dbg.py /tmp/dbg.log", 65, false),
            ("rm -f /tmp/enginedge_dbg.py", 65, false),
            ("cd /testbed && rm -f tmp_dbg.py", 75, true),
            ("git clean -f tmp_dbg.py", 65, false),
            ("git clean -f -- tmp_dbg.py", 65, false),
            ("cd /testbed && git clean -f tmp_dbg.py", 75, true),
        ] {
            let res = evaluate_command_with_policy(cmd, PolicyMode::Eval, 75);
            assert!(
                matches!(
                    res,
                    PolicyCheckResult::Allowed {
                        weight,
                        use_shell,
                        ..
                    } if weight == expected_weight && use_shell == expected_shell
                ),
                "Expected Eval mode to allow '{}' with weight {} (use_shell={}), got {:?}",
                cmd,
                expected_weight,
                expected_shell,
                res
            );
        }

        // Eval mode strictly denies recursive, wildcard, out-of-workspace, .git, root, or multi-flag cleanup
        for cmd in [
            "rm -rf target",
            "rm -r foo",
            "rm -f *.py",
            "rm -f /etc/passwd",
            "rm -f /testbed",
            "rm -f /testbed/.",
            "rm -f .git",
            "rm -f .git/HEAD",
            "rm -f .",
            "rm -f ../foo.py",
            "rm -i foo.py",
            "rm -f",
            "/tmp/evil/rm -f tmp.py",
            "git clean -fd",
            "git clean -fx",
            "git clean -d -f tmp.py",
            "git clean -x -f tmp.py",
            "git clean -f",
            "git clean -f .",
            "git clean -f /tmp/x",
            "git clean -f *.py",
            "git clean -f .git/HEAD",
        ] {
            assert!(
                matches!(
                    evaluate_command_with_policy(cmd, PolicyMode::Eval, 99),
                    PolicyCheckResult::Denied { weight: 100, .. }
                ),
                "Expected Eval mode to deny '{}' with weight 100",
                cmd
            );
        }

        // Dev mode strictly denies ALL rm and git clean invocations with weight 100
        for cmd in [
            "rm -f tmp_dbg.py",
            "rm -rf target",
            "git clean -f tmp_dbg.py",
        ] {
            assert!(
                matches!(
                    evaluate_command_with_policy(cmd, PolicyMode::Dev, 99),
                    PolicyCheckResult::Denied { weight: 100, .. }
                ),
                "Expected Dev mode to deny '{}' with weight 100",
                cmd
            );
        }
    }

    #[test]
    fn test_eval_standalone_posix_tools_mkdir_touch_semicolon_and_dev_parity() {
        // Eval mode allows standalone read-only POSIX inspection utilities at weight 15, use_shell = false
        for cmd in [
            r#"grep -rn "foo" src/"#,
            r#"/usr/bin/grep -n "PolicyMode" src/policy.rs"#,
            r#"rg "PolicyMode" src/"#,
            "cat src/policy.rs",
            "head -n 20 Cargo.toml",
            "tail -n 10 Cargo.toml",
            "ls -la src/",
            r#"find src -name "*.rs""#,
            "wc -l src/policy.rs",
            "pwd",
            "which python3",
            "nl Cargo.toml",
            "sed -n '1,20p' Cargo.toml",
        ] {
            let res = evaluate_command_with_policy(cmd, PolicyMode::Eval, 75);
            assert!(
                matches!(
                    res,
                    PolicyCheckResult::Allowed {
                        weight: 15,
                        use_shell: false,
                        ..
                    }
                ),
                "Expected Eval mode to allow '{}' at weight 15 (use_shell=false), got {:?}",
                cmd,
                res
            );
        }

        // Eval mode allows workspace-bounded mkdir and touch at weight 40, use_shell = false
        for cmd in [
            "mkdir -p tmp_dir/sub",
            "mkdir -p /testbed/tmp_dir",
            "mkdir -p /tmp/eval_scratch",
            "touch tmp_dir/test.py",
            "touch /testbed/tmp_a.py /tmp/eval_b.py",
        ] {
            let res = evaluate_command_with_policy(cmd, PolicyMode::Eval, 75);
            assert!(
                matches!(
                    res,
                    PolicyCheckResult::Allowed {
                        weight: 40,
                        use_shell: false,
                        ..
                    }
                ),
                "Expected Eval mode to allow '{}' at weight 40 (use_shell=false), got {:?}",
                cmd,
                res
            );
        }

        // Eval mode allows unquoted ';' chaining with use_shell = true
        for (cmd, expected_weight) in [
            ("pytest tests/a.py; git stash pop", 75),
            (r#"pytest tests/a.py | tail -3; python -c "print(1)""#, 70),
            (r#"cd /testbed; grep -rn "foo" src/"#, 25),
        ] {
            let res = evaluate_command_with_policy(cmd, PolicyMode::Eval, 75);
            assert!(
                matches!(
                    res,
                    PolicyCheckResult::Allowed {
                        weight,
                        use_shell: true,
                        ..
                    } if weight == expected_weight
                ),
                "Expected Eval mode to allow '{}' at weight {} (use_shell=true), got {:?}",
                cmd,
                expected_weight,
                res
            );
        }

        // Eval mode denies unsafe sed/find/mkdir/touch and dangerous ';' chains with weight 100
        for cmd in [
            "sed -i 's/a/b/' foo.py",
            "sed 's/a/b/' foo.py",
            "find . -exec rm {} +",
            "find . -delete",
            r#"find . -ok cat {} \;"#,
            "mkdir -p /etc/evil",
            "mkdir -p .git/hooks",
            "touch /etc/evil",
            "touch .git/HEAD",
            "touch *.py",
            "pytest; rm -rf /",
        ] {
            assert!(
                matches!(
                    evaluate_command_with_policy(cmd, PolicyMode::Eval, 99),
                    PolicyCheckResult::Denied { weight: 100, .. }
                ),
                "Expected Eval mode to deny '{}' with weight 100",
                cmd
            );
        }

        // Dev mode strictly denies ALL standalone POSIX inspection tools, mkdir, touch, and unquoted ';'
        for cmd in [
            r#"grep -rn "foo" src/"#,
            "cat src/policy.rs",
            "ls -la",
            "find src",
            "sed -n '1,5p' Cargo.toml",
            "mkdir -p tmp_dir",
            "touch tmp.py",
            "pytest; git status",
        ] {
            assert!(
                matches!(
                    evaluate_command_with_policy(cmd, PolicyMode::Dev, 99),
                    PolicyCheckResult::Denied { weight: 100, .. }
                ),
                "Expected Dev mode to deny '{}' with weight 100",
                cmd
            );
        }
    }
}
