<h1 align="center">
  LetCode
</h1>

<p align="center">
  letcode est un agent terminal écrit en Rust.
</p>

<p align="center">
  <a href="https://github.com/letr007/letcode/actions/workflows/test.yml"><img src="https://img.shields.io/github/actions/workflow/status/letr007/letcode/test.yml?branch=main&style=flat-square" alt="Test"></a>
  <a href="../../CHANGELOG.md"><img src="https://img.shields.io/badge/dynamic/regex?url=https%3A%2F%2Fraw.githubusercontent.com%2Fletr007%2Fletcode%2Fmain%2FCHANGELOG.md&amp;search=%5E%23%23%20%5C%5B%28%5B0-9%5D%2B%5C.%5B0-9%5D%2B%5C.%5B0-9%5D%2B%29%5C%5D&amp;replace=%241&amp;flags=m&amp;label=changelog&amp;color=informational&amp;style=flat-square" alt="Changelog"></a>
  <a href="../../LICENSE-MIT"><img src="https://img.shields.io/badge/license-MIT%20%7C%20Apache--2.0-blue?style=flat-square" alt="MIT License | Apache-2.0 License"></a>
</p>

<p align="center">
  <a href="../../README.md">简体中文</a> | <a href="README.en.md">English</a> | <a href="README.zh-TW.md">繁體中文</a> | <a href="README.ja.md">日本語</a> | <a href="README.ko.md">한국어</a> | <a href="README.es.md">Español</a> | Français | <a href="README.de.md">Deutsch</a> | <a href="README.pt-BR.md">Português</a> | <a href="README.ru.md">Русский</a>
</p>

![Démonstration de letcode](../letcode-demo.gif)

letcode est un agent de développement en terminal conçu pour la productivité des développeurs. Propulsé par Ratatui, il propose une interface utilisateur interactive dans le terminal (TUI), un REPL en ligne de commande, un traitement par lots automatisé en une seule passe, un serveur standard intégré Agent Client Protocol (ACP) et un serveur HTTP/SSE avec une interface Web/PWA intégrée.

## Fonctionnalités clés

- **Collaboration multi-experts** : Six sous-agents intégrés (`explorer`, `fixer`, `oracle`, `designer`, `librarian`, `general`) coordonnés par un pool concurrent avec verrouillage par chemin. Le mode par défaut `expert` conserve la délégation au niveau du parent ; le mode optionnel `swarm` ajoute la délégation récursive et la messagerie entre sessions d'un même arbre avec des limites partagées. Voir la [documentation des sous-agents](../components/subagents.md).
- **Rendu riche natif dans le terminal** : Affiche en streaming le Markdown, les formules mathématiques LaTeX et les diagrammes vectoriels Mermaid (organigrammes, diagrammes de séquence, diagrammes d'états) directement dans la grille du terminal.
- **Web/PWA intégré et service distant** : Lancez `letcode web` ou `letcode serve` pour exposer une API HTTP/SSE avec un frontend SolidJS Web/PWA intégré. Prend en charge la gestion simultanée de plusieurs sessions, l'appairage par QR code à usage unique de 60 secondes, le transfert d'approbation parent/sous-agent, l'édition de configuration en ligne et les notifications VAPID Web Push. Voir la [documentation Serveur / Web](../components/server.md).
- **Support multiprotocole natif** : Support natif complet des protocoles OpenAI Responses, Chat Completions et Anthropic Messages, y compris le streaming WebSocket bidirectionnel pour Responses.
- **Modèle de sécurité et de permissions en couches** : Quatre modes de fonctionnement (`safe`, `default`, `auto`, `yolo`) avec tables d'autorisation par session et empreinte des paramètres.
- **Compaction intelligente et mémoire à long terme** : Compaction incrémentielle de l'historique à trois niveaux via l'expert interne `historian`, associée à une base SQLite isolée par espace de travail pour la mémoire projet à long terme.
- **Écosystème extensible** : Prend en charge les serveurs d'outils Model Context Protocol (MCP) locaux via stdio et distants via HTTP, ainsi qu'un serveur ACP natif pour une intégration fluide avec des éditeurs modernes comme Zed.

## Démarrage rapide

### 1. Installation

**Méthode A : Binaires précompilés (Recommandé)**

Téléchargez l'archive précompilée pour votre plateforme depuis [GitHub Releases](https://github.com/letr007/letcode/releases). Les versions publiées incluent les ressources Web/PWA intégrées et couvrent actuellement Linux x86-64/ARM64, macOS Intel/Apple Silicon et Windows x86-64/ARM64. Extrayez l'archive correspondante et placez le binaire `letcode` dans votre `PATH`.

**Méthode B : Compiler depuis les sources**

Assurez-vous que la chaîne d'outils Rust (1.85+ recommandé) est installée, puis exécutez à la racine du dépôt :

```sh
cargo install --path .
```

Pour inclure le frontend Web/PWA intégré lors de la compilation depuis les sources, compilez d'abord les ressources frontend avec Node.js et `pnpm` :

```sh
pnpm --dir web install --frozen-lockfile
pnpm --dir web build
cargo install --path . --locked --features embed-web
```

**Méthode C : npm**

Nécessite Node.js 18+. Le paquet résout le binaire de la plateforme courante via des dépendances optionnelles.

```sh
npm install -g @letr/letcode
```

`npx @letr/letcode` exécute le même paquet sans installation globale.

### 2. Configuration

letcode charge sa configuration depuis `~/.config/letcode/letcode.toml`. Créez ce fichier avec une configuration minimale :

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

Exportez votre clé API dans votre shell :

```sh
export OPENAI_API_KEY="your-api-key"
```

Pour les paramètres avancés (routage multi-fournisseurs, modes des sous-agents, délais d'attente, tentatives, services MCP et profils client), consultez le [Manuel de référence de configuration](../components/configuration.md).

### 3. Exécution

Lancez l'interface terminal par défaut dans n'importe quel répertoire de projet :

```sh
letcode
```

La TUI prend en charge l'anglais (`en`) et le chinois simplifié (`zh-CN`). Changez de langue avec `/language zh-CN` ou `/language en`.

## Commandes courantes

| Cas d'usage | Exemple de commande | Description |
| --- | --- | --- |
| **TUI interactive** | `letcode` ou `letcode --tui` | Lance l'interface terminal complète (par défaut) |
| **REPL en ligne** | `letcode --cli` ou `letcode repl` | Lance la CLI légère basée sur des lignes |
| **Traitement par lots** | `letcode -p "review git diff" --json` | Exécution unique d'un prompt avec sortie JSON en streaming |
| **Reprendre une session** | `letcode resume <session-id>` | Restaure le contexte de conversation et ouvre la TUI |
| **Serveur ACP** | `letcode acp` | Démarre le serveur stdio pour Zed et d'autres éditeurs |
| **Interface Web / PWA** | `letcode web --open` | Démarre le serveur HTTP/SSE avec frontend Web/PWA intégré et appairage QR |
| **API HTTP / SSE** | `letcode serve` | Démarre le serveur HTTP/SSE headless pour scripts et clients personnalisés |
| **Valider la configuration** | `letcode config validate` | Valide la syntaxe de `letcode.toml` et les paramètres des modèles |
| **Vérifier et mettre à jour** | `letcode update check`<br/>`letcode update` | Vérifie les versions GitHub Releases et effectue une mise à jour atomique |

Pour les options détaillées en ligne de commande, consultez le [Guide CLI et traitement par lots](../components/cli.md).

Saisissez `!git status` dans la zone de saisie de la TUI, du REPL ou du Web pour exécuter directement une commande shell. Le résultat est inclus dans le contexte des messages suivants. Voir [commandes shell](../help/en.md#run-shell-commands-directly).

## Documentation technique

La documentation complète de l'architecture et des composants est disponible dans l'[Index de la documentation technique](../index.md). Pour les procédures de test destinées aux contributeurs et mainteneurs, consultez le [Guide de test](../test/README.md) (en chinois).

## Dépendances externes

La compilation depuis les sources nécessite la chaîne d'outils Rust, et l'empaquetage du frontend Web/PWA intégré nécessite en plus Node.js et `pnpm` (les binaires précompilés de GitHub Releases incluent déjà les ressources Web). Certains outils intégrés invoquent également des programmes externes lorsqu'ils sont disponibles dans `PATH` :

| Programme | Utilisé par | Prérequis |
| --- | --- | --- |
| [`git`](https://git-scm.com/) | Outil `git` et indicateur de branche TUI | Recommandé ; seuls l'outil Git et l'indicateur de branche sont affectés s'il manque |
| [`rg`](https://github.com/BurntSushi/ripgrep) | Recherche textuelle rapide `search__rg` | Recommandé ; les outils de recherche sont indisponibles s'il manque |
| [`ast-grep`](https://ast-grep.github.io/) | Analyse AST `code__ast_search` et `code__ast_replace_preview` | Optionnel ; seuls les outils AST sont indisponibles s'il manque |

`shell__exec` et les serveurs MCP locaux dépendent des commandes système appelées ; `web__fetch` et les serveurs MCP distants nécessitent un accès réseau.

## Licence

Double licence MIT et Apache-2.0. Vous pouvez utiliser, modifier ou distribuer ce projet sous l'une ou l'autre licence :

- Licence MIT : voir [LICENSE-MIT](../../LICENSE-MIT)
- Licence Apache 2.0 : voir [LICENSE-APACHE](../../LICENSE-APACHE)
