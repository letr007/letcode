<h1 align="center"><picture><source media="(prefers-color-scheme: dark)" srcset="docs/letcode-dark.svg"><img src="docs/letcode-light.svg" alt="LetCode" width="204" height="36"></picture></h1>

<p align="center">
  一个追求小而美的终端编程 Agent。
</p>


<p align="center">
  <a href="https://github.com/letr007/letcode/actions/workflows/test.yml"><img src="https://img.shields.io/github/actions/workflow/status/letr007/letcode/test.yml?branch=main&style=flat-square" alt="Test"></a>
  <a href="CHANGELOG.md"><img src="https://img.shields.io/badge/dynamic/regex?url=https%3A%2F%2Fraw.githubusercontent.com%2Fletr007%2Fletcode%2Fmain%2FCHANGELOG.md&amp;search=%5E%23%23%20%5C%5B%28%5B0-9%5D%2B%5C.%5B0-9%5D%2B%5C.%5B0-9%5D%2B%29%5C%5D&amp;replace=%241&amp;flags=m&amp;label=changelog&amp;color=informational&amp;style=flat-square" alt="Changelog"></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-MITNC--1.0-blue?style=flat-square" alt="MIT + NO CLAUDE License (MITNC-1.0)"></a>
</p>

<p align="center">
  简体中文 | <a href="docs/i18n/README.en.md">English</a> | <a href="docs/i18n/README.zh-TW.md">繁體中文</a> | <a href="docs/i18n/README.ja.md">日本語</a> | <a href="docs/i18n/README.ko.md">한국어</a> | <a href="docs/i18n/README.es.md">Español</a> | <a href="docs/i18n/README.fr.md">Français</a> | <a href="docs/i18n/README.de.md">Deutsch</a> | <a href="docs/i18n/README.pt-BR.md">Português</a> | <a href="docs/i18n/README.ru.md">Русский</a>
</p>

![letcode 演示视频](docs/letcode-demo.gif)

LetCode 使用 Rust 编写，启动快，资源占用低。提供 CLI、TUI 和 Web UI。

## 快速上手

### 安装

**macOS 和 Linux（glibc）**

```sh
curl -fsSL https://letcode.letr7.com/install.sh | sh
```

**Windows（PowerShell，需要 `curl.exe`）**

```powershell
irm https://letcode.letr7.com/install.ps1 | iex
```

**npm（需要 Node.js 18 或更高版本）**

```sh
npm install -g @letr/letcode
```

不想全局安装，可以用 `npx @letr/letcode` 启动。

也可以从 [GitHub Releases](https://github.com/letr007/letcode/releases) 下载 Linux、macOS 或 Windows 预编译包。解压后，将可执行文件放到 `PATH` 中的任一目录。

<details>
<summary>从源码构建</summary>

安装 Rust 工具链后，在仓库根目录执行以下命令。

```sh
cargo install-local
```

如果需要内嵌 Web 界面，先安装 Node.js 和 pnpm，改用以下命令。

```sh
pnpm --dir web install --frozen-lockfile
pnpm --dir web build
cargo install-local --features embed-web
```

</details>

### 首次启动

在项目目录下运行 `letcode` 打开终端界面，或运行 `letcode web --open` 在浏览器中打开工作区。

首次启动时，跟随引导完成基础配置即可。LetCode 会自动推导大部分配置项。

在终端界面中输入 `/lang zh-CN` 可切换到简体中文。

<details>
<summary>手动配置模型</summary>

创建 `~/.config/letcode/letcode.toml`。以下示例使用 OpenAI，其他服务商的设置见[配置参考](docs/components/configuration.md)。

```toml
#:schema https://raw.githubusercontent.com/letr007/letcode/main/letcode.schema.json

config_version = 1

[providers.openai]
base_url = "https://api.openai.com/v1"
api_key_env = "OPENAI_API_KEY"
model = "gpt-5.5"
protocol = "responses"
```

在同一个终端中设置 API 密钥并启动 LetCode。

```sh
export OPENAI_API_KEY="your-api-key"
letcode
```

</details>

## 文档

[使用指南](docs/help/zh-CN.md) · [配置参考](docs/components/configuration.md) · [命令行](docs/components/cli.md) · [Web 与移动端](docs/components/server.md) · [权限](docs/components/permission.md) · [子代理](docs/components/subagents.md)

[Skills](docs/components/skills.md) · [MCP](docs/components/tools.md#mcp-外部工具扩展) · [ACP](docs/components/acp.md) · [技术文档](docs/index.md) · [测试指南](docs/test/README.md)

## 许可协议

#### [MIT + NO CLAUDE License（MITNC-1.0）](LICENSE)
