<h1 align="center">
  LetCode
</h1>

<p align="center">
  letcode는 Rust로 작성된 터미널 Agent입니다.
</p>

<p align="center">
  <a href="https://github.com/letr007/letcode/actions/workflows/test.yml"><img src="https://img.shields.io/github/actions/workflow/status/letr007/letcode/test.yml?branch=main&style=flat-square" alt="Test"></a>
  <a href="../../CHANGELOG.md"><img src="https://img.shields.io/badge/dynamic/regex?url=https%3A%2F%2Fraw.githubusercontent.com%2Fletr007%2Fletcode%2Fmain%2FCHANGELOG.md&amp;search=%5E%23%23%20%5C%5B%28%5B0-9%5D%2B%5C.%5B0-9%5D%2B%5C.%5B0-9%5D%2B%29%5C%5D&amp;replace=%241&amp;flags=m&amp;label=changelog&amp;color=informational&amp;style=flat-square" alt="Changelog"></a>
  <a href="../../LICENSE-MIT"><img src="https://img.shields.io/badge/license-MIT%20%7C%20Apache--2.0-blue?style=flat-square" alt="MIT License | Apache-2.0 License"></a>
</p>

<p align="center">
  <a href="../../README.md">简体中文</a> | <a href="README.en.md">English</a> | <a href="README.zh-TW.md">繁體中文</a> | <a href="README.ja.md">日本語</a> | 한국어 | <a href="README.es.md">Español</a> | <a href="README.fr.md">Français</a> | <a href="README.de.md">Deutsch</a> | <a href="README.pt-BR.md">Português</a> | <a href="README.ru.md">Русский</a>
</p>

![letcode 데모](../letcode-demo.gif)

letcode는 개발자 생산성을 위해 설계된 터미널 코딩 Agent입니다. Ratatui를 기반으로 대화형 터미널 사용자 인터페이스(TUI), 라인 기반 REPL CLI, 자동화된 단일 배치 처리, 내장형 표준 Agent Client Protocol(ACP) 서버, 그리고 Web/PWA 인터페이스가 내장된 HTTP/SSE 서버를 제공합니다.

## 주요 기능

- **다중 전문가 협업**: 6개의 내장 서브 에이전트(`explorer`, `fixer`, `oracle`, `designer`, `librarian`, `general`)가 경로 기반 잠금을 갖춘 동시성 풀로 조율됩니다. 기본 `expert` 모드는 부모 에이전트만 위임하며, 선택형 `swarm` 모드는 공유 트리 한도 내에서 재귀 위임과 동일 트리 세션 간 메시징을 지원합니다. 자세한 내용은 [서브 에이전트 문서](../components/subagents.md)를 참고하세요.
- **터미널 네이티브 리치 렌더링**: 외부 브라우저 없이 터미널 그리드에서 스트리밍 Markdown, LaTeX 수식, Mermaid 벡터 다이어그램(플로우차트, 시퀀스 다이어그램, 상태 다이어그램)을 네이티브로 렌더링합니다.
- **내장 Web/PWA 및 원격 서비스**: `letcode web` 또는 `letcode serve`로 HTTP/SSE API와 내장 SolidJS Web/PWA 프론트엔드를 실행할 수 있습니다. 다중 세션 동시 관리, 60초 일회용 QR 코드 페어링, 부모/서브 에이전트 승인 전달, 온라인 설정 편집, VAPID Web Push 알림을 지원합니다. 자세한 내용은 [서버 / Web 문서](../components/server.md)를 참고하세요.
- **네이티브 다중 프로토콜 지원**: OpenAI Responses, Chat Completions, Anthropic Messages 프로토콜을 네이티브로 지원하며, Responses의 전이중 WebSocket 스트리밍도 포함됩니다.
- **계층형 보안 및 권한 모델**: 4가지 동작 모드(`safe`, `default`, `auto`, `yolo`)와 세션 범위 권한 테이블, 파라미터 지문 검증을 제공합니다.
- **지능형 컨텍스트 압축 및 장기 메모리**: 내부 `historian` 전문가를 통한 3단계 증분 히스토리 압축과 워크스페이스 단위로 격리된 SQLite 기반 장기 프로젝트 메모리를 결합합니다.
- **확장 가능한 생태계**: 로컬 stdio 및 원격 HTTP 방식의 Model Context Protocol(MCP) 도구 서버를 지원하며, Zed 같은 최신 에디터와 원활하게 연동되는 네이티브 ACP 서버를 내장하고 있습니다.

## 빠른 시작

### 1. 설치

**방법 A: 사전 빌드된 바이너리(권장)**

[GitHub Releases](https://github.com/letr007/letcode/releases)에서 사용 중인 플랫폼용 압축 파일을 다운로드하세요. 릴리스에는 내장 Web/PWA 에셋이 포함되어 있으며 Linux x86-64/ARM64, macOS Intel/Apple Silicon, Windows x86-64/ARM64를 지원합니다. 압축을 해제한 뒤 `letcode` 바이너리를 `PATH`에 추가하세요.

**방법 B: 소스에서 빌드**

Rust 툴체인(1.85 이상 권장)이 설치되어 있는지 확인한 뒤 저장소 루트에서 실행하세요.

```sh
cargo install --path .
```

소스 빌드 시 내장 Web/PWA 프론트엔드를 포함하려면 먼저 Node.js와 `pnpm`으로 프론트엔드 에셋을 빌드해야 합니다.

```sh
pnpm --dir web install --frozen-lockfile
pnpm --dir web build
cargo install --path . --locked --features embed-web
```

**방법 C: npm**

Node.js 18+가 필요합니다. 패키지는 선택적 종속성을 통해 현재 플랫폼의 바이너리를 확인합니다.

```sh
npm install -g @letr/letcode
```

`npx @letr/letcode`는 전역 설치 없이 동일한 패키지를 실행합니다.

### 2. 설정

letcode는 `~/.config/letcode/letcode.toml`에서 설정을 불러옵니다. 최소 설정으로 이 파일을 생성하세요.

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

셸에서 API 키를 내보냅니다.

```sh
export OPENAI_API_KEY="your-api-key"
```

고급 설정(다중 프로바이더 라우팅, 서브 에이전트 모드, 타임아웃, 재시도, MCP 서비스, 클라이언트 위장 설정)은 [설정 참조 매뉴얼](../components/configuration.md)을 참고하세요.

### 3. 실행

아무 프로젝트 디렉터리에서 기본 터미널 인터페이스를 실행합니다.

```sh
letcode
```

TUI는 English(`en`)와 중국어 간체(`zh-CN`)를 지원합니다. `/language zh-CN` 또는 `/language en`으로 언어를 전환할 수 있습니다.

## 주요 명령어

| 용도 | 명령어 예시 | 설명 |
| --- | --- | --- |
| **대화형 TUI** | `letcode` 또는 `letcode --tui` | 전체 기능을 갖춘 터미널 인터페이스 실행(기본값) |
| **라인 REPL** | `letcode --cli` 또는 `letcode repl` | 가벼운 라인 기반 CLI 실행 |
| **배치 처리** | `letcode -p "review git diff" --json` | 단일 프롬프트를 실행하고 스트리밍 JSON 출력 후 종료 |
| **세션 재개** | `letcode resume <session-id>` | 대화 컨텍스트를 복원하고 TUI 열기 |
| **ACP 서버** | `letcode acp` | Zed 및 기타 에디터용 stdio 프로토콜 서버 시작 |
| **Web / PWA UI** | `letcode web --open` | 내장 Web/PWA 프론트엔드 및 QR 페어링과 함께 HTTP/SSE 서버 시작 |
| **HTTP / SSE API** | `letcode serve` | 스크립트 및 커스텀 클라이언트용 헤드리스 HTTP/SSE 서버 시작 |
| **설정 검증** | `letcode config validate` | `letcode.toml` 문법 및 모델 파라미터 검증 |
| **확인 및 업데이트** | `letcode update check`<br/>`letcode update` | GitHub 릴리스를 확인하고 제자리에서 원자적 업데이트 수행 |

자세한 CLI 옵션은 [CLI 및 배치 처리 가이드](../components/cli.md)를 참고하세요.

TUI, REPL, Web 입력란에 `!git status`를 입력하면 셸 명령을 직접 실행합니다. 실행 결과는 이후 대화 컨텍스트에 포함됩니다. 자세한 내용은 [셸 명령](../help/en.md#run-shell-commands-directly)을 참고하세요.

## 기술 문서

전체 아키텍처와 컴포넌트 문서는 [기술 문서 색인](../index.md)에서 확인할 수 있습니다. 기여자 및 유지관리자용 테스트 절차는 [테스트 가이드](../test/README.md)(중국어)를 참고하세요.

## 외부 의존성

소스에서 빌드하려면 Rust 툴체인이 필요하며, 내장 Web/PWA 프론트엔드를 번들링하려면 추가로 Node.js와 `pnpm`이 필요합니다(사전 빌드된 GitHub Releases에는 Web 에셋이 이미 포함되어 있습니다). 일부 내장 도구는 `PATH`에 있는 외부 프로그램을 호출합니다.

| 프로그램 | 사용처 | 요구 사항 |
| --- | --- | --- |
| [`git`](https://git-scm.com/) | `git` 도구 및 TUI 브랜치 표시기 | 권장. 없을 경우 Git 도구와 브랜치 표시기만 영향받음 |
| [`rg`](https://github.com/BurntSushi/ripgrep) | `search__rg` 고속 텍스트 검색 | 권장. 없을 경우 검색 도구 사용 불가 |
| [`ast-grep`](https://ast-grep.github.io/) | `code__ast_search` 및 `code__ast_replace_preview` AST 분석 | 선택 사항. 없을 경우 AST 도구만 사용 불가 |

`shell__exec`과 로컬 MCP 서버는 호출되는 시스템 명령어에 의존하며, `web__fetch`와 원격 MCP 서버는 네트워크 연결이 필요합니다.

## 라이선스

MIT 및 Apache-2.0 듀얼 라이선스입니다. 두 라이선스 중 하나를 선택해 사용, 수정 및 배포할 수 있습니다.

- MIT License: [LICENSE-MIT](../../LICENSE-MIT)
- Apache License 2.0: [LICENSE-APACHE](../../LICENSE-APACHE)
