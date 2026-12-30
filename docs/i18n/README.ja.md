<h1 align="center"><picture><source media="(prefers-color-scheme: dark)" srcset="../letcode-dark.svg"><img src="../letcode-light.svg" alt="LetCode" width="204" height="36"></picture></h1>

<p align="center">
  小ささと使い心地にこだわった、ターミナル用のコーディングエージェント。
</p>

<p align="center">
  <a href="https://github.com/letr007/letcode/actions/workflows/test.yml"><img src="https://img.shields.io/github/actions/workflow/status/letr007/letcode/test.yml?branch=main&style=flat-square" alt="Test"></a>
  <a href="../../CHANGELOG.md"><img src="https://img.shields.io/badge/dynamic/regex?url=https%3A%2F%2Fraw.githubusercontent.com%2Fletr007%2Fletcode%2Fmain%2FCHANGELOG.md&amp;search=%5E%23%23%20%5C%5B%28%5B0-9%5D%2B%5C.%5B0-9%5D%2B%5C.%5B0-9%5D%2B%29%5C%5D&amp;replace=%241&amp;flags=m&amp;label=changelog&amp;color=informational&amp;style=flat-square" alt="Changelog"></a>
  <a href="../../LICENSE"><img src="https://img.shields.io/badge/license-MITNC--1.0-blue?style=flat-square" alt="MIT + NO CLAUDE License (MITNC-1.0)"></a>
</p>

<p align="center">
  <a href="../../README.md">简体中文</a> | <a href="README.en.md">English</a> | <a href="README.zh-TW.md">繁體中文</a> | 日本語 | <a href="README.ko.md">한국어</a> | <a href="README.es.md">Español</a> | <a href="README.fr.md">Français</a> | <a href="README.de.md">Deutsch</a> | <a href="README.pt-BR.md">Português</a> | <a href="README.ru.md">Русский</a>
</p>

![LetCode デモ](../letcode-demo.gif)

LetCode は Rust 製で、起動が速く、リソース消費を抑えています。CLI、TUI、Web UI を利用できます。

## クイックスタート

### インストール

npm でインストールするには Node.js 18 以降が必要です。

```sh
npm install -g @letr/letcode
```

グローバルにインストールせずに起動するには `npx @letr/letcode` を実行します。

[GitHub Releases](https://github.com/letr007/letcode/releases) から Linux、macOS、Windows 向けのビルド済みバイナリも入手できます。展開後、実行ファイルを `PATH` の通ったディレクトリに置いてください。

<details>
<summary>ソースからビルド</summary>

Rust をインストールし、リポジトリのルートで次のコマンドを実行します。

```sh
cargo install-local
```

Web UI を組み込む場合は Node.js と pnpm をインストールし、代わりに次のコマンドを実行します。

```sh
pnpm --dir web install --frozen-lockfile
pnpm --dir web build
cargo install-local --features embed-web
```

</details>

### 初回起動

プロジェクトのディレクトリで `letcode` を実行すると、ターミナル UI が開きます。ブラウザでワークスペースを開くには `letcode web --open` を実行します。

初回起動時は画面の案内に従って基本設定を行います。ほとんどの設定値は LetCode が自動で決定します。

ターミナル UI では `/lang en` で英語、`/lang zh-CN` で簡体字中国語に切り替えられます。

<details>
<summary>モデルを手動で設定する</summary>

`~/.config/letcode/letcode.toml` を作成します。以下は OpenAI の例です。他のプロバイダーについては[設定リファレンス](../components/configuration.md)を参照してください。

```toml
#:schema https://raw.githubusercontent.com/letr007/letcode/main/letcode.schema.json

config_version = 1

[providers.openai]
base_url = "https://api.openai.com/v1"
api_key_env = "OPENAI_API_KEY"
model = "gpt-5.5"
protocol = "responses"
```

同じターミナルで API キーを設定し、LetCode を起動します。

```sh
export OPENAI_API_KEY="your-api-key"
letcode
```

</details>

## ドキュメント

[使い方](../help/en.md) · [設定](../components/configuration.md) · [コマンドライン](../components/cli.md) · [Web とモバイル](../components/server.md) · [権限](../components/permission.md) · [サブエージェント](../components/subagents.md)

[Skills](../components/skills.md) · [MCP](../components/tools.md#mcp-外部工具扩展) · [ACP](../components/acp.md) · [技術資料](../index.md) · [テストガイド](../test/README.md)

## ライセンス

#### [MIT + NO CLAUDE License (MITNC-1.0)](../../LICENSE)
