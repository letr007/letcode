<h1 align="center">
  LetCode
</h1>

<p align="center">
  letcode es un agente de terminal escrito en Rust.
</p>

<p align="center">
  <a href="https://github.com/letr007/letcode/actions/workflows/test.yml"><img src="https://img.shields.io/github/actions/workflow/status/letr007/letcode/test.yml?branch=main&style=flat-square" alt="Test"></a>
  <a href="../../CHANGELOG.md"><img src="https://img.shields.io/badge/dynamic/regex?url=https%3A%2F%2Fraw.githubusercontent.com%2Fletr007%2Fletcode%2Fmain%2FCHANGELOG.md&amp;search=%5E%23%23%20%5C%5B%28%5B0-9%5D%2B%5C.%5B0-9%5D%2B%5C.%5B0-9%5D%2B%29%5C%5D&amp;replace=%241&amp;flags=m&amp;label=changelog&amp;color=informational&amp;style=flat-square" alt="Changelog"></a>
  <a href="../../LICENSE-MIT"><img src="https://img.shields.io/badge/license-MIT%20%7C%20Apache--2.0-blue?style=flat-square" alt="MIT License | Apache-2.0 License"></a>
</p>

<p align="center">
  <a href="../../README.md">简体中文</a> | <a href="README.en.md">English</a> | <a href="README.zh-TW.md">繁體中文</a> | <a href="README.ja.md">日本語</a> | <a href="README.ko.md">한국어</a> | Español | <a href="README.fr.md">Français</a> | <a href="README.de.md">Deutsch</a> | <a href="README.pt-BR.md">Português</a> | <a href="README.ru.md">Русский</a>
</p>

![Demostración de letcode](../letcode-demo.gif)

letcode es un agente de programación en terminal diseñado para impulsar la productividad del desarrollador. Construido sobre Ratatui, ofrece una interfaz de usuario interactiva en terminal (TUI), una CLI REPL basada en líneas, procesamiento por lotes automatizado en una sola ejecución, un servidor estándar integrado de Agent Client Protocol (ACP) y un servidor HTTP/SSE con interfaz Web/PWA integrada.

## Características principales

- **Colaboración multi-experto**: Seis subagentes integrados (`explorer`, `fixer`, `oracle`, `designer`, `librarian`, `general`) coordinados mediante un pool concurrente con bloqueo por ruta. El modo predeterminado `expert` mantiene la delegación en el agente padre; el modo opcional `swarm` añade delegación recursiva y mensajería entre sesiones del mismo árbol con límites compartidos. Consulta la [documentación de subagentes](../components/subagents.md).
- **Renderizado enriquecido nativo en terminal**: Renderiza Markdown en streaming, fórmulas matemáticas LaTeX y diagramas vectoriales Mermaid (diagramas de flujo, de secuencia y de estado) de forma nativa en la cuadrícula de la terminal.
- **Web/PWA integrado y servicio remoto**: Ejecuta `letcode web` o `letcode serve` para exponer una API HTTP/SSE con un frontend SolidJS Web/PWA integrado. Admite gestión concurrente de múltiples sesiones, emparejamiento mediante código QR de un solo uso válido por 60 segundos, delegación de aprobaciones padre/subagente, edición de configuración en línea y notificaciones VAPID Web Push. Consulta la [documentación de Servidor / Web](../components/server.md).
- **Soporte multiprotocolo nativo**: Soporte nativo completo para los protocolos OpenAI Responses, Chat Completions y Anthropic Messages, incluido streaming WebSocket dúplex completo para Responses.
- **Modelo de seguridad y permisos por capas**: Cuatro modos operativos (`safe`, `default`, `auto`, `yolo`) con tablas de concesión a nivel de sesión y huella digital de parámetros.
- **Compactación inteligente y memoria a largo plazo**: Compactación incremental del historial en tres niveles mediante el experto interno `historian`, combinada con un almacén SQLite aislado por espacio de trabajo para memoria de proyecto a largo plazo.
- **Ecosistema extensible**: Compatible con servidores de herramientas Model Context Protocol (MCP) locales por stdio y remotos por HTTP, además de un servidor ACP nativo para integrarse directamente con editores modernos como Zed.

## Inicio rápido

### 1. Instalación

**Método A: Binarios precompilados (Recomendado)**

Descarga el archivo precompilado para tu plataforma desde [GitHub Releases](https://github.com/letr007/letcode/releases). Las publicaciones ya incluyen los recursos Web/PWA integrados y cubren Linux x86-64/ARM64, macOS Intel/Apple Silicon y Windows x86-64/ARM64. Extrae el archivo correspondiente y coloca el binario `letcode` en tu `PATH`.

**Método B: Compilar desde el código fuente**

Asegúrate de tener instalada la cadena de herramientas de Rust (se recomienda 1.85+) y ejecuta en la raíz del repositorio:

```sh
cargo install --path .
```

Para incluir el frontend Web/PWA integrado al compilar desde el código fuente, compila primero los recursos del frontend con Node.js y `pnpm`:

```sh
pnpm --dir web install --frozen-lockfile
pnpm --dir web build
cargo install --path . --locked --features embed-web
```

**Método C: npm**

Requiere Node.js 18+. El paquete resuelve el binario para la plataforma actual mediante dependencias opcionales.

```sh
npm install -g @letr/letcode
```

`npx @letr/letcode` ejecuta el mismo paquete sin una instalación global.

### 2. Configuración

letcode carga su configuración desde `~/.config/letcode/letcode.toml`. Crea este archivo con la configuración mínima:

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

Exporta tu clave API en el shell:

```sh
export OPENAI_API_KEY="your-api-key"
```

Para opciones avanzadas (enrutamiento multiprovedor, modos de subagentes, tiempos de espera, reintentos, servicios MCP y perfiles de cliente), consulta el [Manual de referencia de configuración](../components/configuration.md).

### 3. Ejecución

Inicia la interfaz de terminal predeterminada en cualquier directorio de proyecto:

```sh
letcode
```

La TUI admite inglés (`en`) y chino simplificado (`zh-CN`). Cambia de idioma con `/language zh-CN` o `/language en`.

## Comandos comunes

| Caso de uso | Ejemplo de comando | Descripción |
| --- | --- | --- |
| **TUI interactiva** | `letcode` o `letcode --tui` | Inicia la interfaz completa en terminal (predeterminada) |
| **REPL de línea** | `letcode --cli` o `letcode repl` | Inicia la CLI ligera basada en líneas |
| **Procesamiento por lotes** | `letcode -p "review git diff" --json` | Ejecución única del prompt con salida JSON en streaming |
| **Reanudar sesión** | `letcode resume <session-id>` | Restaura el contexto de la conversación y abre la TUI |
| **Servidor ACP** | `letcode acp` | Inicia el servidor stdio para Zed y otros editores |
| **Interfaz Web / PWA** | `letcode web --open` | Inicia el servidor HTTP/SSE con el frontend Web/PWA integrado y emparejamiento QR |
| **API HTTP / SSE** | `letcode serve` | Inicia el servidor HTTP/SSE sin interfaz para scripts y clientes propios |
| **Validar configuración** | `letcode config validate` | Valida la sintaxis de `letcode.toml` y los parámetros de modelos |
| **Comprobar y actualizar** | `letcode update check`<br/>`letcode update` | Comprueba versiones en GitHub Releases y realiza una actualización atómica |

Para ver todas las opciones de línea de comandos, consulta la [Guía de CLI y procesamiento por lotes](../components/cli.md).

Escribe `!git status` en el cuadro de entrada de TUI, REPL o Web para ejecutar un comando de shell directamente. El resultado se incluye en el contexto de los mensajes posteriores. Consulta [comandos de shell](../help/en.md#run-shell-commands-directly).

## Documentación técnica

La documentación completa de arquitectura y componentes está disponible en el [Índice de documentación técnica](../index.md). Para flujos de prueba de colaboradores y mantenimiento, consulta la [Guía de pruebas](../test/README.md) (en chino).

## Dependencias externas

Compilar desde el código fuente requiere la cadena de herramientas de Rust, y empaquetar el frontend Web/PWA integrado requiere además Node.js y `pnpm` (los binarios de GitHub Releases ya incluyen los recursos Web). Algunas herramientas integradas invocan programas externos cuando están disponibles en `PATH`:

| Programa | Usado por | Requisito |
| --- | --- | --- |
| [`git`](https://git-scm.com/) | Herramienta `git` e indicador de rama en la TUI | Recomendado; si falta, solo se ven afectados la herramienta Git y el indicador de rama |
| [`rg`](https://github.com/BurntSushi/ripgrep) | Búsqueda rápida de texto `search__rg` | Recomendado; si falta, las herramientas de búsqueda no están disponibles |
| [`ast-grep`](https://ast-grep.github.io/) | Análisis AST `code__ast_search` y `code__ast_replace_preview` | Opcional; si falta, solo las herramientas AST no están disponibles |

`shell__exec` y los servidores MCP locales dependen de los comandos del sistema invocados; `web__fetch` y los servidores MCP remotos requieren acceso a la red.

## Licencia

Doble licencia bajo MIT y Apache-2.0. Puedes usar, modificar o distribuir este proyecto bajo cualquiera de las dos:

- MIT License: ver [LICENSE-MIT](../../LICENSE-MIT)
- Apache License 2.0: ver [LICENSE-APACHE](../../LICENSE-APACHE)
