<h1 align="center"><picture><source media="(prefers-color-scheme: dark)" srcset="../letcode-dark.svg"><img src="../letcode-light.svg" alt="LetCode" width="204" height="36"></picture></h1>

<p align="center">
  一個追求小而美的終端機程式設計 Agent。
</p>

<p align="center">
  <a href="https://github.com/letr007/letcode/actions/workflows/test.yml"><img src="https://img.shields.io/github/actions/workflow/status/letr007/letcode/test.yml?branch=main&style=flat-square" alt="Test"></a>
  <a href="../../CHANGELOG.md"><img src="https://img.shields.io/badge/dynamic/regex?url=https%3A%2F%2Fraw.githubusercontent.com%2Fletr007%2Fletcode%2Fmain%2FCHANGELOG.md&amp;search=%5E%23%23%20%5C%5B%28%5B0-9%5D%2B%5C.%5B0-9%5D%2B%5C.%5B0-9%5D%2B%29%5C%5D&amp;replace=%241&amp;flags=m&amp;label=changelog&amp;color=informational&amp;style=flat-square" alt="Changelog"></a>
  <a href="../../LICENSE"><img src="https://img.shields.io/badge/license-MITNC--1.0-blue?style=flat-square" alt="MIT + NO CLAUDE License (MITNC-1.0)"></a>
</p>

<p align="center">
  <a href="../../README.md">简体中文</a> | <a href="README.en.md">English</a> | 繁體中文 | <a href="README.ja.md">日本語</a> | <a href="README.ko.md">한국어</a> | <a href="README.es.md">Español</a> | <a href="README.fr.md">Français</a> | <a href="README.de.md">Deutsch</a> | <a href="README.pt-BR.md">Português</a> | <a href="README.ru.md">Русский</a>
</p>

![LetCode 示範影片](../letcode-demo.gif)

LetCode 以 Rust 撰寫，啟動快，資源用量低。提供 CLI、TUI 和 Web UI。

## 快速上手

### 安裝

使用 npm 安裝需要 Node.js 18 或更新版本。

```sh
npm install -g @letr/letcode
```

若不想全域安裝，可以用 `npx @letr/letcode` 啟動。

也可以從 [GitHub Releases](https://github.com/letr007/letcode/releases) 下載 Linux、macOS 或 Windows 的預先編譯版本。解壓縮後，將執行檔放到 `PATH` 中的任一目錄。

<details>
<summary>從原始碼建置</summary>

安裝 Rust 工具鏈後，在儲存庫根目錄執行以下指令。

```sh
cargo install-local
```

若要內嵌 Web 介面，請先安裝 Node.js 和 pnpm，改用以下指令。

```sh
pnpm --dir web install --frozen-lockfile
pnpm --dir web build
cargo install-local --features embed-web
```

</details>

### 首次啟動

在專案目錄下執行 `letcode` 開啟終端機介面，或執行 `letcode web --open` 在瀏覽器中開啟工作區。

首次啟動時，依照畫面指示完成基本設定即可。LetCode 會自動推算大部分設定值。

在終端機介面輸入 `/lang zh-CN` 可切換至簡體中文。

<details>
<summary>手動設定模型</summary>

建立 `~/.config/letcode/letcode.toml`。以下範例使用 OpenAI，其他服務供應商的設定請參閱[設定參考](../components/configuration.md)。

```toml
#:schema https://raw.githubusercontent.com/letr007/letcode/main/letcode.schema.json

config_version = 1

[providers.openai]
base_url = "https://api.openai.com/v1"
api_key_env = "OPENAI_API_KEY"
model = "gpt-5.5"
protocol = "responses"
```

在同一個終端機中設定 API 金鑰並啟動 LetCode。

```sh
export OPENAI_API_KEY="your-api-key"
letcode
```

</details>

## 文件

[使用指南](../help/zh-CN.md) · [設定參考](../components/configuration.md) · [命令列](../components/cli.md) · [網頁與行動裝置](../components/server.md) · [權限](../components/permission.md) · [子代理](../components/subagents.md)

[Skills](../components/skills.md) · [MCP](../components/tools.md#mcp-外部工具扩展) · [ACP](../components/acp.md) · [技術文件](../index.md) · [測試指南](../test/README.md)

## 授權條款

#### [MIT + NO CLAUDE License (MITNC-1.0)](../../LICENSE)
