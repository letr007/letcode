# LetCode

A small, thoughtfully designed coding agent for the terminal.

[![Test](https://img.shields.io/github/actions/workflow/status/letr007/letcode/test.yml?branch=main&style=flat-square)](https://github.com/letr007/letcode/actions/workflows/test.yml)
[![Changelog](https://img.shields.io/badge/dynamic/regex?url=https%3A%2F%2Fraw.githubusercontent.com%2Fletr007%2Fletcode%2Fmain%2FCHANGELOG.md&search=%5E%23%23%20%5C%5B%28%5B0-9%5D%2B%5C.%5B0-9%5D%2B%5C.%5B0-9%5D%2B%29%5C%5D&replace=%241&flags=m&label=changelog&color=informational&style=flat-square)](https://github.com/letr007/letcode/blob/main/CHANGELOG.md)
[![MIT + NO CLAUDE License (MITNC-1.0)](https://img.shields.io/badge/license-MITNC--1.0-blue?style=flat-square)](https://github.com/letr007/letcode/blob/main/LICENSE)

[中文文档](https://github.com/letr007/letcode/blob/main/README.md) | [GitHub](https://github.com/letr007/letcode)

![LetCode demo](https://raw.githubusercontent.com/letr007/letcode/main/docs/letcode-demo.gif)

Written in Rust, LetCode starts quickly and uses little memory. It offers a CLI, a terminal UI, and a web UI.

## Quick start

### Installation

Installing with npm requires Node.js 18 or later.

```sh
npm install -g @letr/letcode
```

To run LetCode without installing it globally, use `npx @letr/letcode`.

You can also download a prebuilt binary for Linux, macOS, or Windows from [GitHub Releases](https://github.com/letr007/letcode/releases). Extract the archive and put the executable in a directory on your `PATH`.

<details>
<summary>Build from source</summary>

Install Rust, then run this command from the repository root.

```sh
cargo install-local
```

To include the web UI, install Node.js and pnpm, then run these commands instead.

```sh
pnpm --dir web install --frozen-lockfile
pnpm --dir web build
cargo install-local --features embed-web
```

</details>

### First run

From your project directory, run `letcode` to open the terminal UI or `letcode web --open` to open the workspace in your browser.

Follow the prompts to set up your model on first launch. LetCode infers most settings automatically.

In the terminal UI, use `/lang en` for English or `/lang zh-CN` for Simplified Chinese.

<details>
<summary>Configure a model manually</summary>

Create `~/.config/letcode/letcode.toml`. This example uses OpenAI. For other providers, see the [configuration reference](https://github.com/letr007/letcode/blob/main/docs/components/configuration.md).

```toml
#:schema https://raw.githubusercontent.com/letr007/letcode/main/letcode.schema.json

config_version = 1

[providers.openai]
base_url = "https://api.openai.com/v1"
api_key_env = "OPENAI_API_KEY"
model = "gpt-5.5"
protocol = "responses"
```

Set the API key and start LetCode in the same terminal.

```sh
export OPENAI_API_KEY="your-api-key"
letcode
```

</details>

## Documentation

[User guide](https://github.com/letr007/letcode/blob/main/docs/help/en.md) · [Configuration](https://github.com/letr007/letcode/blob/main/docs/components/configuration.md) · [CLI](https://github.com/letr007/letcode/blob/main/docs/components/cli.md) · [Web and mobile](https://github.com/letr007/letcode/blob/main/docs/components/server.md) · [Permissions](https://github.com/letr007/letcode/blob/main/docs/components/permission.md) · [Subagents](https://github.com/letr007/letcode/blob/main/docs/components/subagents.md)

[Skills](https://github.com/letr007/letcode/blob/main/docs/components/skills.md) · [MCP](https://github.com/letr007/letcode/blob/main/docs/components/tools.md#mcp-外部工具扩展) · [ACP](https://github.com/letr007/letcode/blob/main/docs/components/acp.md) · [Technical documentation](https://github.com/letr007/letcode/blob/main/docs/index.md) · [Testing](https://github.com/letr007/letcode/blob/main/docs/test/README.md)

## License

#### [MIT + NO CLAUDE License (MITNC-1.0)](https://github.com/letr007/letcode/blob/main/LICENSE)
