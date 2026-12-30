<h1 align="center"><picture><source media="(prefers-color-scheme: dark)" srcset="../letcode-dark.svg"><img src="../letcode-light.svg" alt="LetCode" width="204" height="36"></picture></h1>

<p align="center">
  Небольшой и продуманный агент для программирования в терминале.
</p>

<p align="center">
  <a href="https://github.com/letr007/letcode/actions/workflows/test.yml"><img src="https://img.shields.io/github/actions/workflow/status/letr007/letcode/test.yml?branch=main&style=flat-square" alt="Test"></a>
  <a href="../../CHANGELOG.md"><img src="https://img.shields.io/badge/dynamic/regex?url=https%3A%2F%2Fraw.githubusercontent.com%2Fletr007%2Fletcode%2Fmain%2FCHANGELOG.md&amp;search=%5E%23%23%20%5C%5B%28%5B0-9%5D%2B%5C.%5B0-9%5D%2B%5C.%5B0-9%5D%2B%29%5C%5D&amp;replace=%241&amp;flags=m&amp;label=changelog&amp;color=informational&amp;style=flat-square" alt="Changelog"></a>
  <a href="../../LICENSE"><img src="https://img.shields.io/badge/license-MITNC--1.0-blue?style=flat-square" alt="MIT + NO CLAUDE License (MITNC-1.0)"></a>
</p>

<p align="center">
  <a href="../../README.md">简体中文</a> | <a href="README.en.md">English</a> | <a href="README.zh-TW.md">繁體中文</a> | <a href="README.ja.md">日本語</a> | <a href="README.ko.md">한국어</a> | <a href="README.es.md">Español</a> | <a href="README.fr.md">Français</a> | <a href="README.de.md">Deutsch</a> | <a href="README.pt-BR.md">Português</a> | Русский
</p>

![Демонстрация LetCode](../letcode-demo.gif)

LetCode написан на Rust, быстро запускается и потребляет мало ресурсов. Доступны командная строка (CLI), терминальный интерфейс (TUI) и веб-интерфейс.

## Быстрый старт

### Установка

Для установки через npm нужна Node.js версии 18 или новее.

```sh
npm install -g @letr/letcode
```

Чтобы запустить LetCode без глобальной установки, выполните `npx @letr/letcode`.

Готовые сборки для Linux, macOS и Windows также доступны на странице [GitHub Releases](https://github.com/letr007/letcode/releases). Распакуйте архив и поместите исполняемый файл в один из каталогов из `PATH`.

<details>
<summary>Сборка из исходного кода</summary>

Установите Rust и выполните эту команду в корневом каталоге репозитория.

```sh
cargo install-local
```

Чтобы встроить веб-интерфейс, установите Node.js и pnpm и выполните следующие команды вместо предыдущей.

```sh
pnpm --dir web install --frozen-lockfile
pnpm --dir web build
cargo install-local --features embed-web
```

</details>

### Первый запуск

В каталоге проекта выполните `letcode`, чтобы открыть терминальный интерфейс, или `letcode web --open`, чтобы открыть рабочую область в браузере.

При первом запуске настройте модель по подсказкам на экране. Большинство параметров LetCode определяет автоматически.

В терминальном интерфейсе команда `/lang en` переключает язык на английский, а `/lang zh-CN` — на упрощённый китайский.

<details>
<summary>Настройка модели вручную</summary>

Создайте файл `~/.config/letcode/letcode.toml`. В примере используется OpenAI. Для других провайдеров см. [справочник по настройке](../components/configuration.md).

```toml
#:schema https://raw.githubusercontent.com/letr007/letcode/main/letcode.schema.json

config_version = 1

[providers.openai]
base_url = "https://api.openai.com/v1"
api_key_env = "OPENAI_API_KEY"
model = "gpt-5.5"
protocol = "responses"
```

Задайте ключ API и запустите LetCode в том же терминале.

```sh
export OPENAI_API_KEY="your-api-key"
letcode
```

</details>

## Документация

[Руководство пользователя](../help/en.md) · [Настройка](../components/configuration.md) · [Командная строка](../components/cli.md) · [Веб-интерфейс и мобильные устройства](../components/server.md) · [Разрешения](../components/permission.md) · [Субагенты](../components/subagents.md)

[Skills](../components/skills.md) · [MCP](../components/tools.md#mcp-外部工具扩展) · [ACP](../components/acp.md) · [Техническая документация](../index.md) · [Руководство по тестированию](../test/README.md)

## Лицензия

#### [MIT + NO CLAUDE License (MITNC-1.0)](../../LICENSE)
