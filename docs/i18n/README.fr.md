<h1 align="center"><picture><source media="(prefers-color-scheme: dark)" srcset="../letcode-dark.svg"><img src="../letcode-light.svg" alt="LetCode" width="204" height="36"></picture></h1>

<p align="center">
  Un petit agent de programmation pour le terminal, conçu avec soin.
</p>

<p align="center">
  <a href="https://github.com/letr007/letcode/actions/workflows/test.yml"><img src="https://img.shields.io/github/actions/workflow/status/letr007/letcode/test.yml?branch=main&style=flat-square" alt="Test"></a>
  <a href="../../CHANGELOG.md"><img src="https://img.shields.io/badge/dynamic/regex?url=https%3A%2F%2Fraw.githubusercontent.com%2Fletr007%2Fletcode%2Fmain%2FCHANGELOG.md&amp;search=%5E%23%23%20%5C%5B%28%5B0-9%5D%2B%5C.%5B0-9%5D%2B%5C.%5B0-9%5D%2B%29%5C%5D&amp;replace=%241&amp;flags=m&amp;label=changelog&amp;color=informational&amp;style=flat-square" alt="Changelog"></a>
  <a href="../../LICENSE"><img src="https://img.shields.io/badge/license-MITNC--1.0-blue?style=flat-square" alt="MIT + NO CLAUDE License (MITNC-1.0)"></a>
</p>

<p align="center">
  <a href="../../README.md">简体中文</a> | <a href="README.en.md">English</a> | <a href="README.zh-TW.md">繁體中文</a> | <a href="README.ja.md">日本語</a> | <a href="README.ko.md">한국어</a> | <a href="README.es.md">Español</a> | Français | <a href="README.de.md">Deutsch</a> | <a href="README.pt-BR.md">Português</a> | <a href="README.ru.md">Русский</a>
</p>

![Démonstration de LetCode](../letcode-demo.gif)

Écrit en Rust, LetCode démarre rapidement et consomme peu de ressources. Il propose une interface en ligne de commande (CLI), une interface de terminal (TUI) et une interface web.

## Démarrage rapide

### Installation

L’installation avec npm nécessite Node.js 18 ou une version ultérieure.

```sh
npm install -g @letr/letcode
```

Pour lancer LetCode sans installation globale, utilisez `npx @letr/letcode`.

Vous pouvez aussi télécharger le binaire pour Linux, macOS ou Windows sur [GitHub Releases](https://github.com/letr007/letcode/releases). Décompressez l’archive et placez l’exécutable dans un répertoire de votre `PATH`.

<details>
<summary>Compiler à partir des sources</summary>

Installez Rust, puis exécutez cette commande à la racine du dépôt.

```sh
cargo install-local
```

Pour intégrer l’interface web, installez Node.js et pnpm, puis exécutez plutôt les commandes suivantes.

```sh
pnpm --dir web install --frozen-lockfile
pnpm --dir web build
cargo install-local --features embed-web
```

</details>

### Premier lancement

Dans le répertoire du projet, lancez `letcode` pour ouvrir l’interface de terminal ou `letcode web --open` pour ouvrir l’espace de travail dans le navigateur.

Au premier lancement, suivez les instructions pour configurer le modèle. LetCode détermine automatiquement la plupart des paramètres.

Dans le terminal, saisissez `/lang en` pour passer à l’anglais ou `/lang zh-CN` pour passer au chinois simplifié.

<details>
<summary>Configurer le modèle manuellement</summary>

Créez le fichier `~/.config/letcode/letcode.toml`. Cet exemple utilise OpenAI. Pour les autres fournisseurs, consultez la [référence de configuration](../components/configuration.md).

```toml
#:schema https://raw.githubusercontent.com/letr007/letcode/main/letcode.schema.json

config_version = 1

[providers.openai]
base_url = "https://api.openai.com/v1"
api_key_env = "OPENAI_API_KEY"
model = "gpt-5.5"
protocol = "responses"
```

Définissez la clé d’API et lancez LetCode dans le même terminal.

```sh
export OPENAI_API_KEY="your-api-key"
letcode
```

</details>

## Documentation

[Guide d’utilisation](../help/en.md) · [Configuration](../components/configuration.md) · [Ligne de commande](../components/cli.md) · [Web et mobile](../components/server.md) · [Autorisations](../components/permission.md) · [Sous-agents](../components/subagents.md)

[Skills](../components/skills.md) · [MCP](../components/tools.md#mcp-外部工具扩展) · [ACP](../components/acp.md) · [Documentation technique](../index.md) · [Guide des tests](../test/README.md)

## Licence

#### [MIT + NO CLAUDE License (MITNC-1.0)](../../LICENSE)
