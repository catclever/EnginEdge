# EnginEdge

[![Rust](https://img.shields.io/badge/Language-Rust-orange.svg)](https://www.rust-lang.org/)
[![License](https://img.shields.io/badge/License-MIT-blue.svg)](LICENSE)
[![Benchmark](https://img.shields.io/badge/Aider%20Polyglot-94.22%25%20Pass%401-brightgreen.svg)](BENCHMARKS.md)

**Ultra-fast, native edge agent and Model Context Protocol (MCP) server for the Descartes & Dalembert ecosystem.**

- ⚡ **Native Performance**: Written in pure Rust for sub-millisecond execution and minimal memory footprint.
- 🌳 **Tree-sitter AST Engine**: AST-level code navigation, symbol inspection, and precision code replacement without line-number drift.
- 🔌 **Standard Model Context Protocol (MCP)**: Native stdio JSON-RPC server ready for Cursor, Claude Desktop, Antigravity, and Zed.
- 🌐 **Distributed Descartes Bridge**: Connects seamlessly over WebSocket to [Descartes Produit](https://github.com/catclever/descartes-produit) and [Dalembert](https://github.com/catclever/Dalembert).

---

## 🏆 Benchmark & Model Evaluations

EnginEdge serves as a high-precision execution harness that dramatically enhances foundation model performance on real-world coding benchmarks. By substituting fragile diff application with syntax-aware Tree-sitter AST symbol replacements, providing dual-layer sandbox execution, and enforcing adaptive dynamic leasing, models achieve substantial accuracy leaps.

### 📊 Comparative Leaderboard: Aider Polyglot (Full 225 Tasks)

| Model | Agent Harness | Polyglot Pass@1 | Official Baseline | Net Improvement | Evaluation Date | Detailed Report |
| :--- | :--- | :---: | :---: | :---: | :---: | :---: |
| **DeepSeek-V4.1-Flash** | **EnginEdge Edge Agent** | **94.22%** (212/225) | 71.60% (161/225) | **🟢 +22.62%** | 2026-11-04 | [BENCHMARKS.md](BENCHMARKS.md#benchmark-01-deepseek-v41-flash-full-225-task-evaluation) |
| **Tencent Hunyuan Hy4** | **EnginEdge Edge Agent** | **90.67%** (204/225)* | 71.60% (161/225) | **🟢 +19.07%** | 2026-11-06 | [BENCHMARKS.md](BENCHMARKS.md#benchmark-02-tencent-hunyuan-hy4-full-225-task-evaluation) |

> 📌 **Full Benchmark Details & Transparent Failure Post-Mortems**:
> *\*Note on Hy4: Raw score reflects 204/225 passes; includes 3 tasks impacted by upstream API rate limits (HTTP 429) and transient connection drops (net algorithmic pass rate: 207/225 = 92.00%).*
> For complete per-language scorecards (C++, Go, Python, Rust, Java, JavaScript), runtime telemetry, AST tool utilization, and transparent failure analyses, see [**BENCHMARKS.md**](BENCHMARKS.md).

#### 🧭 Engineering Model Selection Guide (选型建议)

- **前端全栈与 Web 生态 (JS/TS)**：**首选 Tencent Hunyuan Hy4**（JavaScript 通过率 83.7% vs 79.6%，对 Jest 测试框架与现代前端动态语言特性适应度更高）。
- **底层并发系统 / 复杂生命周期 / 强类型硬核攻坚 (Rust/Go)**：**首选 DeepSeek-V4.1-Flash**（Go 100%、Rust 96.7%，单步逻辑推导扎实，有效规避复杂状态机与依赖环多轮试错打满步数）。

---

## 🚀 Quick Start

### Build from Source

```bash
cargo build --release
```

### Run Benchmark Suite

```bash
# Evaluate polyglot benchmark tasks locally with full sandbox isolation
./target/release/enginedge bench -d datasets/polyglot_225_full.jsonl -o target/polyglot_report.md
```

### MCP Server Integration

Add EnginEdge to your MCP client configuration (e.g., Cursor, Claude Desktop, Antigravity):

```json
{
  "mcpServers": {
    "enginedge": {
      "command": "/path/to/enginedge",
      "args": ["mcp"]
    }
  }
}
```
