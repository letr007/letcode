<h1 align="center">
  LetCode
</h1>

<p align="center">
  letcode は Rust で書かれたターミナル Agent です。
</p>

<p align="center">
  <a href="https://github.com/letr007/letcode/actions/workflows/test.yml"><img src="https://img.shields.io/github/actions/workflow/status/letr007/letcode/test.yml?branch=main&style=flat-square" alt="Test"></a>
  <a href="../../CHANGELOG.md"><img src="https://img.shields.io/badge/dynamic/regex?url=https%3A%2F%2Fraw.githubusercontent.com%2Fletr007%2Fletcode%2Fmain%2FCHANGELOG.md&amp;search=%5E%23%23%20%5C%5B%28%5B0-9%5D%2B%5C.%5B0-9%5D%2B%5C.%5B0-9%5D%2B%29%5C%5D&amp;replace=%241&amp;flags=m&amp;label=changelog&amp;color=informational&amp;style=flat-square" alt="Changelog"></a>
  <a href="../../LICENSE-MIT"><img src="https://img.shields.io/badge/license-MIT%20%7C%20Apache--2.0-blue?style=flat-square" alt="MIT License | Apache-2.0 License"></a>
</p>

<p align="center">
  <a href="../../README.md">简体中文</a> | <a href="README.en.md">English</a> | <a href="README.zh-TW.md">繁體中文</a> | 日本語 | <a href="README.ko.md">한국어</a> | <a href="README.es.md">Español</a> | <a href="README.fr.md">Français</a> | <a href="README.de.md">Deutsch</a> | <a href="README.pt-BR.md">Português</a> | <a href="README.ru.md">Русский</a>
</p>

![letcode デモ](../letcode-demo.gif)

letcode は開発者の生産性を高めるために設計されたターミナル向けコーディング Agent です。Ratatui を基盤とした対話型ターミナル UI（TUI）、行ベースの REPL CLI、自動化された単発バッチ処理、標準的な Agent Client Protocol（ACP）サーバー、そして Web/PWA フロントエンドを内蔵した HTTP/SSE サーバーを提供します。

## 主な機能

- **マルチエキスパート協調**：6 種類の組み込みサブエージェント（`explorer`、`fixer`、`oracle`、`designer`、`librarian`、`general`）を、パスベースの排他ロックを備えた並列プールで協調制御します。デフォルトの `expert` モードでは親エージェントのみが委譲を行い、オプトインの `swarm` モードでは再帰的委譲およびツリー内セッション間メッセージングを共通のツリー上限下で実行できます。詳細は[サブエージェントドキュメント](../components/subagents.md)を参照してください。
- **ターミナルネイティブなリッチレンダリング**：外部ブラウザを使わずに、ストリーミング Markdown、LaTeX 数式、Mermaid ベクター図（フローチャート、シーケンス図、状態遷移図）をターミナルグリッド上にネイティブ描画します。
- **内蔵 Web/PWA とリモートサービス**：`letcode web` または `letcode serve` で HTTP/SSE API と内蔵 SolidJS Web/PWA フロントエンドを起動できます。複数セッションの同時管理、60 秒使い捨て QR コードペアリング、親子エージェントの承認委譲、オンライン設定編集、VAPID Web Push 通知に対応しています。詳細は[サーバー / Web ドキュメント](../components/server.md)を参照してください。
- **ネイティブ・マルチプロトコル対応**：OpenAI Responses、Chat Completions、Anthropic Messages プロトコルにネイティブ対応し、Responses プロトコルの全二重 WebSocket ストリーミングもサポートします。
- **階層化セキュリティ＆権限モデル**：4 つの動作モード（`safe`、`default`、`auto`、`yolo`）に加え、セッションスコープの許可テーブルとパラメータ指紋照合を備えています。
- **インテリジェントな履歴圧縮と長期記憶**：内部の `historian` エキスパートによる 3 段階の増分コンテキスト圧縮と、ワークスペース単位で分離された SQLite による長期プロジェクトメモリを組み合わせます。
- **拡張可能なエコシステム**：ローカル stdio およびリモート HTTP 形式の Model Context Protocol（MCP）ツールサーバーに対応し、Zed などの最新エディタとシームレスに連携するネイティブ ACP サーバーも内蔵しています。

## クイックスタート

### 1. インストール

**方法 A：ビルド済みバイナリのダウンロード（推奨）**

[GitHub Releases](https://github.com/letr007/letcode/releases) からお使いのプラットフォーム向けアーカイブをダウンロードしてください。リリース版には内蔵 Web/PWA アセットが含まれており、現在 Linux x86-64/ARM64、macOS Intel/Apple Silicon、Windows x86-64/ARM64 に対応しています。展開後、`letcode` バイナリを `PATH` の通ったディレクトリに配置してください。

**方法 B：ソースからのビルド**

Rust ツールチェーン（1.85 以上推奨）がインストールされていることを確認し、リポジトリルートで次を実行します。

```sh
cargo install --path .
```

内蔵 Web/PWA フロントエンドを含めてソースからビルドする場合は、先に Node.js と `pnpm` でフロントエンドアセットをビルドしてください。

```sh
pnpm --dir web install --frozen-lockfile
pnpm --dir web build
cargo install --path . --locked --features embed-web
```

**方法 C：npm**

Node.js 18+ が必要です。パッケージはプラットフォームごとのバイナリをオプション依存関係で解決します。

```sh
npm install -g @letr/letcode
```

`npx @letr/letcode` を実行すると、グローバルインストールなしで同じパッケージを実行できます。

### 2. 設定

letcode は起動時に `~/.config/letcode/letcode.toml` を読み込みます。最小構成としてこのファイルを作成してください。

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

シェルで API キーを環境変数としてエクスポートします。

```sh
export OPENAI_API_KEY="your-api-key"
```

詳細な設定（マルチプロバイダールーティング、サブエージェントモード、タイムアウト、リトライ、MCP サービス、クライアント偽装設定など）は[設定リファレンスマニュアル](../components/configuration.md)を参照してください。

### 3. 実行

任意のプロジェクトディレクトリでデフォルトのターミナル UI を起動します。

```sh
letcode
```

TUI は English（`en`）と簡体字中国語（`zh-CN`）に対応しています。`/language zh-CN` または `/language en` で表示言語を切り替えられます。

## 主なコマンド

| 用途 | コマンド例 | 説明 |
| --- | --- | --- |
| **対話型 TUI** | `letcode` または `letcode --tui` | フル機能のターミナルインターフェースを起動（デフォルト） |
| **行ベース REPL** | `letcode --cli` または `letcode repl` | 軽量な行入力ベースの CLI を起動 |
| **バッチ処理** | `letcode -p "review git diff" --json` | 単発プロンプトを実行し、ストリーミング JSON を出力して終了 |
| **セッション再開** | `letcode resume <session-id>` | 会話コンテキストを復元して TUI を起動 |
| **ACP サーバー** | `letcode acp` | Zed などのエディタ向け stdio プロトコルサーバーを起動 |
| **Web / PWA UI** | `letcode web --open` | 内蔵 Web/PWA フロントエンドと QR ペアリング付き HTTP/SSE サーバーを起動 |
| **HTTP / SSE API** | `letcode serve` | スクリプトや独自クライアント向けのヘッドレス HTTP/SSE サーバーを起動 |
| **設定の検証** | `letcode config validate` | `letcode.toml` の構文とモデルパラメータを検証 |
| **更新確認・アップデート** | `letcode update check`<br/>`letcode update` | GitHub Releases を確認し、インプレースでアトミック更新を実行 |

コマンドラインオプションの詳細は [CLI & バッチ処理ガイド](../components/cli.md)を参照してください。

TUI、REPL、Web の入力欄に `!git status` と入力すると、シェルコマンドを直接実行できます。実行結果は以降の会話のコンテキストに含まれます。詳しくは[シェルコマンド](../help/en.md#run-shell-commands-directly)を参照してください。

## 技術ドキュメント

アーキテクチャおよびコンポーネントの包括的なドキュメントは[技術ドキュメント一覧](../index.md)にあります。コントリビューター・メンテナー向けのテスト手順は[テストガイド](../test/README.md)（中国語）を参照してください。

## 外部依存関係

ソースからビルドするには Rust ツールチェーンが必要です。内蔵 Web/PWA フロントエンドを同梱する場合はさらに Node.js と `pnpm` が必要です（GitHub Releases のビルド済みバイナリには同梱済み）。一部の組み込みツールは `PATH` 上の外部プログラムを利用します。

| プログラム | 使用箇所 | 要件 |
| --- | --- | --- |
| [`git`](https://git-scm.com/) | `git` ツールおよび TUI ブランチ表示 | 推奨。未導入時は Git ツールとブランチ表示のみ制限 |
| [`rg`](https://github.com/BurntSushi/ripgrep) | `search__rg` 高速テキスト検索 | 推奨。未導入時は検索ツールが利用不可 |
| [`ast-grep`](https://ast-grep.github.io/) | `code__ast_search` と `code__ast_replace_preview` の AST 解析 | 任意。未導入時は AST ツールのみ利用不可 |

`shell__exec` とローカル MCP サーバーは呼び出すシステムコマンドに依存し、`web__fetch` とリモート MCP サーバーにはネットワーク接続が必要です。

## ライセンス

MIT と Apache-2.0 のデュアルライセンスです。いずれかのライセンスを選択して使用・改変・再配布できます。

- MIT License: [LICENSE-MIT](../../LICENSE-MIT)
- Apache License 2.0: [LICENSE-APACHE](../../LICENSE-APACHE)
