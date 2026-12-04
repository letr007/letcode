# LetCode

letcode is a terminal coding Agent written in Rust. Powered by Ratatui, it offers an interactive terminal user interface (TUI), a line-based REPL CLI, automated single-shot batch processing, a built-in standard Agent Client Protocol (ACP) server, and an HTTP/SSE server with an embedded Web/PWA interface.

[![Test](https://img.shields.io/github/actions/workflow/status/letr007/letcode/test.yml?branch=main&style=flat-square)](https://github.com/letr007/letcode/actions/workflows/test.yml)
[![Changelog](https://img.shields.io/badge/dynamic/regex?url=https%3A%2F%2Fraw.githubusercontent.com%2Fletr007%2Fletcode%2Fmain%2FCHANGELOG.md&search=%5E%23%23%20%5C%5B%28%5B0-9%5D%2B%5C.%5B0-9%5D%2B%5C.%5B0-9%5D%2B%29%5C%5D&replace=%241&flags=m&label=changelog&color=informational&style=flat-square)](https://github.com/letr007/letcode/blob/main/CHANGELOG.md)
[![MIT License | Apache-2.0 License](https://img.shields.io/badge/license-MIT%20%7C%20Apache--2.0-blue?style=flat-square)](https://github.com/letr007/letcode/blob/main/LICENSE-MIT)

[中文文档](https://github.com/letr007/letcode/blob/main/README.zh-CN.md) | [GitHub](https://github.com/letr007/letcode)

![letcode demo](https://raw.githubusercontent.com/letr007/letcode/main/docs/letcode-demo.gif)

## Key Features

- **Multi-Expert Collaboration**: Six built-in subagents (`explorer`, `fixer`, `oracle`, `designer`, `librarian`, `general`) coordinated by a concurrent pool with path-based locking. The default `expert` mode keeps delegation with the parent; opt-in `swarm` mode adds recursive delegation and same-tree session messaging with shared tree limits. See [Subagents](https://github.com/letr007/letcode/blob/main/docs/components/subagents.md).
- **Terminal-Native Rich Rendering**: Streams Markdown, renders LaTeX math formulas, and draws Mermaid vector diagrams (flowcharts, sequence diagrams, state diagrams) natively in the terminal grid.
- **Embedded Web/PWA & Remote Service**: Launch `letcode web` or `letcode serve` to expose an HTTP/SSE API with an embedded SolidJS Web/PWA frontend. Supports concurrent multi-session management, 60-second single-use QR code pairing, parent/subagent approval handoff, online configuration editing, and VAPID Web Push notifications. See [Server / Web](https://github.com/letr007/letcode/blob/main/docs/components/server.md).
- **Native Multi-Protocol Support**: Full native support for OpenAI Responses, Chat Completions, and Anthropic Messages protocols, including full-duplex WebSocket streaming for Responses.
- **Layered Security & Permission Model**: Four operational modes (`safe`, `default`, `auto`, `yolo`) with session-scoped grant tables and parameter fingerprinting.
- **Intelligent Compaction & Long-Term Memory**: Three-tier incremental history compaction via the internal `historian` expert, paired with a workspace-scoped SQLite store for long-term project memory.
- **Extensible Ecosystem**: Supports local stdio and remote HTTP Model Context Protocol (MCP) tool servers, alongside a native ACP server for seamless integration with modern editors like Zed.

## Quick Start

### 1. Installation

Requires Node.js 18+. Pre-built native binaries are distributed for macOS (Intel and Apple Silicon), Linux x86-64/ARM64 (glibc), and Windows x86-64/ARM64.

```sh
npm install -g @letr/letcode
```

Run without a global install:

```sh
npx @letr/letcode
```

Pre-built archives are also available on [GitHub Releases](https://github.com/letr007/letcode/releases), or build from source with Cargo (`cargo install --path .`).

### 2. Configuration

letcode loads its configuration from `~/.config/letcode/letcode.toml`. Create this file with minimal settings:

```toml
#:schema https://raw.githubusercontent.com/letr007/letcode/main/letcode.schema.json

active_provider = "openai"

[providers.openai]
protocol = "responses"
default_model = "gpt-5.5"

[providers.openai.auth]
type = "bearer"
credential_env = "OPENAI_API_KEY"

[providers.openai.endpoints]
base_url = "https://api.openai.com/v1"

[providers.openai.models."gpt-5.5"]
display = "GPT-5.5"
```

Export your API key in your shell:

```sh
export OPENAI_API_KEY="your-api-key"
```

For advanced settings (multi-provider routing, subagent modes, timeouts, retries, MCP services, and environment disguises), see the [Configuration Reference Manual](https://github.com/letr007/letcode/blob/main/docs/components/configuration.md).

### 3. Run

Launch the default terminal interface in any project directory:

```sh
letcode
```

The TUI supports English (`en`) and Simplified Chinese (`zh-CN`). Switch languages with `/language zh-CN` or `/language en`.

## Common Commands

| Use Case | Command Example | Description |
| --- | --- | --- |
| **Interactive TUI** | `letcode` or `letcode --tui` | Launch the full-featured terminal interface (default) |
| **Line REPL** | `letcode --cli` or `letcode repl` | Launch the lightweight line-based CLI |
| **Batch Processing** | `letcode -p "review git diff" --json` | Single-shot prompt execution with streaming JSON output |
| **Resume Session** | `letcode resume <session-id>` | Restore conversation context and open the TUI |
| **ACP Server** | `letcode acp` | Start the stdio protocol server for Zed and other editors |
| **Web / PWA UI** | `letcode web --open` | Start the HTTP/SSE server with the embedded Web/PWA frontend and QR pairing |
| **HTTP / SSE API** | `letcode serve` | Start the headless HTTP/SSE server for scripts and custom clients |
| **Validate Config** | `letcode config validate` | Validate `letcode.toml` syntax and model parameters |
| **Check & Update** | `letcode update check`<br/>`letcode update` | Check GitHub releases and perform an in-place atomic update |

For detailed command-line options, see the [CLI & Batch Processing Guide](https://github.com/letr007/letcode/blob/main/docs/components/cli.md).

## Technical Documentation

Comprehensive architectural and component documentation is available in the [Technical Documentation Index](https://github.com/letr007/letcode/blob/main/docs/index.md).

## External Dependencies

Some built-in tools invoke external programs when available on `PATH`:

| Program | Used by | Requirement |
| --- | --- | --- |
| [`git`](https://git-scm.com/) | `git` tool and TUI branch indicator | Recommended; only the Git tool and branch indicator are affected when missing |
| [`rg`](https://github.com/BurntSushi/ripgrep) | `search__rg` fast text search | Recommended; search tools are unavailable when missing |
| [`ast-grep`](https://ast-grep.github.io/) | `code__ast_search` and `code__ast_replace_preview` AST analysis | Optional; only AST tools are unavailable when missing |

## License

Dual-licensed under MIT and Apache-2.0:

- MIT License: [LICENSE-MIT](https://github.com/letr007/letcode/blob/main/LICENSE-MIT)
- Apache License 2.0: [LICENSE-APACHE](https://github.com/letr007/letcode/blob/main/LICENSE-APACHE)
