<h1 align="center">
  LetCode
</h1>

<p align="center">
  letcode é um agente de terminal escrito em Rust.
</p>

<p align="center">
  <a href="https://github.com/letr007/letcode/actions/workflows/test.yml"><img src="https://img.shields.io/github/actions/workflow/status/letr007/letcode/test.yml?branch=main&style=flat-square" alt="Test"></a>
  <a href="../../CHANGELOG.md"><img src="https://img.shields.io/badge/dynamic/regex?url=https%3A%2F%2Fraw.githubusercontent.com%2Fletr007%2Fletcode%2Fmain%2FCHANGELOG.md&amp;search=%5E%23%23%20%5C%5B%28%5B0-9%5D%2B%5C.%5B0-9%5D%2B%5C.%5B0-9%5D%2B%29%5C%5D&amp;replace=%241&amp;flags=m&amp;label=changelog&amp;color=informational&amp;style=flat-square" alt="Changelog"></a>
  <a href="../../LICENSE-MIT"><img src="https://img.shields.io/badge/license-MIT%20%7C%20Apache--2.0-blue?style=flat-square" alt="MIT License | Apache-2.0 License"></a>
</p>

<p align="center">
  <a href="../../README.md">简体中文</a> | <a href="README.en.md">English</a> | <a href="README.zh-TW.md">繁體中文</a> | <a href="README.ja.md">日本語</a> | <a href="README.ko.md">한국어</a> | <a href="README.es.md">Español</a> | <a href="README.fr.md">Français</a> | <a href="README.de.md">Deutsch</a> | Português | <a href="README.ru.md">Русский</a>
</p>

![Demonstração do letcode](../letcode-demo.gif)

letcode é um agente de programação para terminal criado para aumentar a produtividade de quem desenvolve. Baseado em Ratatui, oferece uma interface interativa de terminal (TUI), uma CLI REPL baseada em linhas, processamento em lote automatizado de execução única, um servidor padrão integrado de Agent Client Protocol (ACP) e um servidor HTTP/SSE com interface Web/PWA embutida.

## Recursos principais

- **Colaboração multi-especialista**: Seis subagentes integrados (`explorer`, `fixer`, `oracle`, `designer`, `librarian`, `general`) coordenados por um pool concorrente com bloqueio por caminho. O modo padrão `expert` mantém a delegação no agente pai; o modo opcional `swarm` adiciona delegação recursiva e troca de mensagens entre sessões da mesma árvore com limites compartilhados. Veja a [documentação de subagentes](../components/subagents.md).
- **Renderização rica nativa no terminal**: Renderiza Markdown em streaming, fórmulas matemáticas LaTeX e diagramas vetoriais Mermaid (fluxogramas, diagramas de sequência e diagramas de estado) nativamente na grade do terminal.
- **Web/PWA embutido e serviço remoto**: Execute `letcode web` ou `letcode serve` para expor uma API HTTP/SSE com frontend SolidJS Web/PWA embutido. Suporta gerenciamento simultâneo de múltiplas sessões, pareamento por QR code de uso único válido por 60 segundos, repasse de aprovações pai/subagente, edição de configuração online e notificações VAPID Web Push. Veja a [documentação de Servidor / Web](../components/server.md).
- **Suporte multiprotocolo nativo**: Suporte nativo completo aos protocolos OpenAI Responses, Chat Completions e Anthropic Messages, incluindo streaming WebSocket full-duplex para Responses.
- **Modelo de segurança e permissões em camadas**: Quatro modos operacionais (`safe`, `default`, `auto`, `yolo`) com tabelas de permissão por sessão e fingerprinting de parâmetros.
- **Compactação inteligente e memória de longo prazo**: Compactação incremental de histórico em três níveis pelo especialista interno `historian`, combinada a um banco SQLite isolado por workspace para memória de longo prazo do projeto.
- **Ecossistema extensível**: Suporta servidores de ferramentas Model Context Protocol (MCP) locais via stdio e remotos via HTTP, além de um servidor ACP nativo para integração direta com editores modernos como o Zed.

## Início rápido

### 1. Instalação

**Método A: Binários pré-compilados (Recomendado)**

Baixe o pacote pré-compilado para a sua plataforma em [GitHub Releases](https://github.com/letr007/letcode/releases). Os lançamentos já incluem os recursos Web/PWA embutidos e cobrem Linux x86-64/ARM64, macOS Intel/Apple Silicon e Windows x86-64/ARM64. Extraia o arquivo correspondente e adicione o binário `letcode` ao seu `PATH`.

**Método B: Compilar a partir do código-fonte**

Certifique-se de ter o toolchain Rust (recomendado 1.85+) instalado e execute na raiz do repositório:

```sh
cargo install --path .
```

Para incluir o frontend Web/PWA embutido ao compilar do código-fonte, compile antes os assets do frontend com Node.js e `pnpm`:

```sh
pnpm --dir web install --frozen-lockfile
pnpm --dir web build
cargo install --path . --locked --features embed-web
```

**Método C: npm**

Requer Node.js 18+. O pacote resolve o binário da plataforma atual por meio de dependências opcionais.

```sh
npm install -g @letr/letcode
```

`npx @letr/letcode` executa o mesmo pacote sem uma instalação global.

### 2. Configuração

O letcode carrega suas configurações de `~/.config/letcode/letcode.toml`. Crie este arquivo com a configuração mínima:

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

Exporte sua chave de API no shell:

```sh
export OPENAI_API_KEY="your-api-key"
```

Para configurações avançadas (roteamento multiprovedor, modos de subagentes, timeouts, retentativas, serviços MCP e perfis de cliente), consulte o [Manual de referência de configuração](../components/configuration.md).

### 3. Execução

Inicie a interface de terminal padrão em qualquer diretório de projeto:

```sh
letcode
```

A TUI oferece suporte a inglês (`en`) e chinês simplificado (`zh-CN`). Alterne o idioma com `/language zh-CN` ou `/language en`.

## Comandos comuns

| Caso de uso | Exemplo de comando | Descrição |
| --- | --- | --- |
| **TUI interativa** | `letcode` ou `letcode --tui` | Inicia a interface completa de terminal (padrão) |
| **REPL em linha** | `letcode --cli` ou `letcode repl` | Inicia a CLI leve baseada em linhas |
| **Processamento em lote** | `letcode -p "review git diff" --json` | Execução única de prompt com saída JSON em streaming |
| **Retomar sessão** | `letcode resume <session-id>` | Restaura o contexto da conversa e abre a TUI |
| **Servidor ACP** | `letcode acp` | Inicia o servidor stdio para Zed e outros editores |
| **Interface Web / PWA** | `letcode web --open` | Inicia o servidor HTTP/SSE com frontend Web/PWA embutido e pareamento por QR |
| **API HTTP / SSE** | `letcode serve` | Inicia o servidor HTTP/SSE headless para scripts e clientes próprios |
| **Validar configuração** | `letcode config validate` | Valida a sintaxe do `letcode.toml` e os parâmetros de modelo |
| **Verificar e atualizar** | `letcode update check`<br/>`letcode update` | Verifica lançamentos no GitHub e realiza atualização atômica |

Para opções detalhadas de linha de comando, consulte o [Guia de CLI e processamento em lote](../components/cli.md).

Digite `!git status` na TUI, no REPL ou na interface Web para executar um comando de shell diretamente. O resultado passa a fazer parte do contexto das mensagens seguintes. Consulte [comandos de shell](../help/en.md#run-shell-commands-directly).

## Documentação técnica

A documentação completa de arquitetura e componentes está disponível no [Índice de documentação técnica](../index.md). Para fluxos de testes de contribuidores e mantenedores, veja o [Guia de testes](../test/README.md) (em chinês).

## Dependências externas

Compilar a partir do código-fonte exige o toolchain Rust, e empacotar o frontend Web/PWA embutido exige também Node.js e `pnpm` (os binários pré-compilados de GitHub Releases já incluem os assets Web). Algumas ferramentas integradas também invocam programas externos quando disponíveis no `PATH`:

| Programa | Usado por | Requisito |
| --- | --- | --- |
| [`git`](https://git-scm.com/) | Ferramenta `git` e indicador de branch na TUI | Recomendado; apenas a ferramenta Git e o indicador de branch são afetados quando ausente |
| [`rg`](https://github.com/BurntSushi/ripgrep) | Busca rápida de texto `search__rg` | Recomendado; ferramentas de busca ficam indisponíveis quando ausente |
| [`ast-grep`](https://ast-grep.github.io/) | Análise AST `code__ast_search` e `code__ast_replace_preview` | Opcional; apenas as ferramentas AST ficam indisponíveis quando ausente |

`shell__exec` e servidores MCP locais dependem dos comandos do sistema invocados; `web__fetch` e servidores MCP remotos exigem acesso à rede.

## Licença

Licenciamento duplo sob MIT e Apache-2.0. Você pode usar, modificar ou distribuir este projeto sob qualquer uma das duas licenças:

- Licença MIT: veja [LICENSE-MIT](../../LICENSE-MIT)
- Licença Apache 2.0: veja [LICENSE-APACHE](../../LICENSE-APACHE)
