# 测试指南

项目测试分为单元测试、进程内集成测试和进程端到端测试。

## 环境要求

运行测试需要以下基础环境。

- Rust stable 工具链，包含 `rustfmt` 与 `clippy` 组件。
- 系统 `PATH` 中需安装 `git` 与 `rg`（ripgrep）。在 Linux 上可通过包管理器安装，在 Windows 上可通过包管理器（如 Chocolatey）安装。
- 运行 Web 前端测试或构建内嵌 Web 资源（`--features embed-web`）时，需安装 Node.js（CI 使用 22.x）与 `pnpm`。

## 完整验证命令

```sh
# 安装并验证 Web 前端（测试与构建 web/dist/）
pnpm --dir web install --frozen-lockfile
pnpm --dir web typecheck
pnpm --dir web test
pnpm --dir web build

# 代码格式检查
cargo fmt --check

# 代码静态检查（启用 embed-web 校验内嵌静态资源路径）
cargo clippy --locked --all-targets --features embed-web -- -D warnings

# 运行全量默认测试
cargo test --locked --features embed-web
```

不改动前端且未生成 `web/dist/` 时，可省略 `--features embed-web` 直接运行 `cargo clippy --locked --all-targets -- -D warnings` 与 `cargo test --locked`。

## 可选测试

脱敏模型测试和 HTTP MCP 服务发现测试默认跳过。运行前设置以下环境变量。

- `LETCODE_PII_MODEL_DIR` 指向本地模型目录，目录中包含 `model_int8.onnx`、`model_int8.onnx_data` 和 `tokenizer.json`。
- `MCP_TEST_URL` 指向提供至少一个工具的 HTTP MCP 测试服务。测试只获取工具目录。

```sh
cargo test --locked --features embed-web --bin letcode -- --ignored --test-threads=1
```

## 测试分层与入口

项目在 `.cargo/config.toml` 中配置了三个测试别名。

| 层级 | 运行命令 | 实际执行与选集 | 验证范围 |
| --- | --- | --- | --- |
| 单元测试 | `cargo test-unit` | `test --locked --bin letcode -- --skip integration_tests::` | 解析、协议映射、状态迁移、渲染与局部单组件行为 |
| 进程内集成测试 | `cargo test-integration` | `test --locked --bin letcode integration_tests::` | 会话编排、工具调用、权限管控、日志提交与传输流协作 |
| 进程端到端测试 | `cargo test-e2e` | `test --locked --test cli` | 二进制命令行参数、配置加载、真实工具执行、进程生命周期与重启恢复 |

`test-unit` 与 `test-integration` 针对同一个二进制测试 target（`--bin letcode`），通过 libtest 名称是否包含 `integration_tests::` 子串划分选集，编译不隔离。`test-e2e` 执行 `tests/cli.rs` 编译生成的独立二进制。

## 代码组织

- Rust 进程内测试放在 `tests/internal/`，目录与 `src/` 的模块路径对应。
- `tests/cli.rs` 验证命令行程序，`tests/server_worker_tests.rs` 验证工作进程。
- Web 前端测试放在 `web/tests/`，通过 `pnpm --dir web test` 运行。

进程内测试文件按所属单元命名，如 `engine_tests.rs` 和 `restore_integration_tests.rs`。源码模块通过 `#[cfg(test)]` 和 `#[path = "..."]` 加载测试。测试随 `--bin letcode` 编译，可以访问模块的私有实现。`test-unit` 和 `test-integration` 按测试名称中的 `integration_tests::` 区分用例。

## 定向运行

libtest 仅支持名称子串匹配，不支持通配符。

```sh
# 进程内测试（匹配完整名称中包含指定子串的测试）
cargo test --locked --bin letcode '<完整测试名中的连续片段>'

# 进程端到端测试
cargo test --locked --test cli '<完整测试名中的连续片段>'
cargo test --locked --test server_worker_tests '<完整测试名中的连续片段>'
```

## 确定性与隔离

端到端测试使用临时目录隔离 `HOME`、配置路径、工作区与会话存储，不读取用户本地配置。测试通过 Cargo 提供的环境变量 `CARGO_BIN_EXE_letcode` 获取已编译的可执行文件路径，拉起独立子进程。模型交互由本地 HTTP 或 TCP 模拟服务接管，不调用外部商业模型接口。

纯状态逻辑优先使用显式时间输入或 Tokio 虚拟时间。端到端测试中的真实 TCP 监听、子进程通信与操作系统文件锁依赖系统真实时钟，由显式超时防止挂起。

## 新增测试

- 单组件本地逻辑（含单组件本地文件操作）与私有逻辑的单元测试，补充在 `tests/internal/<模块>/` 下，由对应源码模块挂载。
- 跨模块协作与多组件持久化等进程内集成测试，同样补充在 `tests/internal/<模块>/` 下，测试名称需包含 `integration_tests::`。
- 命令行程序的参数、退出码和重启恢复用例放在 `tests/cli.rs`。工作进程隔离和恢复用例放在 `tests/server_worker_tests.rs`。
- Web 前端状态与事件流逻辑测试，补充在 `web/tests/`。
- 基于现有可见性编写测试，不为测试暴露新的公开接口，不引入额外测试框架。
