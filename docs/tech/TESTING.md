# 测试金字塔与覆盖率策略（M1-O1）

| 项目 | 内容 |
|---|---|
| 状态 | M1-O1 已实现 |
| 日期 | 2026-12-04 |
| 关联 | [M1-O1](../plan/IMPLEMENTATION-PLAN.md) · [ADR-0043](../adr/0043-test-pyramid-and-coverage.md) · [ADR-0042](../adr/0042-chaos-fault-injection.md) · [ADR-0041](../adr/0041-performance-gates.md) · `scripts/coverage.sh` · `.github/workflows/ci.yml` |

本文定义 SBOT 的测试分层、关键路径、覆盖率门禁、属性/契约测试约定与不稳定
测试（flake）处理策略。目标是让每个 PR 都能用一条命令复现 CI 的核心验证，并
让“哪些代码必须被测到”有明确边界，而不是追求 100% 数字。

## 1. 测试金字塔

| 层级 | 范围 | 位置 | 默认命令 | 特点 |
|---|---|---|---|---|
| 单元 | 纯函数、编解码、状态机、策略匹配、Gateway 重试/熔断、Provider 适配器解析 | 各 crate 的 `src/**/mod tests` | `cargo test -p <crate>` | 快、无网络、无固定端口；每个模块自带 fixture |
| 集成 | 真实 SQLite store + Engine + 内置工具 + 默认策略，模型用 Mock Provider | `crates/sbot-engine/tests/engine_flow.rs`、`router.rs`、`attention_acceptance.rs`、`credentials.rs`、`crates/sbot-store/src/tests.rs` | `cargo test -p sbot-engine --test engine_flow` 等 | 覆盖任务生命周期、审批、记忆、上下文包、设备与路由 |
| 契约 | 协议信封、Provider 线格式、错误码、方法名 | `crates/sbot-protocol/tests/rpc_contract.rs`、`crates/sbot-domain/tests/wire_contract.rs`、`crates/sbot-model/src/*.rs` 的单测 | `cargo test -p sbot-protocol`、`cargo test -p sbot-model` | 固定对外形状；不允许客户端/服务端各写一套 |
| 属性 | 状态机不变量、幂等、序列化往返 | `crates/sbot-domain/tests/state_machines.rs`、`crates/sbot-store/tests/outbox_idempotency.rs`、`crates/sbot-engine/tests/engine_flow.rs` 的 proptest | `cargo test -p sbot-domain -p sbot-store -p sbot-engine` | 生成任意输入，验证“永远成立”的性质 |
| E2E | WebSocket/HTTP 全栈、TLS/配对、隧道、Web 静态资源、CLI 打通 | `crates/sbot-server/tests/full_stack.rs`、`rpc.rs`、`security_acceptance.rs`、`tunnel_named.rs`、`outbox.rs`、`crates/sbot-client/tests/` | `cargo test -p sbot-server -p sbot-client` | 真实监听端口/子进程替身；不访问真实外网 |
| 混沌 | 崩溃恢复、设备掉线、模型 429/挂起、数据库锁、磁盘满、重复/乱序 | `crates/sbot-engine/tests/chaos.rs`；映射见 [CHAOS.md](CHAOS.md) | `cargo test -p sbot-engine --test chaos` | 进程内故障注入，毫秒级超时，目标 <30s |
| 性能 | 10 万事件回放、4 并发 Run、1k triggers/min、审批 E2E、Web 时间线 | `xtask replay-bench` / `xtask load-bench`、`scripts/perf-smoke.sh` | `scripts/perf-smoke.sh` | 只防数量级回归；预算见 [PERFORMANCE.md](PERFORMANCE.md) |

安全红队（`crates/sbot-engine/tests/red_team.rs`）与记忆验收
（`memory_acceptance.rs`）属于“集成 + 契约”的专项切片，随
`cargo test -p sbot-engine` 一起运行。前端逻辑使用
`node --test crates/sbot-server/web/logic.test.mjs` 与 `packages/ui-core` 的
node 测试，不进入 Rust 覆盖率统计。

## 2. 关键路径与覆盖率门禁

### 2.1 关键路径定义

覆盖率门禁只统计以下六个 crate 的**行覆盖率**：

| crate | 职责 |
|---|---|
| `sbot-domain` | ID、实体、状态机、事件类型、校验 |
| `sbot-store` | SQLite 事件日志、投影、outbox、记忆版本、迁移 |
| `sbot-policy` | 风险等级、审批/自动执行判定 |
| `sbot-model` | Gateway、重试/熔断、Provider 协议适配 |
| `sbot-protocol` | JSON-RPC 2.0 信封、方法名、推送 |
| `sbot-engine` | 任务/Run 编排、审批、记忆注入、恢复 |

以下 crate/目录**不进入**门禁：

| 排除项 | 原因 |
|---|---|
| `sbot-tools`、`sbot-channels` | 外部工具/IMAP 等适配器，已有独立集成测试（`crates/sbot-tools/tests/*`、`crates/sbot-channels/tests/imap.rs`），大量分支依赖宿主能力，纳入会稀释核心路径 |
| `sbot-server`、`sbot-client`、`sbot-daemon` | 传输/进程壳；由 E2E、全栈与安全验收测试覆盖 |
| `sbot-relay`、`sbot-watchdog`、`sbot-memory` | 独立服务/监督器/记忆服务；`sbot-memory` 有自己的 `tests/*`，记忆行为另由 engine 的 `memory_acceptance` 覆盖 |
| `apps/`、`packages/`、`xtask/` | CLI 壳、共享 UI、构建工具；UI 用 node 测试，CLI 由 E2E 冒烟覆盖 |

门禁阈值为**关键路径行覆盖率 ≥70%**。这是下限而非目标：新增核心逻辑应附带
针对性测试；如果覆盖率跌破 70%，正确做法是补测试，不是调低阈值或扩大排除
列表。

### 2.2 本地运行

```bash
rustup component add llvm-tools-preview
cargo install cargo-llvm-cov
scripts/coverage.sh
```

脚本行为：

- 缺少 `cargo-llvm-cov` 或 `llvm-tools-preview` 时打印安装命令并以退出码 2 失败；
- 显式使用 `-p sbot-domain -p sbot-store -p sbot-policy -p sbot-model -p sbot-protocol -p sbot-engine --all-targets`，
  只测量关键 crate 及其测试目标；
- 使用 `--ignore-filename-regex` 排除适配器 crate、`apps/`、`packages/`、
  `xtask/`、registry 与 rustlib 源码；
- 使用 `--fail-under-lines 70`，低于阈值返回非零；可通过
  `COVERAGE_MIN_LINES` 临时提高（CI 固定 70，不下调）；
- 输出 llvm-cov 的文件级/汇总表；`COVERAGE_VERBOSE=1` 追加未覆盖行。

### 2.3 CI

`.github/workflows/ci.yml` 的 `coverage` job 在 Ubuntu 上运行：安装
`llvm-tools-preview`、用 `taiki-e/install-action` 安装 `cargo-llvm-cov`，然后执行
`scripts/coverage.sh`。覆盖率门禁只在 Ubuntu 跑一次，避免 macOS/Windows 的
llvm 工具链差异与额外耗时；三平台仍执行 fmt/clippy/test 矩阵。

## 3. 属性测试（proptest）

属性测试使用 `proptest = "1"`（dev-dependency），默认 256 个用例；失败时
proptest 会收缩到最小输入，并把种子写入测试旁的
`*.proptest-regressions` 文件。回归文件应随修复一起提交，防止同一输入再次
退化。

### 3.1 状态机

`crates/sbot-domain/tests/state_machines.rs` 覆盖
`TaskState`、`RunState`、`ApprovalState`、`EmailDraftState`、
`MemorySessionMode`：

- 穷举断言：终态没有出边；任何状态都不允许自迁移；每个非终态至少有一个合法
  后继；`ApprovalState::Pending` 可到达全部终态决策，`to_task_state` 映射与文档
  一致（`Approved → Running`，`Rejected/Expired → WaitingInput`，
  `Revoked/Pending → None`）；
- proptest：生成任意状态序列并沿转移表行走，断言不会离开终态；
  `can_transition_to` 对相同输入重复调用结果一致（纯函数）；
- 每个状态经 `serde_json` 往返，并固定 snake_case 线名，防止重命名破坏持久化
  事件与协议。

`MemorySessionMode` 不是转移表，测试穷举其 `as_str`、`allows_recall`、
`allows_extraction` 矩阵与默认值。

### 3.2 幂等

- Store：`crates/sbot-store/tests/outbox_idempotency.rs` 生成任意
  `(workspace, idempotency_key, payload)`；首次 `enqueue_outbox` 返回
  `inserted=true`，重复调用（即使换 id、换 payload）返回原 entry 且
  `inserted=false`；同一 key 在不同 workspace 是两条独立记录。
- Engine：`crates/sbot-engine/tests/engine_flow.rs::create_task_is_idempotent_for_arbitrary_keys`
  生成 5 个随机 key，每个 `create_task` 调用两次；两次返回相同 task/run id，
  store 中任务数与唯一 key 数一致，且 task id 无重复。

### 3.3 协议契约

`crates/sbot-protocol/tests/rpc_contract.rs` 生成任意 `RequestId`（字符串/数字/
null）、方法名与 JSON 参数：

- `Request` 序列化/反序列化后 id、method、params 与 `jsonrpc="2.0"` 保持不变；
- `Response::success` 的线上 JSON 只有 `result`，`Response::failure` 只有
  `error`，id 保持不变；
- `Push` 没有 `id`；
- 固定 JSON-RPC 标准错误码与应用错误码数值。

已知边界：`result`/`error.data` 使用 `Option<Value>`，JSON `null` 与“字段缺失”
在反序列化时都得到 `None`；属性测试按该语义归一化，成功响应序列化仍保留
`"result":null`。

## 4. 如何新增测试

1. **先选层级**：纯逻辑放 `src` 单测；跨 crate/真实 SQLite 放 `tests/` 集成；
   对外协议形状放契约测试；只依赖“永远成立”的规则用属性测试；完整网络路径放
   `sbot-server/tests`。
2. **命名**：测试名描述行为（`terminal_task_states_never_transition`），不写
   `test_foo`；一个测试只验证一个不变量。
3. **确定性**：不访问真实网络、不读真实密钥、不依赖系统时间差；模型一律用
   `MockProvider` 或自定义 `ModelProvider`；等待使用 20ms 轮询 + 上限
   （见 `chaos.rs`），不用裸 `sleep` 猜测时序。
4. **属性测试**：只断言不变量，不复制实现。生成器优先使用
   `prop::sample::select`（枚举）与有界集合/字符串，避免超大输入拖慢 CI；
   失败后把 proptest 生成的回归文件一并提交。
5. **覆盖率**：新增 `sbot-domain/store/policy/model/protocol/engine` 分支时，
   至少补一个直接命中该分支的单测；把覆盖率从 70% 往上推，而不是维持擦线。
6. **临时资源**：SQLite 用 `Store::open_in_memory()` 或 `tempfile::TempDir`；
   端口用 `127.0.0.1:0`；子进程替身放 `tests/` fixture 中并设置超时。

## 5. Flake 策略

- 所有测试必须可在无网络、无外部服务的环境重复运行；CI 失败先按真实缺陷处理，
  不允许用 `retry` 掩盖。
- 时间相关断言只用宽松上限（数量级），不用精确延迟；需要超时的场景显式配置
  毫秒级参数（如 `run_timeout=300ms`）。
- 并发测试使用轮询 + 明确 deadline；禁止 `sleep` 后直接断言。
- proptest 默认用例数适合 PR；若新增属性测试明显变慢，降低该测试的 `cases`
  而不是关闭它。
- 若确认为环境相关的 flake，记录 issue、给出复现命令，并在修复前用 `#[ignore]`
  加原因；禁止静默删除断言。
- 性能门禁与功能门禁分离：性能只在 main push / 手动触发运行，避免共享 runner
  抖动阻塞 PR。

## 6. 常用命令

```bash
# 全量（CI check job 同款）
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace --all-targets

# 关键路径（本次门禁）
cargo test -p sbot-domain -p sbot-store -p sbot-protocol
cargo test -p sbot-engine --test engine_flow
cargo test -p sbot-engine --test chaos
cargo test -p sbot-engine --test red_team
cargo test -p sbot-engine --test memory_acceptance
cargo test -p sbot-server --test full_stack

# 覆盖率和性能
scripts/coverage.sh
scripts/perf-smoke.sh

# 前端逻辑
node --test crates/sbot-server/web/logic.test.mjs
```

## 7. 覆盖率基线（本机实测）

2026-12-04 在 WSL2（rustc 1.99.1、cargo-llvm-cov 0.9.2）执行
`scripts/coverage.sh`，`--fail-under-lines 70` 通过：

| 范围 | 行覆盖 | 函数覆盖 |
|---|---:|---:|
| 关键路径总计 | **88.80%**（17710/19944） | 81.60%（1716/2103） |
| `sbot-domain` | 96.28%（569/591） | 93.48%（86/92） |
| `sbot-store` | 90.13%（5048/5601） | 88.85%（542/610） |
| `sbot-policy` | 97.22%（1121/1153） | 91.67%（99/108） |
| `sbot-model` | 84.88%（4636/5462） | 70.14%（411/586） |
| `sbot-protocol` | 95.17%（611/642） | 84.78%（39/46） |
| `sbot-engine` | 88.14%（5725/6495） | 81.54%（539/661） |

数字来自 `cargo llvm-cov` 的行/函数汇总；`--ignore-filename-regex` 排除了
engine 依赖的 `sbot-tools`/`sbot-channels`/`sbot-memory`/`sbot-watchdog` 等适配器
源码以及 registry/rustlib。同一次改动连续运行时，异步 engine 测试会带来约 0.1 个百分点内的行数波动
（实测 88.80%–88.82%）；不同机器与工具链版本也可能有小幅差异，CI 以同样的
70% 阈值判定。

## 8. 已知缺口

- 覆盖率只统计行，不统计分支；复杂的早退/错误分支可能有行覆盖但无行为断言，
  仍需针对错误路径写显式测试。
- UI/前端、CLI 壳、工具/通道适配器不进入 70% 门禁；它们由各自的 node 测试、
  E2E 冒烟与集成测试覆盖。
- 属性测试验证状态机与幂等不变量，不证明并发线性一致性；并发由
  `engine_flow`、`router`、`chaos` 的定向测试覆盖。
- 混沌测试是进程内注入，不等价于真实断电、内核 OOM、网络分区演练；这些保留
  为发布前手工项（见 [CHAOS.md](CHAOS.md)）。
