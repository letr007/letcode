<h1 align="center"><picture><source media="(prefers-color-scheme: dark)" srcset="../letcode-dark.svg"><img src="../letcode-light.svg" alt="LetCode" width="204" height="36"></picture></h1>

<p align="center">
  Ein kleiner, durchdachter Coding-Agent fürs Terminal.
</p>

<p align="center">
  <a href="https://github.com/letr007/letcode/actions/workflows/test.yml"><img src="https://img.shields.io/github/actions/workflow/status/letr007/letcode/test.yml?branch=main&style=flat-square" alt="Test"></a>
  <a href="../../CHANGELOG.md"><img src="https://img.shields.io/badge/dynamic/regex?url=https%3A%2F%2Fraw.githubusercontent.com%2Fletr007%2Fletcode%2Fmain%2FCHANGELOG.md&amp;search=%5E%23%23%20%5C%5B%28%5B0-9%5D%2B%5C.%5B0-9%5D%2B%5C.%5B0-9%5D%2B%29%5C%5D&amp;replace=%241&amp;flags=m&amp;label=changelog&amp;color=informational&amp;style=flat-square" alt="Changelog"></a>
  <a href="../../LICENSE"><img src="https://img.shields.io/badge/license-MITNC--1.0-blue?style=flat-square" alt="MIT + NO CLAUDE License (MITNC-1.0)"></a>
</p>

<p align="center">
  <a href="../../README.md">简体中文</a> | <a href="README.en.md">English</a> | <a href="README.zh-TW.md">繁體中文</a> | <a href="README.ja.md">日本語</a> | <a href="README.ko.md">한국어</a> | <a href="README.es.md">Español</a> | <a href="README.fr.md">Français</a> | Deutsch | <a href="README.pt-BR.md">Português</a> | <a href="README.ru.md">Русский</a>
</p>

![LetCode Demo](../letcode-demo.gif)

LetCode ist in Rust geschrieben, startet schnell und braucht wenig Ressourcen. Zur Auswahl stehen CLI, TUI und Weboberfläche.

## Schnellstart

### Installation

Für die Installation mit npm brauchst du Node.js 18 oder neuer.

```sh
npm install -g @letr/letcode
```

Mit `npx @letr/letcode` kannst du LetCode ohne globale Installation starten.

Alternativ kannst du die Binärdatei für Linux, macOS oder Windows von [GitHub Releases](https://github.com/letr007/letcode/releases) herunterladen. Entpacke das Archiv und verschiebe die ausführbare Datei in ein Verzeichnis in deinem `PATH`.

<details>
<summary>Aus dem Quellcode bauen</summary>

Installiere Rust und führe diesen Befehl im Stammverzeichnis des Repositorys aus.

```sh
cargo install-local
```

Um die Weboberfläche einzubetten, installiere Node.js und pnpm und führe stattdessen diese Befehle aus.

```sh
pnpm --dir web install --frozen-lockfile
pnpm --dir web build
cargo install-local --features embed-web
```

</details>

### Erster Start

Starte im Projektverzeichnis mit `letcode` die Terminaloberfläche oder öffne mit `letcode web --open` den Arbeitsbereich im Browser.

Folge beim ersten Start dem Einrichtungsassistenten. LetCode ermittelt die meisten Einstellungen automatisch.

Mit `/lang en` wechselst du im Terminal zu Englisch, mit `/lang zh-CN` zu vereinfachtem Chinesisch.

<details>
<summary>Modell manuell konfigurieren</summary>

Erstelle die Datei `~/.config/letcode/letcode.toml`. Dieses Beispiel verwendet OpenAI. Weitere Anbieter findest du in der [Konfigurationsreferenz](../components/configuration.md).

```toml
#:schema https://raw.githubusercontent.com/letr007/letcode/main/letcode.schema.json

config_version = 1

[providers.openai]
base_url = "https://api.openai.com/v1"
api_key_env = "OPENAI_API_KEY"
model = "gpt-5.5"
protocol = "responses"
```

Lege den API-Schlüssel fest und starte LetCode im selben Terminal.

```sh
export OPENAI_API_KEY="your-api-key"
letcode
```

</details>

## Dokumentation

[Benutzerhandbuch](../help/en.md) · [Konfiguration](../components/configuration.md) · [Befehlszeile](../components/cli.md) · [Web und Mobilgeräte](../components/server.md) · [Berechtigungen](../components/permission.md) · [Subagenten](../components/subagents.md)

[Skills](../components/skills.md) · [MCP](../components/tools.md#mcp-外部工具扩展) · [ACP](../components/acp.md) · [Technische Dokumentation](../index.md) · [Testanleitung](../test/README.md)

## Lizenz

#### [MIT + NO CLAUDE License (MITNC-1.0)](../../LICENSE)
