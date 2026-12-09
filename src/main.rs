/*
 * TASK ID: config_file_support_remove_hardcode_hub_028
 *
 * 1. What was implemented/fixed:
 *    - Removed the hardcoded `DEFAULT_HUB_URL` constant fallback from `main.rs`.
 *    - Implemented `load_local_config()` to discover and parse `.env` or `.enginedge.conf` files starting from the current working directory upwards through parent directories.
 *    - Loaded configuration variables directly into the process environment (`std::env::set_var`) before CLI argument parsing (`Cli::parse()`), ensuring priority resolution via clap's env attributes.
 *    - Updated `hub_url` resolution to strictly depend on CLI flag (`--hub-url`), `DESCARTES_WS_URL`, and `ENGINEDGE_HUB_URL` without falling back to any default cloud endpoint.
 *    - Guarded `Commands::Run` to bail early with an informative diagnostic error if `hub_url` is not configured.
 *    - Guarded `Commands::Bench` to bail early with the same diagnostic error if `hub_url` is missing and `!dry_run`.
 *    - Permitted `Commands::Mcp` to proceed with `CloudBridge::new(None)` in offline / local-only AST mode when no hub URL is specified.
 *
 * 2. Method used:
 *    - Removed `const DEFAULT_HUB_URL`.
 *    - Refactored `load_local_config()` into pure, unit-testable pieces:
 *      `discover_config_file()` (upward directory walk), `parse_env_content()`
 *      (dotenv parsing) and `apply_env_pairs()` (process env application).
 *    - Added early bail checks with `anyhow::bail!` in `Commands::Run` and `Commands::Bench`.
 *
 * 3. Caveats for future development:
 *    - `load_local_config()` terminates search at the first matching configuration file found in the directory hierarchy.
 *    - Environment variables set via local config files do not override explicit command-line flags, which maintain top priority in clap.
 *    - In offline MCP mode (`hub_url.is_none()`), cloud tools will be disabled while local AST inspection tools operate normally.
 *    - Tests for config auto-loading live in `src/tests_env_loading.rs` (included below).
 */

use clap::{Parser, Subcommand};
use tracing::Level;
use tracing_subscriber::FmtSubscriber;
use std::io::stderr;
use std::time::Duration;
use serde_json::json;

mod ast;
mod bridge;
mod protocol;
mod server;
mod tools;
mod security;
pub mod policy;
pub mod bench;
pub mod knowledge;

#[derive(Parser)]
#[command(name = "enginedge")]
#[command(version)]
#[command(about = "EnginEdge - Ultra-fast, native edge agent and MCP server")]
struct Cli {
    #[command(subcommand)]
    command: Option<Commands>,

    /// URL of the Descartes/Dalembert Cloud Bridge
    #[arg(long, env = "DESCARTES_WS_URL", alias = "ENGINEDGE_HUB_URL")]
    hub_url: Option<String>,

    /// Security policy mode: 'dev' (default, max weight 40) or 'eval' (benchmark, max weight 75)
    #[arg(long, env = "ENGINEDGE_MODE", default_value = "dev")]
    mode: String,

    /// Custom max risk weight threshold (0-99). Overrides mode default.
    #[arg(long, env = "ENGINEDGE_MAX_WEIGHT")]
    max_weight: Option<u32>,

    /// Tools preset for MCP server: "full" (all 17 tools), "light" / "plugin" (AST + Cloud + Telemetry, 9 tools), "ast" / "ast-only" (3 tools)
    #[arg(long, env = "ENGINEDGE_TOOLS_PRESET")]
    preset: Option<String>,

    /// Comma-separated list of tools to forcefully include in MCP
    #[arg(long)]
    include: Option<String>,

    /// Comma-separated list of tools to forcefully exclude from MCP
    #[arg(long)]
    exclude: Option<String>,

    /// Enable the knowledge engine
    #[arg(long, env = "ENGINEDGE_ENABLE_KB", default_value_t = false)]
    enable_kb: bool,
}

#[derive(Subcommand)]
enum Commands {
    /// Start the MCP stdio server (default)
    Mcp {
        /// Tools preset: "full", "light" / "plugin", "ast" / "ast-only", "kb"
        #[arg(long)]
        preset: Option<String>,

        /// Comma-separated list of tools to include
        #[arg(long)]
        include: Option<String>,

        /// Comma-separated list of tools to exclude
        #[arg(long)]
        exclude: Option<String>,

        /// Enable the knowledge engine
        #[arg(long, env = "ENGINEDGE_ENABLE_KB", default_value_t = false)]
        enable_kb: bool,
    },
    /// Run headless autonomous coding agent
    Run {
        /// Task prompt / description for autonomous coding
        #[arg(long, short)]
        task: String,

        /// Task identifier sent to Cloud Hub (e.g. 'swe_django__django-11099')
        #[arg(long, default_value = "enginedge_headless_task")]
        task_name: String,

        /// Custom system prompt override
        #[arg(long)]
        system_prompt: Option<String>,

        /// LLM profile name on cloud hub (e.g. 'deepseek', 'openai', 'dify')
        #[arg(long, short = 'p', env = "ENGINEDGE_PROFILE", alias = "ENGINEDGE_LLM_PROFILE")]
        profile: Option<String>,

        /// LLM model name override (e.g. 'deepseek-reasoner', 'gpt-4o-mini')
        #[arg(long, short = 'm', env = "ENGINEDGE_MODEL", alias = "ENGINEDGE_LLM_MODEL")]
        model: Option<String>,

        /// Maximum reasoning turns allowed on cloud hub (default: 50)
        #[arg(long, default_value = "50")]
        max_turns: usize,

        /// Cloud agent workflow mode sent in WebSocket init payload (e.g. 'swe_bench', 'bug_hunter')
        #[arg(long, alias = "agent-mode", env = "ENGINEDGE_WORKFLOW_MODE")]
        workflow_mode: Option<String>,

        /// Comma-separated cloud tools allowlist (use 'none' or '' to mask all cloud tools)
        #[arg(long, env = "ENGINEDGE_CLOUD_TOOLS")]
        cloud_tools: Option<String>,

        /// Explicitly mask all cloud intelligence tools (sends `cloud_tools: []`)
        #[arg(long, default_value_t = false)]
        no_cloud_tools: bool,

        /// Comma-separated tool names to mask on the cloud workflow (e.g. 'ping,echo')
        #[arg(long, env = "ENGINEDGE_DISABLED_TOOLS")]
        disabled_tools: Option<String>,

        /// Optional wall-clock timeout in seconds for headless execution
        #[arg(long, env = "ENGINEDGE_RUN_TIMEOUT")]
        timeout: Option<u64>,
    },
    /// Run automated coding benchmark evaluations against datasets
    Bench {
        /// Path to dataset directory or manifest (JSONL / directory of problem cases). Default: built-in suite.
        #[arg(long, short)]
        dataset: Option<String>,

        /// Comma-separated languages to evaluate (e.g. "rust,go,python,javascript,cpp,java")
        #[arg(long, default_value = "rust,go,python,javascript,cpp,java")]
        langs: String,

        /// Maximum number of tasks to evaluate (sampling limit)
        #[arg(long)]
        limit: Option<usize>,

        /// Output report path (Markdown)
        #[arg(long, short, default_value = "bench_report.md")]
        output: String,

        /// Directory to store per-task execution trace logs
        #[arg(long, default_value = "bench_logs")]
        log_dir: String,

        /// LLM profile name on cloud hub
        #[arg(long, short = 'p', env = "ENGINEDGE_PROFILE")]
        profile: Option<String>,

        /// LLM model name override on cloud hub
        #[arg(long, short = 'm', env = "ENGINEDGE_MODEL")]
        model: Option<String>,

        /// Dry-run mode: verify sandbox setup and test runner without cloud LLM inference
        #[arg(long)]
        dry_run: bool,

        /// Timeout in seconds per task
        #[arg(long, default_value = "180")]
        timeout: u64,

        /// Maximum reasoning turns allowed on cloud hub per benchmark task
        #[arg(long, default_value = "50")]
        max_turns: usize,
    },
}

/// File names probed (in priority order) at each directory level while walking
/// upwards from the current working directory.
const LOCAL_CONFIG_CANDIDATES: [&str; 2] = [".env", ".enginedge.conf"];

/// Walks from `start_dir` upwards through all parent directories and returns the
/// first existing configuration file found (`.env` preferred over `.enginedge.conf`
/// on the same directory level).
///
/// The search terminates at the first match, mirroring `load_local_config()`'s
/// documented behaviour.
fn discover_config_file<P: AsRef<std::path::Path>>(start_dir: P) -> Option<std::path::PathBuf> {
    let mut cur_dir = Some(start_dir.as_ref().to_path_buf());

    while let Some(dir) = cur_dir {
        for name in LOCAL_CONFIG_CANDIDATES.iter() {
            let path = dir.join(name);
            if path.is_file() {
                return Some(path);
            }
        }
        cur_dir = dir.parent().map(|p| p.to_path_buf());
    }

    None
}

/// Parses a dotenv-style configuration payload into ordered key/value pairs.
///
/// Rules:
/// * Blank lines and lines whose first non-whitespace character is `#` are ignored.
/// * `key=value` splits on the **first** `=` so values may themselves contain `=`.
/// * Surrounding whitespace on both key and value is trimmed.
/// * A value wrapped in matching single or double quotes is unwrapped once.
/// * Lines without an `=` separator (or with an empty key) are skipped.
fn parse_env_content(content: &str) -> Vec<(String, String)> {
    let mut pairs = Vec::new();

    for line in content.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        if let Some((k, v)) = trimmed.split_once('=') {
            let key = k.trim();
            if key.is_empty() {
                continue;
            }
            let mut val = v.trim();
            if val.len() >= 2
                && ((val.starts_with('"') && val.ends_with('"'))
                    || (val.starts_with('\'') && val.ends_with('\'')))
            {
                val = &val[1..val.len() - 1];
            }
            pairs.push((key.to_string(), val.to_string()));
        }
    }

    pairs
}

/// Applies parsed `(key, value)` pairs to the process environment via
/// `std::env::set_var` so that clap's `env = "..."` attributes can resolve them.
fn apply_env_pairs(pairs: &[(String, String)]) {
    for (key, val) in pairs {
        std::env::set_var(key, val);
    }
}

/// Discovers and loads the nearest `.env` / `.enginedge.conf` file (walking up the
/// directory tree from the current working directory) into the process environment.
///
/// Must run **before** `Cli::parse()` so that clap's env fallbacks observe the
/// values. Explicit CLI flags still take precedence over these variables.
fn load_local_config() {
    let Ok(cwd) = std::env::current_dir() else {
        return;
    };
    let Some(path) = discover_config_file(&cwd) else {
        return;
    };
    let Ok(content) = std::fs::read_to_string(&path) else {
        return;
    };
    apply_env_pairs(&parse_env_content(&content));
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    load_local_config();
    let cli = Cli::parse();

    // Initialize execution security policy (dev mode default weight 40, eval mode weight 75)
    policy::init_policy(&cli.mode, cli.max_weight);

    let is_headless = matches!(cli.command, Some(Commands::Run { .. }));

    // CRITICAL HYGIENE RULE: Configure tracing to write EXCLUSIVELY to stderr.
    // stdout MUST only contain valid JSON-RPC 2.0 protocol lines in MCP mode.
    let log_level = if is_headless { Level::INFO } else { Level::DEBUG };
    let subscriber = FmtSubscriber::builder()
        .with_max_level(log_level)
        .with_writer(stderr)
        .finish();

    tracing::subscriber::set_global_default(subscriber)
        .expect("setting default subscriber failed");

    let hub_url = cli.hub_url
        .or_else(|| std::env::var("DESCARTES_WS_URL").ok())
        .or_else(|| std::env::var("ENGINEDGE_HUB_URL").ok());

    let bridge = bridge::CloudBridge::new(hub_url.clone());
    bridge.start();

    match cli.command {
        Some(Commands::Mcp { preset, include, exclude, enable_kb }) => {
            let effective_preset = preset.or(cli.preset).unwrap_or_else(|| "full".to_string());
            let effective_include = include.or(cli.include);
            let effective_exclude = exclude.or(cli.exclude);
            let effective_enable_kb = enable_kb || cli.enable_kb;

            tracing::info!(
                "Starting EnginEdge MCP stdio server (preset: {}, include: {:?}, exclude: {:?}, kb: {})...",
                effective_preset,
                effective_include,
                effective_exclude,
                effective_enable_kb
            );
            let tools = tools::get_filtered_mcp_tools(
                Some(&effective_preset),
                effective_include.as_deref(),
                effective_exclude.as_deref(),
                effective_enable_kb,
            );
            server::run_stdio_server(bridge, tools).await?;
        }
        None => {
            let effective_preset = cli.preset.unwrap_or_else(|| "full".to_string());
            tracing::info!(
                "Starting EnginEdge MCP stdio server (default mode, preset: {}, include: {:?}, exclude: {:?}, kb: {})...",
                effective_preset,
                cli.include,
                cli.exclude,
                cli.enable_kb
            );
            let tools = tools::get_filtered_mcp_tools(
                Some(&effective_preset),
                cli.include.as_deref(),
                cli.exclude.as_deref(),
                cli.enable_kb,
            );
            server::run_stdio_server(bridge, tools).await?;
        }
        Some(Commands::Run {
            task,
            task_name,
            system_prompt,
            profile,
            model,
            max_turns,
            workflow_mode,
            cloud_tools,
            no_cloud_tools,
            disabled_tools,
            timeout,
        }) => {
            if hub_url.is_none() {
                anyhow::bail!(
                    "❌ [EnginEdge] Cloud Bridge Hub URL is required for autonomous agent execution.\n\
                    👉 Please specify it via:\n\
                       1) Local config file: .env or .enginedge.conf (ENGINEDGE_HUB_URL=wss://...)\n\
                       2) Environment variable: export ENGINEDGE_HUB_URL=wss://...\n\
                       3) Command line flag: enginedge --hub-url wss://... run"
                );
            }

            if is_isolated_workflow_mode(workflow_mode.as_deref())
                && cli.mode.eq_ignore_ascii_case("dev")
                && cli.max_weight.is_none()
            {
                policy::init_policy("eval", None);
                tracing::info!("Auto-promoted command policy to 'eval' for isolated workflow mode");
            }

            let opts = RunAgentOptions {
                task,
                task_name,
                system_prompt,
                profile,
                model,
                max_turns,
                workflow_mode,
                cloud_tools,
                no_cloud_tools,
                disabled_tools,
                timeout,
            };
            run_headless_agent(bridge, opts).await?;
        }
        Some(Commands::Bench {
            dataset,
            langs,
            limit,
            output,
            log_dir,
            profile,
            model,
            dry_run,
            timeout,
            max_turns,
        }) => {
            if hub_url.is_none() && !dry_run {
                anyhow::bail!(
                    "❌ [EnginEdge] Cloud Bridge Hub URL is required for benchmark execution.\n\
                    👉 Please specify it via:\n\
                       1) Local config file: .env or .enginedge.conf (ENGINEDGE_HUB_URL=wss://...)\n\
                       2) Environment variable: export ENGINEDGE_HUB_URL=wss://...\n\
                       3) Command line flag: enginedge --hub-url wss://... bench"
                );
            }

            let lang_list = langs
                .split(',')
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .collect();

            let options = bench::BenchOptions {
                dataset_path: dataset,
                langs: lang_list,
                limit,
                output_path: output,
                log_dir,
                hub_url,
                profile,
                model,
                dry_run,
                timeout_secs: timeout,
                max_turns,
            };

            bench::run_benchmark(options).await?;
        }
    }

    Ok(())
}

#[derive(Debug, Clone, Default)]
struct RunAgentOptions {
    task: String,
    task_name: String,
    system_prompt: Option<String>,
    profile: Option<String>,
    model: Option<String>,
    max_turns: usize,
    workflow_mode: Option<String>,
    cloud_tools: Option<String>,
    no_cloud_tools: bool,
    disabled_tools: Option<String>,
    timeout: Option<u64>,
}

fn is_isolated_workflow_mode(workflow_mode: Option<&str>) -> bool {
    workflow_mode
        .map(str::trim)
        .is_some_and(|m| m.eq_ignore_ascii_case("swe_bench") || m.eq_ignore_ascii_case("bug_hunter"))
}

fn parse_csv_list(raw: &str) -> Vec<String> {
    raw.split(',')
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect()
}

fn resolve_cloud_tools(no_cloud_tools: bool, cloud_tools: Option<&str>) -> Option<Vec<String>> {
    if no_cloud_tools {
        return Some(Vec::new());
    }
    let raw = cloud_tools?;
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("none") {
        Some(Vec::new())
    } else {
        Some(parse_csv_list(trimmed))
    }
}

/// Builds the WebSocket `"init"` JSON payload for headless execution, cleanly
/// handling isolated SWE-bench workflow modes, cloud-tool masking, and KB hints.
fn build_run_init_payload(
    opts: &RunAgentOptions,
    kb_summaries: &knowledge::KbSummaries,
) -> serde_json::Value {
    let resolved_cloud_tools =
        resolve_cloud_tools(opts.no_cloud_tools, opts.cloud_tools.as_deref());
    let cloud_tools_disabled = matches!(&resolved_cloud_tools, Some(list) if list.is_empty());
    let isolated_workflow = is_isolated_workflow_mode(opts.workflow_mode.as_deref());

    let mut default_system_prompt = if isolated_workflow || cloud_tools_disabled {
        "You are EnginEdge Autonomous Agent, a disciplined edge software engineering assistant working in an isolated workspace. \
        You have local workspace tools (list_files, read_file, grep_search, get_outline, read_symbol, replace_symbol, manage_imports, edit_file, write_file, append_file, run_verification). \
        External cloud intelligence and web search tools are disabled in this isolated environment. \
        Prefer 'edit_file' for targeted partial edits and always pass qualified paths like ClassName.method_name to 'replace_symbol'. \
        Inspect the repository thoroughly, trace root causes carefully, verify reproduction and fixes with 'run_verification', and keep patches minimal and accurate.".to_string()
    } else {
        "You are EnginEdge Autonomous Agent, an ultra-fast edge coding assistant. \
        You have local workspace tools (list_files, read_file, grep_search, edit_file, write_file, append_file, run_verification, get_outline, read_symbol, replace_symbol) \
        and cloud intelligence tools (github_repo_survey, github_code_search, doc_fetcher, spec_inspector, knowledge_store). \
        Inspect the codebase, think step-by-step, make necessary edits (preferring 'edit_file' for targeted edits or qualified ClassName.method_name with 'replace_symbol'), verify your work using tests or builds, and report final results. \
        For long implementations or files (>3KB), avoid single-call giant writes that risk token truncation; write the initial skeleton and split implementation chunks using 'append_file' or replace symbols iteratively with 'replace_symbol'.".to_string()
    };

    let mut kb_enabled = false;
    if kb_summaries.active_summary.is_some() || kb_summaries.grave_summary.is_some() {
        kb_enabled = true;
        default_system_prompt.push_str("\n\nPROJECT KNOWLEDGE BASE:\n");
        if let Some(active) = &kb_summaries.active_summary {
            default_system_prompt.push_str(&format!("\nActive Knowledge:\n{}\n", active));
        }
        if let Some(grave) = &kb_summaries.grave_summary {
            default_system_prompt.push_str(&format!("\nGraveyard (Anti-patterns):\n{}\n", grave));
        }
    }

    let task_name = if opts.task_name.trim().is_empty() {
        "enginedge_headless_task"
    } else {
        opts.task_name.trim()
    };

    let mut init_payload = json!({
        "type": "init",
        "task_name": task_name,
        "prompt": opts.task,
        "system_prompt": opts.system_prompt.clone().unwrap_or(default_system_prompt),
        "llm_profile": opts.profile.clone().unwrap_or_else(|| "default".to_string()),
        "tools": tools::all_local_tool_schemas(kb_enabled),
        "max_turns": opts.max_turns,
    });

    if let Some(m) = &opts.model {
        init_payload["model"] = json!(m);
    }
    if let Some(wf) = opts.workflow_mode.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        init_payload["mode"] = json!(wf);
    }
    if let Some(ct) = resolved_cloud_tools {
        init_payload["cloud_tools"] = json!(ct);
    }
    if let Some(dt_raw) = &opts.disabled_tools {
        let disabled = parse_csv_list(dt_raw);
        if !disabled.is_empty() {
            init_payload["disabled_tools"] = json!(disabled);
        }
    }

    init_payload
}

async fn await_agent_completion(
    event_rx: &mut tokio::sync::broadcast::Receiver<bridge::BridgeEvent>,
) -> anyhow::Result<()> {
    while let Ok(event) = event_rx.recv().await {
        match event {
            bridge::BridgeEvent::StreamEvent { event, data } => {
                match event.as_str() {
                    "thought" => {
                        let text = data.as_str().unwrap_or("");
                        eprintln!("💭 [Thought] {}", text);
                    }
                    "phase_change" => {
                        eprintln!("🔄 [Phase] {}", data);
                    }
                    "tool_call_start" => {
                        eprintln!("🛠️ [Tool Call] {}", data);
                    }
                    "tool_call_end" => {
                        eprintln!("✔️ [Tool Result] {}", data);
                    }
                    _ => {
                        eprintln!("ℹ️ [Event] {} : {}", event, data);
                    }
                }
            }
            bridge::BridgeEvent::Finished { result, status } => {
                eprintln!("\n🏁 [EnginEdge] Task completed with status: {}", status);
                if let Some(res_str) = result.as_str() {
                    println!("{}", res_str);
                } else {
                    println!("{}", serde_json::to_string_pretty(&result)?);
                }
                return Ok(());
            }
            bridge::BridgeEvent::Error { message } => {
                eprintln!("\n❌ [EnginEdge] Cloud Agent error: {}", message);
                anyhow::bail!("Agent execution failed: {}", message);
            }
        }
    }

    Ok(())
}

async fn run_headless_agent(
    bridge: bridge::CloudBridge,
    opts: RunAgentOptions,
) -> anyhow::Result<()> {
    eprintln!("🚀 [EnginEdge] Initializing headless autonomous agent...");
    eprintln!("📡 [EnginEdge] Connecting to Cloud Bridge at Railway...");

    if !bridge.wait_for_connection(Duration::from_secs(15)).await {
        anyhow::bail!("Failed to connect to Cloud Bridge within 15 seconds. Please verify network or hub status.");
    }
    eprintln!("✅ [EnginEdge] Connected to Cloud Bridge!");
    eprintln!(
        "🎯 [EnginEdge] Target Route -> Profile: [{}], Model: [{}], Workflow: [{}], Policy: [{}]",
        opts.profile.as_deref().unwrap_or("default"),
        opts.model.as_deref().unwrap_or("profile-default"),
        opts.workflow_mode.as_deref().unwrap_or("default"),
        policy::get_current_mode().as_str()
    );

    let kb_summaries = knowledge::get_kb_summaries();
    let init_payload = build_run_init_payload(&opts, &kb_summaries);

    let mut event_rx = bridge.subscribe_events();
    bridge.send_raw(init_payload.to_string()).await
        .map_err(|e| anyhow::anyhow!("Failed to send init payload: {}", e))?;

    eprintln!("✨ [EnginEdge] Task dispatched. Awaiting agent execution events...\n");

    match opts.timeout.filter(|&t| t > 0) {
        Some(secs) => {
            tokio::time::timeout(
                Duration::from_secs(secs),
                await_agent_completion(&mut event_rx),
            )
            .await
            .map_err(|_| anyhow::anyhow!("Headless agent timed out after {} seconds", secs))??;
        }
        None => {
            await_agent_completion(&mut event_rx).await?;
        }
    }

    Ok(())
}

#[cfg(test)]
mod swe_run_tests {
    use super::*;

    #[test]
    fn test_build_run_init_payload_legacy_defaults() {
        let opts = RunAgentOptions {
            task: "Fix bug".to_string(),
            task_name: "enginedge_headless_task".to_string(),
            max_turns: 50,
            ..Default::default()
        };
        let kb = knowledge::KbSummaries {
            active_summary: None,
            grave_summary: None,
        };
        let payload = build_run_init_payload(&opts, &kb);

        assert_eq!(payload["type"], "init");
        assert_eq!(payload["task_name"], "enginedge_headless_task");
        assert!(payload.get("mode").is_none());
        assert!(payload.get("cloud_tools").is_none());
        assert!(payload.get("disabled_tools").is_none());
        let sys = payload["system_prompt"].as_str().unwrap();
        assert!(sys.contains("github_code_search"));
        assert!(sys.contains("github_repo_survey"));
    }

    #[test]
    fn test_build_run_init_payload_swe_bench_isolation() {
        let opts = RunAgentOptions {
            task: "Fix queryset regression".to_string(),
            task_name: "swe_django__django-11099".to_string(),
            profile: Some("deepseek".to_string()),
            model: Some("deepseek-chat".to_string()),
            max_turns: 25,
            workflow_mode: Some("swe_bench".to_string()),
            no_cloud_tools: true,
            disabled_tools: Some("ping, echo".to_string()),
            ..Default::default()
        };
        let kb = knowledge::KbSummaries {
            active_summary: None,
            grave_summary: None,
        };
        let payload = build_run_init_payload(&opts, &kb);

        assert_eq!(payload["task_name"], "swe_django__django-11099");
        assert_eq!(payload["mode"], "swe_bench");
        assert_eq!(payload["cloud_tools"], json!([]));
        assert_eq!(payload["disabled_tools"], json!(["ping", "echo"]));
        assert_eq!(payload["model"], "deepseek-chat");
        assert_eq!(payload["llm_profile"], "deepseek");

        let sys = payload["system_prompt"].as_str().unwrap();
        assert!(!sys.contains("github_code_search"));
        assert!(!sys.contains("github_repo_survey"));
        assert!(sys.contains("manage_imports"));
        assert!(sys.contains("run_verification"));

        // `--cloud-tools none` and `--cloud-tools ""` also map to empty array `[]`
        let none_opts = RunAgentOptions {
            task: "t".to_string(),
            cloud_tools: Some("none".to_string()),
            max_turns: 10,
            ..Default::default()
        };
        let none_payload = build_run_init_payload(&none_opts, &kb);
        assert_eq!(none_payload["cloud_tools"], json!([]));
        assert!(!none_payload["system_prompt"]
            .as_str()
            .unwrap()
            .contains("github_code_search"));
    }
}

// Unit tests for automatic `.env` / `.enginedge.conf` configuration loading.
include!("tests_env_loading.rs");
