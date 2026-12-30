<h1 align="center"><picture><source media="(prefers-color-scheme: dark)" srcset="../letcode-dark.svg"><img src="../letcode-light.svg" alt="LetCode" width="204" height="36"></picture></h1>

<p align="center">
  작고 세심하게 설계한 터미널용 코딩 에이전트입니다.
</p>

<p align="center">
  <a href="https://github.com/letr007/letcode/actions/workflows/test.yml"><img src="https://img.shields.io/github/actions/workflow/status/letr007/letcode/test.yml?branch=main&style=flat-square" alt="Test"></a>
  <a href="../../CHANGELOG.md"><img src="https://img.shields.io/badge/dynamic/regex?url=https%3A%2F%2Fraw.githubusercontent.com%2Fletr007%2Fletcode%2Fmain%2FCHANGELOG.md&amp;search=%5E%23%23%20%5C%5B%28%5B0-9%5D%2B%5C.%5B0-9%5D%2B%5C.%5B0-9%5D%2B%29%5C%5D&amp;replace=%241&amp;flags=m&amp;label=changelog&amp;color=informational&amp;style=flat-square" alt="Changelog"></a>
  <a href="../../LICENSE"><img src="https://img.shields.io/badge/license-MITNC--1.0-blue?style=flat-square" alt="MIT + NO CLAUDE License (MITNC-1.0)"></a>
</p>

<p align="center">
  <a href="../../README.md">简体中文</a> | <a href="README.en.md">English</a> | <a href="README.zh-TW.md">繁體中文</a> | <a href="README.ja.md">日本語</a> | 한국어 | <a href="README.es.md">Español</a> | <a href="README.fr.md">Français</a> | <a href="README.de.md">Deutsch</a> | <a href="README.pt-BR.md">Português</a> | <a href="README.ru.md">Русский</a>
</p>

![LetCode 데모](../letcode-demo.gif)

Rust로 작성한 LetCode는 시작이 빠르고 시스템 자원을 적게 사용합니다. CLI, TUI, 웹 UI를 제공합니다.

## 빠른 시작

### 설치

npm으로 설치하려면 Node.js 18 이상이 필요합니다.

```sh
npm install -g @letr/letcode
```

전역으로 설치하지 않고 실행하려면 `npx @letr/letcode`를 사용하세요.

[GitHub Releases](https://github.com/letr007/letcode/releases)에서 Linux, macOS, Windows용 바이너리를 다운로드할 수도 있습니다. 압축을 풀고 실행 파일을 `PATH`에 등록된 디렉터리에 넣으세요.

<details>
<summary>소스에서 빌드하기</summary>

Rust를 설치한 후 저장소 루트에서 다음 명령을 실행하세요.

```sh
cargo install-local
```

웹 UI를 포함하려면 Node.js와 pnpm을 설치한 후 대신 아래 명령을 실행하세요.

```sh
pnpm --dir web install --frozen-lockfile
pnpm --dir web build
cargo install-local --features embed-web
```

</details>

### 처음 실행하기

프로젝트 디렉터리에서 `letcode`를 실행하면 터미널 UI가 열립니다. 브라우저에서 작업 공간을 열려면 `letcode web --open`을 실행하세요.

처음 실행할 때 화면 안내에 따라 기본 설정을 마치세요. 나머지 설정값은 대부분 LetCode가 자동으로 결정합니다.

터미널 UI에서 `/lang en`을 입력하면 영어로, `/lang zh-CN`을 입력하면 중국어 간체로 전환됩니다.

<details>
<summary>모델 직접 설정하기</summary>

`~/.config/letcode/letcode.toml` 파일을 만드세요. 아래는 OpenAI 예시입니다. 다른 제공업체는 [설정 가이드](../components/configuration.md)를 참고하세요.

```toml
#:schema https://raw.githubusercontent.com/letr007/letcode/main/letcode.schema.json

config_version = 1

[providers.openai]
base_url = "https://api.openai.com/v1"
api_key_env = "OPENAI_API_KEY"
model = "gpt-5.5"
protocol = "responses"
```

같은 터미널에서 API 키를 설정하고 LetCode를 실행하세요.

```sh
export OPENAI_API_KEY="your-api-key"
letcode
```

</details>

## 문서

[사용 가이드](../help/en.md) · [설정](../components/configuration.md) · [명령줄](../components/cli.md) · [웹 및 모바일](../components/server.md) · [권한](../components/permission.md) · [하위 에이전트](../components/subagents.md)

[Skills](../components/skills.md) · [MCP](../components/tools.md#mcp-外部工具扩展) · [ACP](../components/acp.md) · [기술 문서](../index.md) · [테스트 가이드](../test/README.md)

## 라이선스

#### [MIT + NO CLAUDE License (MITNC-1.0)](../../LICENSE)
