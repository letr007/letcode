<h1 align="center"><picture><source media="(prefers-color-scheme: dark)" srcset="../letcode-dark.svg"><img src="../letcode-light.svg" alt="LetCode" width="204" height="36"></picture></h1>

<p align="center">
  Un agente de programación para la terminal, pequeño y diseñado con cuidado.
</p>

<p align="center">
  <a href="https://github.com/letr007/letcode/actions/workflows/test.yml"><img src="https://img.shields.io/github/actions/workflow/status/letr007/letcode/test.yml?branch=main&style=flat-square" alt="Test"></a>
  <a href="../../CHANGELOG.md"><img src="https://img.shields.io/badge/dynamic/regex?url=https%3A%2F%2Fraw.githubusercontent.com%2Fletr007%2Fletcode%2Fmain%2FCHANGELOG.md&amp;search=%5E%23%23%20%5C%5B%28%5B0-9%5D%2B%5C.%5B0-9%5D%2B%5C.%5B0-9%5D%2B%29%5C%5D&amp;replace=%241&amp;flags=m&amp;label=changelog&amp;color=informational&amp;style=flat-square" alt="Changelog"></a>
  <a href="../../LICENSE"><img src="https://img.shields.io/badge/license-MITNC--1.0-blue?style=flat-square" alt="MIT + NO CLAUDE License (MITNC-1.0)"></a>
</p>

<p align="center">
  <a href="../../README.md">简体中文</a> | <a href="README.en.md">English</a> | <a href="README.zh-TW.md">繁體中文</a> | <a href="README.ja.md">日本語</a> | <a href="README.ko.md">한국어</a> | Español | <a href="README.fr.md">Français</a> | <a href="README.de.md">Deutsch</a> | <a href="README.pt-BR.md">Português</a> | <a href="README.ru.md">Русский</a>
</p>

![Demostración de LetCode](../letcode-demo.gif)

LetCode está escrito en Rust, arranca rápido y consume pocos recursos. Ofrece una interfaz de línea de comandos (CLI), una interfaz de terminal (TUI) y una interfaz web.

## Inicio rápido

### Instalación

Para instalar con npm necesitas Node.js 18 o posterior.

```sh
npm install -g @letr/letcode
```

Para ejecutar LetCode sin instalarlo de forma global, usa `npx @letr/letcode`.

También puedes descargar el binario para Linux, macOS o Windows desde [GitHub Releases](https://github.com/letr007/letcode/releases). Descomprime el archivo y coloca el ejecutable en un directorio de tu `PATH`.

<details>
<summary>Compilar desde el código fuente</summary>

Instala Rust y ejecuta este comando desde la raíz del repositorio.

```sh
cargo install-local
```

Para incluir la interfaz web, instala Node.js y pnpm y ejecuta estos comandos en su lugar.

```sh
pnpm --dir web install --frozen-lockfile
pnpm --dir web build
cargo install-local --features embed-web
```

</details>

### Primer inicio

En el directorio de tu proyecto, ejecuta `letcode` para abrir la interfaz de terminal o `letcode web --open` para abrir el espacio de trabajo en el navegador.

La primera vez, sigue las instrucciones para configurar el modelo. LetCode deduce la mayoría de los ajustes automáticamente.

En la interfaz de terminal, usa `/lang en` para cambiar al inglés o `/lang zh-CN` para cambiar al chino simplificado.

<details>
<summary>Configurar el modelo manualmente</summary>

Crea `~/.config/letcode/letcode.toml`. Este ejemplo usa OpenAI. Para otros proveedores, consulta la [referencia de configuración](../components/configuration.md).

```toml
#:schema https://raw.githubusercontent.com/letr007/letcode/main/letcode.schema.json

config_version = 1

[providers.openai]
base_url = "https://api.openai.com/v1"
api_key_env = "OPENAI_API_KEY"
model = "gpt-5.5"
protocol = "responses"
```

Define la clave de API e inicia LetCode en la misma terminal.

```sh
export OPENAI_API_KEY="your-api-key"
letcode
```

</details>

## Documentación

[Guía de uso](../help/en.md) · [Configuración](../components/configuration.md) · [Línea de comandos](../components/cli.md) · [Web y móvil](../components/server.md) · [Permisos](../components/permission.md) · [Subagentes](../components/subagents.md)

[Skills](../components/skills.md) · [MCP](../components/tools.md#mcp-外部工具扩展) · [ACP](../components/acp.md) · [Documentación técnica](../index.md) · [Guía de pruebas](../test/README.md)

## Licencia

#### [MIT + NO CLAUDE License (MITNC-1.0)](../../LICENSE)
