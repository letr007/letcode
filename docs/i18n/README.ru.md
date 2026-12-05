<h1 align="center">
  LetCode
</h1>

<p align="center">
  letcode — терминальный агент, написанный на Rust.
</p>

<p align="center">
  <a href="https://github.com/letr007/letcode/actions/workflows/test.yml"><img src="https://img.shields.io/github/actions/workflow/status/letr007/letcode/test.yml?branch=main&style=flat-square" alt="Test"></a>
  <a href="../../CHANGELOG.md"><img src="https://img.shields.io/badge/dynamic/regex?url=https%3A%2F%2Fraw.githubusercontent.com%2Fletr007%2Fletcode%2Fmain%2FCHANGELOG.md&amp;search=%5E%23%23%20%5C%5B%28%5B0-9%5D%2B%5C.%5B0-9%5D%2B%5C.%5B0-9%5D%2B%29%5C%5D&amp;replace=%241&amp;flags=m&amp;label=changelog&amp;color=informational&amp;style=flat-square" alt="Changelog"></a>
  <a href="../../LICENSE-MIT"><img src="https://img.shields.io/badge/license-MIT%20%7C%20Apache--2.0-blue?style=flat-square" alt="MIT License | Apache-2.0 License"></a>
</p>

<p align="center">
  <a href="../../README.md">简体中文</a> | <a href="README.en.md">English</a> | <a href="README.zh-TW.md">繁體中文</a> | <a href="README.ja.md">日本語</a> | <a href="README.ko.md">한국어</a> | <a href="README.es.md">Español</a> | <a href="README.fr.md">Français</a> | <a href="README.de.md">Deutsch</a> | <a href="README.pt-BR.md">Português</a> | Русский
</p>

![Демонстрация letcode](../letcode-demo.gif)

letcode — это терминальный coding-агент, созданный для продуктивной работы разработчиков. Построенный на Ratatui, он предоставляет интерактивный терминальный интерфейс (TUI), построчный REPL CLI, автоматизированную пакетную обработку за один запуск, встроенный стандартный сервер Agent Client Protocol (ACP) и HTTP/SSE-сервер со встроенным Web/PWA-интерфейсом.

## Ключевые возможности

- **Совместная работа мульти-экспертов**: Шесть встроенных субагентов (`explorer`, `fixer`, `oracle`, `designer`, `librarian`, `general`), координируемых конкурентным пулом с блокировкой по путям файлов. Режим по умолчанию `expert` оставляет делегирование родительскому агенту; опциональный режим `swarm` добавляет рекурсивное делегирование и обмен сообщениями между сессиями одного дерева с общими ограничениями. См. [документацию по субагентам](../components/subagents.md).
- **Нативный rich-рендеринг в терминале**: В реальном времени отображает потоковый Markdown, математические формулы LaTeX и векторные диаграммы Mermaid (блок-схемы, диаграммы последовательностей, диаграммы состояний) прямо в сетке терминала.
- **Встроенный Web/PWA и удалённый сервис**: Запустите `letcode web` или `letcode serve`, чтобы поднять HTTP/SSE API со встроенным фронтендом SolidJS Web/PWA. Поддерживаются одновременное управление несколькими сессиями, одноразовое сопряжение по QR-коду на 60 секунд, передача подтверждений между родителем и субагентом, онлайн-редактирование конфигурации и push-уведомления VAPID Web Push. См. [документацию Сервер / Web](../components/server.md).
- **Нативная поддержка нескольких протоколов**: Полная нативная поддержка протоколов OpenAI Responses, Chat Completions и Anthropic Messages, включая полнодуплексный WebSocket-стриминг для Responses.
- **Многоуровневая модель безопасности и прав**: Четыре режима работы (`safe`, `default`, `auto`, `yolo`) с таблицами разрешений уровня сессии и снятием отпечатков параметров.
- **Интеллектуальное сжатие контекста и долговременная память**: Трёхуровневое инкрементальное сжатие истории через внутреннего эксперта `historian` в сочетании с изолированным по рабочей области хранилищем SQLite для долговременной памяти проекта.
- **Расширяемая экосистема**: Поддерживает локальные stdio- и удалённые HTTP-серверы инструментов Model Context Protocol (MCP), а также встроенный ACP-сервер для прямой интеграции с современными редакторами вроде Zed.

## Быстрый старт

### 1. Установка

**Способ A: Готовые бинарные сборки (Рекомендуется)**

Скачайте готовый архив для вашей платформы со страницы [GitHub Releases](https://github.com/letr007/letcode/releases). Релизы уже включают встроенные Web/PWA-ресурсы и охватывают Linux x86-64/ARM64, macOS Intel/Apple Silicon и Windows x86-64/ARM64. Распакуйте нужный архив и поместите бинарный файл `letcode` в ваш `PATH`.

**Способ B: Сборка из исходников**

Убедитесь, что установлен инструментарий Rust (рекомендуется 1.85+), и выполните в корне репозитория:

```sh
cargo install --path .
```

Чтобы включить встроенный Web/PWA-фронтенд при сборке из исходников, сначала соберите ресурсы фронтенда с помощью Node.js и `pnpm`:

```sh
pnpm --dir web install --frozen-lockfile
pnpm --dir web build
cargo install --path . --locked --features embed-web
```

**Способ C: npm**

Требуется Node.js 18+. Пакет находит бинарный файл для текущей платформы через дополнительные зависимости.

```sh
npm install -g @letr/letcode
```

`npx @letr/letcode` запускает тот же пакет без глобальной установки.

### 2. Конфигурация

letcode загружает конфигурацию из `~/.config/letcode/letcode.toml`. Создайте этот файл с минимальными настройками:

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

Экспортируйте ваш API-ключ в оболочке:

```sh
export OPENAI_API_KEY="your-api-key"
```

Подробные расширенные настройки (маршрутизация между провайдерами, режимы субагентов, таймауты, повторы, сервисы MCP и профили окружения) см. в [Справочном руководстве по конфигурации](../components/configuration.md).

### 3. Запуск

Запустите терминальный интерфейс по умолчанию в каталоге любого проекта:

```sh
letcode
```

TUI поддерживает английский (`en`) и упрощённый китайский (`zh-CN`). Переключить язык можно командами `/language zh-CN` или `/language en`.

## Основные команды

| Сценарий | Пример команды | Описание |
| --- | --- | --- |
| **Интерактивный TUI** | `letcode` или `letcode --tui` | Запуск полнофункционального терминального интерфейса (по умолчанию) |
| **Построчный REPL** | `letcode --cli` или `letcode repl` | Запуск облегчённой построчной CLI |
| **Пакетная обработка** | `letcode -p "review git diff" --json` | Однократный запуск промпта с потоковым выводом JSON |
| **Возобновить сессию** | `letcode resume <session-id>` | Восстановление контекста диалога и открытие TUI |
| **ACP-сервер** | `letcode acp` | Запуск stdio-сервера протокола для Zed и других редакторов |
| **Web / PWA интерфейс** | `letcode web --open` | Запуск HTTP/SSE-сервера со встроенным Web/PWA-фронтендом и сопряжением по QR |
| **HTTP / SSE API** | `letcode serve` | Запуск headless HTTP/SSE-сервера для скриптов и сторонних клиентов |
| **Проверка конфигурации** | `letcode config validate` | Проверка синтаксиса `letcode.toml` и параметров моделей |
| **Проверка и обновление** | `letcode update check`<br/>`letcode update` | Проверка релизов на GitHub и атомарное обновление на месте |

Подробное описание параметров командной строки см. в [Руководстве по CLI и пакетной обработке](../components/cli.md).

Введите `!git status` в поле ввода TUI, REPL или Web, чтобы выполнить команду оболочки напрямую. Результат попадёт в контекст последующего диалога. Подробнее см. [команды оболочки](../help/en.md#run-shell-commands-directly).

## Техническая документация

Полная документация по архитектуре и компонентам доступна в [Оглавлении технической документации](../index.md). Инструкции по тестированию для участников и мейнтейнеров приведены в [Руководстве по тестированию](../test/README.md) (на китайском языке).

## Внешние зависимости

Для сборки из исходников требуется инструментарий Rust, а для включения встроенного Web/PWA-фронтенда дополнительно нужны Node.js и `pnpm` (готовые сборки на GitHub Releases уже содержат Web-ресурсы). Некоторые встроенные инструменты также вызывают внешние программы при их наличии в `PATH`:

| Программа | Где используется | Требование |
| --- | --- | --- |
| [`git`](https://git-scm.com/) | Инструмент `git` и индикатор ветки в TUI | Рекомендуется; при отсутствии ограничены только инструмент Git и индикатор ветки |
| [`rg`](https://github.com/BurntSushi/ripgrep) | Быстрый текстовый поиск `search__rg` | Рекомендуется; при отсутствии инструменты поиска недоступны |
| [`ast-grep`](https://ast-grep.github.io/) | AST-анализ `code__ast_search` и `code__ast_replace_preview` | Опционально; при отсутствии недоступны только AST-инструменты |

`shell__exec` и локальные MCP-серверы зависят от вызываемых системных команд; `web__fetch` и удалённые MCP-серверы требуют доступа к сети.

## Лицензия

Двойное лицензирование под MIT и Apache-2.0. Вы можете использовать, изменять или распространять этот проект по любой из двух лицензий:

- Лицензия MIT: см. [LICENSE-MIT](../../LICENSE-MIT)
- Лицензия Apache 2.0: см. [LICENSE-APACHE](../../LICENSE-APACHE)
