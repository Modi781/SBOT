# ADR-0043：测试金字塔、属性/契约测试与关键路径覆盖率门禁

| 项目 | 内容 |
|---|---|
| 状态 | Accepted |
| 日期 | 2026-12-04 |
| 关联 | M1-O1、ADR-0041、ADR-0042、`docs/tech/TESTING.md`、`scripts/coverage.sh`、`.github/workflows/ci.yml` |

## 背景

M1-O1 要求“单元 + 集成 + E2E；关键路径覆盖率 ≥70%；属性测试覆盖状态机与幂等；
契约测试覆盖协议与 Provider”。仓库此前已有大量单元、集成、E2E、混沌、红队与
Provider 适配器测试，但缺少：

1. 对状态机/幂等这类“所有输入都必须成立”的不变量做生成式验证；
2. 可执行的覆盖率门禁与“关键路径”的书面边界；
3. 协议信封（JSON-RPC）的生成式契约测试；
4. 统一的测试分层文档与 flake 策略，避免测试数量增长后失去秩序。

## 决策

| 决策 | 内容 |
|---|---|
| 属性测试框架 | 使用 `proptest = "1"`（dev-dependency），不引入 `quickcheck` 或自定义生成器。失败时提交 proptest 生成的 `*.proptest-regressions` 回归文件。 |
| 状态机属性 | `crates/sbot-domain/tests/state_machines.rs` 穷举 `TaskState`、`RunState`、`ApprovalState`、`EmailDraftState`：终态无出边、禁止自迁移、非终态至少一个后继、`Pending` 可达全部审批终态、`to_task_state` 与文档一致；proptest 用任意状态序列沿转移表行走，断言不离开终态且 `can_transition_to` 纯/确定；每个状态做 `serde_json` 往返并固定 snake_case 线名。`MemorySessionMode` 穷举 `as_str` 与 recall/extraction 矩阵。 |
| 幂等属性 | Store 层生成任意 workspace/idempotency key/payload：首次插入 `inserted=true`，重复调用（换 id、换 payload）返回原 entry 且 `inserted=false`，跨 workspace 同 key 独立。Engine 层生成 5 个随机 key、每个 `create_task` 调用两次，断言返回相同 task/run id、store 中每个唯一 key 恰有一个任务。 |
| 协议契约 | `crates/sbot-protocol/tests/rpc_contract.rs` 用 proptest 生成任意 `RequestId`（字符串/数字/null）、方法名与 JSON 参数，断言 Request 往返保 id/method/params、success 响应只有 `result`、failure 响应只有 `error`、Push 无 id，并固定标准/应用错误码数值。`Option<Value>` 对 JSON `null` 的折叠被视为已知语义并在测试中显式归一化。 |
| Provider 契约 | 继续使用 `crates/sbot-model/src/*` 的现有适配器测试（OpenAI/Anthropic/Gemini/Responses/SSE/重试/熔断/用量解析），不复制一套跨 crate 契约框架；Gateway 的 `ModelProvider` trait 是唯一入口，Engine 测试统一使用 `MockProvider`。 |
| 关键路径定义 | 覆盖率只统计 `sbot-domain`、`sbot-store`、`sbot-policy`、`sbot-model`、`sbot-protocol`、`sbot-engine`。这六个 crate 承载状态机、持久化、策略、模型网关、协议与编排，是数据丢失/越权/任务卡死的主要风险面。 |
| 排除适配器 | `sbot-tools`、`sbot-channels`、`sbot-server`、`sbot-client`、`sbot-daemon`、`sbot-relay`、`sbot-watchdog`、`sbot-memory`、`apps/`、`packages/`、`xtask/` 不进入覆盖率门禁：它们大多是外部依赖/宿主/传输适配器，已有独立集成测试、E2E、chaos 或 node 测试；纳入会因环境分支稀释核心路径，且鼓励为“不可测适配器”写无意义断言。 |
| 阈值 | 关键路径行覆盖率 ≥70%，用 `cargo llvm-cov --fail-under-lines 70` 强制。阈值是防回退下限，不是目标；不追求 100%，因为错误分支、平台差异与外部适配器会带来低价值测试。 |
| CI | Ubuntu 单一 job 运行 `scripts/coverage.sh`：`llvm-tools-preview` + `taiki-e/install-action` 安装 `cargo-llvm-cov`，显式 `-p` 六个关键 crate，`--all-targets`，并用 `--ignore-filename-regex` 排除适配器/应用/registry 源码。CI 固定 70%，本地可用 `COVERAGE_MIN_LINES` 提高。 |
| 失败处理 | 覆盖率跌破 70% 时必须补关键路径测试；禁止下调阈值或扩大排除列表来“修复”。若短期无法达标，报告精确数字与阻塞点，不静默放宽。 |
| 测试分层文档 | 单元/集成/契约/属性/E2E/混沌/性能的入口、命令、flake 策略与新增测试约定记录在 `docs/tech/TESTING.md`；本 ADR 只记录决策与后果。 |
| 计划文件 | 不修改 `docs/plan/IMPLEMENTATION-PLAN.md`；由计划维护者统一勾选状态。 |

## 后果

- 状态机与幂等不变量由生成式测试持续验证；新增状态或改转移表会立即触发穷举
  断言，迫使作者明确终态/后继。
- JSON-RPC 信封与错误码形状被属性测试锁定；客户端/服务端不会各自漂移。
- 覆盖率门禁范围小、含义明确，运行时间可控；适配器 crate 仍由现有测试保护，
  但不因行覆盖数字阻塞 PR。
- 70% 只覆盖行，不覆盖分支与并发线性一致性；错误路径与竞态仍需定向测试，
  见 `docs/tech/TESTING.md` 的已知缺口。
- 首次运行需安装 `llvm-tools-preview` 与 `cargo-llvm-cov`；CI 增加一个 Ubuntu
  job 与约数分钟构建时间，三平台功能矩阵不变。
- proptest 增加少量依赖与编译时间；默认 256 用例适合 PR，回归文件会长期保留，
  需要定期检查是否仍对应有效不变量。
- 排除 `sbot-memory` 意味着记忆服务的纯函数/存储细节不进入 70% 数字；其行为由
  `crates/sbot-memory/tests/*` 与 engine 的 `memory_acceptance` 覆盖，若未来记忆
  成为关键路径核心，应在此 ADR 中修订范围并提高门禁。
