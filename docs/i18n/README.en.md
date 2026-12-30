<h1 align="center"><picture><source media="(prefers-color-scheme: dark)" srcset="../letcode-dark.svg"><img src="../letcode-light.svg" alt="LetCode" width="204" height="36"></picture></h1>

<p align="center">
  A small, thoughtfully designed coding agent for the terminal.
</p>

<p align="center">
  <a href="https://github.com/letr007/letcode/actions/workflows/test.yml"><img src="https://img.shields.io/github/actions/workflow/status/letr007/letcode/test.yml?branch=main&style=flat-square" alt="Test"></a>
  <a href="../../CHANGELOG.md"><img src="https://img.shields.io/badge/dynamic/regex?url=https%3A%2F%2Fraw.githubusercontent.com%2Fletr007%2Fletcode%2Fmain%2FCHANGELOG.md&amp;search=%5E%23%23%20%5C%5B%28%5B0-9%5D%2B%5C.%5B0-9%5D%2B%5C.%5B0-9%5D%2B%29%5C%5D&amp;replace=%241&amp;flags=m&amp;label=changelog&amp;color=informational&amp;style=flat-square" alt="Changelog"></a>
  <a href="../../LICENSE"><img src="https://img.shields.io/badge/license-MITNC--1.0-blue?style=flat-square" alt="MIT + NO CLAUDE License (MITNC-1.0)"></a>
</p>

<p align="center">
  <a href="../../README.md">简体中文</a> | English | <a href="README.zh-TW.md">繁體中文</a> | <a href="README.ja.md">日本語</a> | <a href="README.ko.md">한국어</a> | <a href="README.es.md">Español</a> | <a href="README.fr.md">Français</a> | <a href="README.de.md">Deutsch</a> | <a href="README.pt-BR.md">Português</a> | <a href="README.ru.md">Русский</a>
</p>

![LetCode demo](../letcode-demo.gif)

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

Create `~/.config/letcode/letcode.toml`. This example uses OpenAI. For other providers, see the [configuration reference](../components/configuration.md).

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

[User guide](../help/en.md) · [Configuration](../components/configuration.md) · [CLI](../components/cli.md) · [Web and mobile](../components/server.md) · [Permissions](../components/permission.md) · [Subagents](../components/subagents.md)

[Skills](../components/skills.md) · [MCP](../components/tools.md#mcp-外部工具扩展) · [ACP](../components/acp.md) · [Technical documentation](../index.md) · [Testing](../test/README.md)

## License

#### [MIT + NO CLAUDE License (MITNC-1.0)](../../LICENSE)
