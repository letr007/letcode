<h1 align="center">
  LetCode
</h1>

<p align="center">
  letcode ist ein in Rust geschriebener Terminal-Agent.
</p>

<p align="center">
  <a href="https://github.com/letr007/letcode/actions/workflows/test.yml"><img src="https://img.shields.io/github/actions/workflow/status/letr007/letcode/test.yml?branch=main&style=flat-square" alt="Test"></a>
  <a href="../../CHANGELOG.md"><img src="https://img.shields.io/badge/dynamic/regex?url=https%3A%2F%2Fraw.githubusercontent.com%2Fletr007%2Fletcode%2Fmain%2FCHANGELOG.md&amp;search=%5E%23%23%20%5C%5B%28%5B0-9%5D%2B%5C.%5B0-9%5D%2B%5C.%5B0-9%5D%2B%29%5C%5D&amp;replace=%241&amp;flags=m&amp;label=changelog&amp;color=informational&amp;style=flat-square" alt="Changelog"></a>
  <a href="../../LICENSE-MIT"><img src="https://img.shields.io/badge/license-MIT%20%7C%20Apache--2.0-blue?style=flat-square" alt="MIT License | Apache-2.0 License"></a>
</p>

<p align="center">
  <a href="../../README.md">简体中文</a> | <a href="README.en.md">English</a> | <a href="README.zh-TW.md">繁體中文</a> | <a href="README.ja.md">日本語</a> | <a href="README.ko.md">한국어</a> | <a href="README.es.md">Español</a> | <a href="README.fr.md">Français</a> | Deutsch | <a href="README.pt-BR.md">Português</a> | <a href="README.ru.md">Русский</a>
</p>

![letcode Demo](../letcode-demo.gif)

letcode ist ein Terminal-Coding-Agent für hohe Entwicklerproduktivität. Auf Basis von Ratatui bietet er eine interaktive Terminal-Oberfläche (TUI), eine zeilenbasierte REPL-CLI, automatisierte Single-Shot-Stapelverarbeitung, einen integrierten Standard-Server für das Agent Client Protocol (ACP) sowie einen HTTP/SSE-Server mit eingebetteter Web/PWA-Oberfläche.

## Hauptfunktionen

- **Multi-Experten-Zusammenarbeit**: Sechs integrierte Subagenten (`explorer`, `fixer`, `oracle`, `designer`, `librarian`, `general`), koordiniert über einen parallelen Pool mit pfadbasiertem Locking. Der Standardmodus `expert` belässt die Delegation beim übergeordneten Agenten; der optionale `swarm`-Modus ergänzt rekursive Delegation sowie Nachrichtenverkehr innerhalb desselben Sitzungsbaums mit gemeinsamen Baumlimits. Siehe [Subagenten-Dokumentation](../components/subagents.md).
- **Natives Rich-Rendering im Terminal**: Rendert Streaming-Markdown, LaTeX-Matheformeln und Mermaid-Vektordiagramme (Fluss-, Sequenz- und Zustandsdiagramme) direkt im Terminalraster.
- **Eingebettete Web/PWA & Remote-Dienst**: Starte `letcode web` oder `letcode serve`, um eine HTTP/SSE-API mit eingebettetem SolidJS-Web/PWA-Frontend bereitzustellen. Unterstützt gleichzeitige Multi-Session-Verwaltung, einmaliges 60-Sekunden-QR-Code-Pairing, Übergabe von Parent/Subagent-Freigaben, Online-Konfigurationsbearbeitung und VAPID-Web-Push-Benachrichtigungen. Siehe [Server- / Web-Dokumentation](../components/server.md).
- **Native Multi-Protokoll-Unterstützung**: Vollständige native Unterstützung für OpenAI Responses, Chat Completions und Anthropic Messages einschließlich Vollduplex-WebSocket-Streaming für Responses.
- **Geschichtetes Sicherheits- und Berechtigungsmodell**: Vier Betriebsmodi (`safe`, `default`, `auto`, `yolo`) mit sitzungsbezogenen Freigabetabellen und Parameter-Fingerprinting.
- **Intelligente Komprimierung & Langzeitgedächtnis**: Dreistufige inkrementelle Verlaufskomprimierung durch den internen `historian`-Experten, kombiniert mit einem arbeitsbereichsisolierten SQLite-Speicher für langfristiges Projektgedächtnis.
- **Erweiterbares Ökosystem**: Unterstützt lokale stdio- und entfernte HTTP-Toolserver über das Model Context Protocol (MCP) sowie einen nativen ACP-Server für nahtlose Integration in moderne Editoren wie Zed.

## Schnellstart

### 1. Installation

**Methode A: Vorkompilierte Binärdateien (Empfohlen)**

Lade das vorkompilierte Archiv für deine Plattform von [GitHub Releases](https://github.com/letr007/letcode/releases) herunter. Die Releases enthalten bereits die eingebetteten Web/PWA-Assets und unterstützen Linux x86-64/ARM64, macOS Intel/Apple Silicon sowie Windows x86-64/ARM64. Entpacke das passende Archiv und lege die `letcode`-Binärdatei in deinem `PATH` ab.

**Methode B: Aus dem Quellcode bauen**

Stelle sicher, dass die Rust-Toolchain (empfohlen 1.85+) installiert ist, und führe im Repository-Stammverzeichnis aus:

```sh
cargo install --path .
```

Um beim Bauen aus dem Quellcode das eingebettete Web/PWA-Frontend einzuschließen, baue zuerst die Frontend-Assets mit Node.js und `pnpm`:

```sh
pnpm --dir web install --frozen-lockfile
pnpm --dir web build
cargo install --path . --locked --features embed-web
```

**Methode C: npm**

Erfordert Node.js 18+. Das Paket ermittelt die Binärdatei für die aktuelle Plattform über optionale Abhängigkeiten.

```sh
npm install -g @letr/letcode
```

`npx @letr/letcode` führt dasselbe Paket ohne globale Installation aus.

### 2. Konfiguration

letcode lädt seine Konfiguration aus `~/.config/letcode/letcode.toml`. Erstelle diese Datei mit einer Minimalkonfiguration:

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

Exportiere deinen API-Schlüssel in deiner Shell:

```sh
export OPENAI_API_KEY="your-api-key"
```

Weiterführende Einstellungen (Multi-Provider-Routing, Subagenten-Modi, Timeouts, Retries, MCP-Dienste und Client-Profile) findest du im [Konfigurations-Referenzhandbuch](../components/configuration.md).

### 3. Ausführen

Starte die Standard-Terminaloberfläche in einem beliebigen Projektverzeichnis:

```sh
letcode
```

Die TUI unterstützt Englisch (`en`) und vereinfachtes Chinesisch (`zh-CN`). Wechsle die Sprache mit `/language zh-CN` oder `/language en`.

## Häufige Befehle

| Anwendungsfall | Befehlsbeispiel | Beschreibung |
| --- | --- | --- |
| **Interaktive TUI** | `letcode` oder `letcode --tui` | Startet die vollwertige Terminaloberfläche (Standard) |
| **Zeilen-REPL** | `letcode --cli` oder `letcode repl` | Startet die schlanke zeilenbasierte CLI |
| **Stapelverarbeitung** | `letcode -p "review git diff" --json` | Einmalige Prompt-Ausführung mit Streaming-JSON-Ausgabe |
| **Sitzung fortsetzen** | `letcode resume <session-id>` | Stellt den Gesprächskontext wieder her und öffnet die TUI |
| **ACP-Server** | `letcode acp` | Startet den stdio-Protokollserver für Zed und andere Editoren |
| **Web / PWA-Oberfläche** | `letcode web --open` | Startet den HTTP/SSE-Server mit eingebettetem Web/PWA-Frontend und QR-Pairing |
| **HTTP / SSE-API** | `letcode serve` | Startet den Headless-HTTP/SSE-Server für Skripte und eigene Clients |
| **Konfiguration prüfen** | `letcode config validate` | Validiert Syntax und Modellparameter in `letcode.toml` |
| **Prüfen & Aktualisieren** | `letcode update check`<br/>`letcode update` | Prüft GitHub Releases und führt ein atomares In-Place-Update durch |

Ausführliche Kommandozeilenoptionen findest du im [CLI- & Stapelverarbeitungs-Leitfaden](../components/cli.md).

Gib im Eingabefeld von TUI, REPL oder Web `!git status` ein, um direkt einen Shell-Befehl auszuführen. Das Ergebnis geht in den Kontext der folgenden Unterhaltung ein. Siehe [Shell-Befehle](../help/en.md#run-shell-commands-directly).

## Technische Dokumentation

Umfassende Architektur- und Komponentendokumentation findest du im [Technischen Dokumentationsindex](../index.md). Test-Workflows für Mitwirkende und Maintainer stehen im [Testleitfaden](../test/README.md) (auf Chinesisch).

## Externe Abhängigkeiten

Das Bauen aus dem Quellcode erfordert die Rust-Toolchain; für das Einbetten des Web/PWA-Frontends sind zusätzlich Node.js und `pnpm` erforderlich (vorkompilierte GitHub Releases enthalten die Web-Assets bereits). Einige integrierte Werkzeuge rufen externe Programme auf, sofern sie im `PATH` verfügbar sind:

| Programm | Verwendet von | Anforderung |
| --- | --- | --- |
| [`git`](https://git-scm.com/) | `git`-Werkzeug und TUI-Branch-Anzeige | Empfohlen; bei Fehlen sind nur Git-Werkzeug und Branch-Anzeige betroffen |
| [`rg`](https://github.com/BurntSushi/ripgrep) | Schnelle Textsuche `search__rg` | Empfohlen; bei Fehlen sind Suchwerkzeuge nicht verfügbar |
| [`ast-grep`](https://ast-grep.github.io/) | AST-Analyse `code__ast_search` und `code__ast_replace_preview` | Optional; bei Fehlen sind nur AST-Werkzeuge nicht verfügbar |

`shell__exec` und lokale MCP-Server hängen von den jeweils aufgerufenen Systembefehlen ab; `web__fetch` und entfernte MCP-Server benötigen Netzwerkzugriff.

## Lizenz

Doppellizenziert unter MIT und Apache-2.0. Du kannst dieses Projekt unter einer der beiden Lizenzen verwenden, verändern oder weiterverbreiten:

- MIT-Lizenz: siehe [LICENSE-MIT](../../LICENSE-MIT)
- Apache-Lizenz 2.0: siehe [LICENSE-APACHE](../../LICENSE-APACHE)
