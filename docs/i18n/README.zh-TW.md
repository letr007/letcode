<h1 align="center">
  LetCode
</h1>

<p align="center">
  letcode 是以 Rust 編寫的終端機 Agent。
</p>

<p align="center">
  <a href="https://github.com/letr007/letcode/actions/workflows/test.yml"><img src="https://img.shields.io/github/actions/workflow/status/letr007/letcode/test.yml?branch=main&style=flat-square" alt="Test"></a>
  <a href="../../CHANGELOG.md"><img src="https://img.shields.io/badge/dynamic/regex?url=https%3A%2F%2Fraw.githubusercontent.com%2Fletr007%2Fletcode%2Fmain%2FCHANGELOG.md&amp;search=%5E%23%23%20%5C%5B%28%5B0-9%5D%2B%5C.%5B0-9%5D%2B%5C.%5B0-9%5D%2B%29%5C%5D&amp;replace=%241&amp;flags=m&amp;label=changelog&amp;color=informational&amp;style=flat-square" alt="Changelog"></a>
  <a href="../../LICENSE-MIT"><img src="https://img.shields.io/badge/license-MIT%20%7C%20Apache--2.0-blue?style=flat-square" alt="MIT License | Apache-2.0 License"></a>
</p>

<p align="center">
  <a href="../../README.md">简体中文</a> | <a href="README.en.md">English</a> | 繁體中文 | <a href="README.ja.md">日本語</a> | <a href="README.ko.md">한국어</a> | <a href="README.es.md">Español</a> | <a href="README.fr.md">Français</a> | <a href="README.de.md">Deutsch</a> | <a href="README.pt-BR.md">Português</a> | <a href="README.ru.md">Русский</a>
</p>

![letcode 示範影片](../letcode-demo.gif)

letcode 是專為開發者生產力打造的終端機程式設計 Agent。它基於 Ratatui 建置互動式終端機介面（TUI），並提供行命令列 REPL、自動化單次批次處理、標準 Agent Client Protocol（ACP）伺服端，以及整合 HTTP / SSE 的本地服務與內嵌 Web/PWA 介面。

## 核心特性

- **多專家協同機制**：內建 `explorer`（唯讀探索）、`fixer`（程式碼修復）、`oracle`（根因分析與風險審查）、`designer`（方案設計）、`librarian`（資料檢索）與 `general`（通用任務與修改）六類專家，透過任務池管理並行排程與獨占檔案路徑鎖定。預設 `expert` 模式僅由父代理委派；可選的 `swarm` 模式支援遞迴委派與同樹工作階段訊息，共享整樹上限。詳見[子代理文件](../components/subagents.md)。
- **終端機原生富文字渲染**：在終端機網格中原生渲染串流 Markdown、LaTeX 數學公式與 Mermaid 向量圖表（流程圖、時序圖、狀態圖），無需外部瀏覽器輔助。
- **內嵌 Web/PWA 與遠端服務**：執行 `letcode web` 或 `letcode serve` 啟動 HTTP / SSE 服務與內嵌 SolidJS Web/PWA 介面，支援多工作階段並行管理、60 秒一次性掃碼配對、父子代理審批託管、線上設定編輯與 VAPID Web Push 離線通知。詳見[伺服端與 Web 文件](../components/server.md)。
- **原生多協定支援**：完整支援 OpenAI Responses、Chat Completions 與 Anthropic Messages 協定，支援 Responses 協定下的全雙工 WebSocket 串流傳輸。
- **分層安全權限模型**：提供 `safe`（人工確認）、`default`（讀放行寫確認）、`auto`（智慧審查）與 `yolo`（全自動）四種執行模式，支援工作階段級授權表與參數特徵比對。
- **智慧歷史整理與長期記憶**：透過內部 `historian` 專家執行三檔增量上下文壓縮，配合背景 SQLite 資料庫實現工作區隔離的長期專案記憶庫。
- **開放外部生態**：支援本地 stdio 與遠端 HTTP 形式的 Model Context Protocol（MCP）工具服務，內建 ACP 伺服端可與 Zed 等現代編輯器直接整合。

## 快速上手

### 1. 安裝

**方式 A：下載預編譯二進位檔（推薦）**

從 [GitHub Releases](https://github.com/letr007/letcode/releases) 下載適合目前平台的壓縮檔。預編譯產物已包含內嵌 Web/PWA 前端資源，目前涵蓋 Linux x86-64/ARM64、macOS Intel/Apple Silicon 與 Windows x86-64/ARM64 版本。解壓縮後將 `letcode` 執行檔放入系統的 `PATH` 路徑中。

**方式 B：從原始碼編譯安裝**

確認本機已安裝 Rust 工具鏈（建議 1.85+），在原始碼根目錄執行以下指令。

```sh
cargo install --path .
```

從原始碼建置並打包內嵌 Web/PWA 前端時，需先使用 Node.js 與 `pnpm` 建置前端產物：

```sh
pnpm --dir web install --frozen-lockfile
pnpm --dir web build
cargo install --path . --locked --features embed-web
```

**方式 C：透過 npm 安裝**

需要 Node.js 18+，安裝套件透過平台可選依賴引入對應二進位檔。

```sh
npm install -g @letr/letcode
```

`npx @letr/letcode` 可在不全域安裝的情況下直接執行。

### 2. 設定

letcode 啟動時會讀取 `~/.config/letcode/letcode.toml` 設定檔。建立該檔案並填入最小設定：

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

接著在終端機匯出對應的 API 金鑰：

```sh
export OPENAI_API_KEY="your-api-key"
```

完整的進階設定（多服務商路由、逾時策略、重試控制、MCP 服務與環境模擬）請參閱[設定參考手冊](../components/configuration.md)。

### 3. 執行

在任意工作區目錄下直接啟動預設的終端機介面：

```sh
letcode
```

TUI 介面支援 English（`en`）與简体中文（`zh-CN`）。進入介面後可輸入 `/language zh-CN` 或 `/language en` 切換顯示語言。

## 常用指令

| 使用情境 | 指令範例 | 說明 |
| --- | --- | --- |
| **互動式 TUI** | `letcode` 或 `letcode --tui` | 啟動全功能終端機使用者介面（預設模式） |
| **行互動 REPL** | `letcode --cli` 或 `letcode repl` | 啟動輕量級行互動命令列，逐行提交提示詞 |
| **指令碼批次處理** | `letcode -p "review git diff" --json` | 單次執行提示詞，輸出結構化 JSON 資料流並自動結束 |
| **恢復既有工作階段** | `letcode resume <session-id>` | 讀取指定歷史記錄，恢復對話上下文並進入 TUI |
| **ACP 協定服務** | `letcode acp` | 啟動標準輸入輸出協定服務，供 Zed 等外部編輯器接入 |
| **Web / PWA 介面** | `letcode web --open` | 啟動 HTTP / SSE 服務與內嵌 Web/PWA 前端，並顯示掃碼配對二維碼 |
| **HTTP / SSE 介面** | `letcode serve` | 啟動無介面的 HTTP / SSE 服務，供外部指令碼或自訂用戶端呼叫 |
| **離線設定驗證** | `letcode config validate` | 驗證 `letcode.toml` 語法與模型參數合法性 |
| **版本檢查與升級** | `letcode update check`<br/>`letcode update` | 檢查 GitHub Release 新版本並執行原地原子升級 |

詳盡的命令列選項與參數說明請參閱 [CLI 命令列與批次處理指南](../components/cli.md)。

在 TUI、REPL 或 Web 輸入框中輸入 `!git status` 可直接執行 shell 命令。執行結果會進入後續對話的上下文。詳見 [shell 命令說明](../help/zh-CN.md#执行-shell-命令)。

## 技術文件

專案提供完整的元件設計與架構技術文件，請參閱[技術文件總覽](../index.md)。維護者的測試與驗證指南請參閱[測試指南](../test/README.md)（簡體中文）。

## 外部相依

從原始碼建置需要 Rust 工具鏈；若需打包內嵌 Web/PWA 前端，還需 Node.js 與 `pnpm`（GitHub Releases 預編譯包已內嵌前端產物）。部分內建工具會呼叫以下外部程式，請確認它們位於 `PATH` 中：

| 程式 | 使用位置 | 是否必需 |
| --- | --- | --- |
| [`git`](https://git-scm.com/) | `git` 工具與 TUI 分支狀態顯示 | 建議安裝；缺少時僅 Git 工具與分支狀態受限 |
| [`rg`](https://github.com/BurntSushi/ripgrep) | `search__rg` 快速文字搜尋 | 建議安裝；缺少時文字搜尋工具無法使用 |
| [`ast-grep`](https://ast-grep.github.io/) | `code__ast_search` 與 `code__ast_replace_preview` 語法樹分析 | 選用；缺少時僅語法樹分析工具無法使用 |

`shell__exec` 與本地 MCP 依賴實際呼叫的系統指令；`web__fetch` 與遠端 MCP 需要可用的網路連線。

## 授權條款

本專案採用 MIT License 與 Apache License 2.0 雙授權條款。使用、修改或再散布本專案時，可任選其中一種授權條款：

- MIT License：見 [LICENSE-MIT](../../LICENSE-MIT)
- Apache License 2.0：見 [LICENSE-APACHE](../../LICENSE-APACHE)
