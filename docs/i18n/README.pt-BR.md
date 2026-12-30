<h1 align="center"><picture><source media="(prefers-color-scheme: dark)" srcset="../letcode-dark.svg"><img src="../letcode-light.svg" alt="LetCode" width="204" height="36"></picture></h1>

<p align="center">
  Um agente de programação para o terminal, pequeno e feito com cuidado.
</p>

<p align="center">
  <a href="https://github.com/letr007/letcode/actions/workflows/test.yml"><img src="https://img.shields.io/github/actions/workflow/status/letr007/letcode/test.yml?branch=main&style=flat-square" alt="Test"></a>
  <a href="../../CHANGELOG.md"><img src="https://img.shields.io/badge/dynamic/regex?url=https%3A%2F%2Fraw.githubusercontent.com%2Fletr007%2Fletcode%2Fmain%2FCHANGELOG.md&amp;search=%5E%23%23%20%5C%5B%28%5B0-9%5D%2B%5C.%5B0-9%5D%2B%5C.%5B0-9%5D%2B%29%5C%5D&amp;replace=%241&amp;flags=m&amp;label=changelog&amp;color=informational&amp;style=flat-square" alt="Changelog"></a>
  <a href="../../LICENSE"><img src="https://img.shields.io/badge/license-MITNC--1.0-blue?style=flat-square" alt="MIT + NO CLAUDE License (MITNC-1.0)"></a>
</p>

<p align="center">
  <a href="../../README.md">简体中文</a> | <a href="README.en.md">English</a> | <a href="README.zh-TW.md">繁體中文</a> | <a href="README.ja.md">日本語</a> | <a href="README.ko.md">한국어</a> | <a href="README.es.md">Español</a> | <a href="README.fr.md">Français</a> | <a href="README.de.md">Deutsch</a> | Português | <a href="README.ru.md">Русский</a>
</p>

![Demonstração do LetCode](../letcode-demo.gif)

Escrito em Rust, o LetCode inicia rápido e consome poucos recursos. Você pode usar a linha de comando (CLI), a interface de terminal (TUI) ou a interface web.

## Início rápido

### Instalação

A instalação com npm requer Node.js 18 ou superior.

```sh
npm install -g @letr/letcode
```

Para executar o LetCode sem instalá-lo globalmente, use `npx @letr/letcode`.

Você também pode baixar o binário para Linux, macOS ou Windows no [GitHub Releases](https://github.com/letr007/letcode/releases). Descompacte o arquivo e coloque o executável em um diretório do seu `PATH`.

<details>
<summary>Compilar a partir do código-fonte</summary>

Instale o Rust e execute este comando na raiz do repositório.

```sh
cargo install-local
```

Para incluir a interface web, instale o Node.js e o pnpm e use os comandos a seguir no lugar do anterior.

```sh
pnpm --dir web install --frozen-lockfile
pnpm --dir web build
cargo install-local --features embed-web
```

</details>

### Primeira execução

No diretório do projeto, execute `letcode` para abrir a interface de terminal ou `letcode web --open` para abrir o espaço de trabalho no navegador.

Na primeira execução, siga as instruções para configurar o modelo. O LetCode determina a maioria dos ajustes automaticamente.

Na interface de terminal, use `/lang en` para mudar para inglês ou `/lang zh-CN` para chinês simplificado.

<details>
<summary>Configurar o modelo manualmente</summary>

Crie o arquivo `~/.config/letcode/letcode.toml`. Este exemplo usa a OpenAI. Para outros provedores, consulte a [referência de configuração](../components/configuration.md).

```toml
#:schema https://raw.githubusercontent.com/letr007/letcode/main/letcode.schema.json

config_version = 1

[providers.openai]
base_url = "https://api.openai.com/v1"
api_key_env = "OPENAI_API_KEY"
model = "gpt-5.5"
protocol = "responses"
```

Defina a chave de API e inicie o LetCode no mesmo terminal.

```sh
export OPENAI_API_KEY="your-api-key"
letcode
```

</details>

## Documentação

[Guia de uso](../help/en.md) · [Configuração](../components/configuration.md) · [Linha de comando](../components/cli.md) · [Web e dispositivos móveis](../components/server.md) · [Permissões](../components/permission.md) · [Subagentes](../components/subagents.md)

[Skills](../components/skills.md) · [MCP](../components/tools.md#mcp-外部工具扩展) · [ACP](../components/acp.md) · [Documentação técnica](../index.md) · [Guia de testes](../test/README.md)

## Licença

#### [MIT + NO CLAUDE License (MITNC-1.0)](../../LICENSE)
