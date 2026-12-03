# 性能基线、预算与冒烟门禁

| 项目 | 内容 |
|---|---|
| 状态 | M1-O3 已实现 |
| 日期 | 2026-12-04 |
| 关联 | [M1-O3](../plan/IMPLEMENTATION-PLAN.md) · [ADR-0041](../adr/0041-performance-gates.md) · `xtask load-bench` · `scripts/perf-smoke.sh` |

本文记录 M1-O3 的性能场景、预算、运行方式与已知边界。所有数字都是**当前机器的
墙钟时间**，用于发现数量级回归，不作为跨机器的精确基准。

## 1. 目标场景

| 场景 | 目标 | 测量位置 |
|---|---|---|
| 事件回放 | 10 万事件可追加、回放、重建投影 | `xtask replay-bench`（真实临时 SQLite 文件） |
| 时间线 | 1000 条事件可合并、排序、截断，处理不卡顿 | Web `logic.mjs` 纯 reducer + `node --test` |
| 并发运行 | 4 个 Run 同时启动并全部 Done | `xtask load-bench` 的 `concurrent_runs` |
| 入站触发器 | ≥ 1000 triggers/min | `xtask load-bench` 的 `inbound_triggers` |
| 远程重连 | 首次重连延迟 < 2s | `backoffDelay` 单元测试 |
| 审批端到端 | 创建 → 待审批 → 批准 → Done < 5s | `xtask load-bench` 的 `approval_e2e` |

## 2. 工具与测量内容

### 2.1 `xtask replay-bench`

- 在 `tempfile` 临时目录中打开真实 SQLite store，追加 N 条合成生命周期事件
  （`task_created`、`run_started`、状态变化、报告、完成等 7 步一组）。
- 记录每次 `append_event` 的耗时（p50/p95/max），随后 `replay_workspace_batched`
  回放全部事件，再 `rebuild_task_projections` 重建 Task/Run 投影。
- 覆盖 store、事件编码、批处理与投影逻辑；不启动 Engine、不调用模型。
- 默认 `--events 100000 --batch 1000`。

### 2.2 `xtask load-bench`

全部场景使用 `Store::open_in_memory()`、临时 workspace 目录、`ToolRegistry::builtin()`、
默认策略与默认 `MemoryService`，模型由 Mock Provider 提供，**不访问网络、不读取
真实模型密钥、没有真实模型延迟**。

- `concurrent_runs`：创建 N 个任务（默认 4），每个 Run 由脚本化 `MockProvider`
  立即返回一段最终文本；并发等待所有任务进入 `Done`，统计总墙钟以及每个 Run
  从开始创建到 Done 的 p50/max。Engine 并发度与 Provider 并发上限都至少为 N，
  避免 mock 队列把测量变成串行。
- `inbound_triggers`：按顺序提交 N 条入站事件（默认 1000），每条使用独立线程和
  唯一 external id；自定义 Router Provider 始终返回
  `{"decision":"ignore"}`，因此**不创建任务、不启动 worker**。该场景测量的是
  “入站校验 + 线程/触发器持久化 + router 判定 + 审计”这条摄取路径，并断言没有
  任务被创建。吞吐按 `count / elapsed` 折算为每分钟。
- `approval_e2e`：脚本化模型先发起一次 `shell.exec`（R2）工具调用，等待 Engine
  生成待审批记录，随后以 `ApprovalDecision::Approve` 批准，等待任务 Done。计时
  从调用 `create_task` 开始，到轮询观察到任务 Done 为止；包含审批等待、工具执行
  与第二次模型回复。工具命令为无副作用的 `echo load-bench`。

`load-bench` 输出一行 JSON，包含各场景的 `count`、`elapsed_ms`、`p50_ms`、
`max_ms`（触发器场景另有 `throughput_per_min`、`tasks_spawned`）、`budget_ms`、
`pass`/`status`，顶层给出整体的 `pass`/`status`。默认只报告；加 `--enforce` 后
任一预算超限则以非零状态退出。

### 2.3 Web 重连与时间线

- `backoffDelay(attempt)` 的首次重连延迟（attempt 0）在最大正向抖动下仍小于
  2000ms；测试同时验证延迟随 attempt 单调不减、最终封顶在 `max`（15s）。
- `applyEventsToState` 用 1000 条混合事件（文本增量、工具调用、状态变化）驱动
  现有 push reducer，断言时间线按 `seq` 升序、达到 `MAX_TIMELINE = 1000` 上限，
  且再追加一条时只淘汰最旧事件、保留最新 1000 条。测试使用 500ms 的宽松上限，
  只防止数量级退化，不校验微秒级性能。
- `mergeTaskEvents` 额外用 1050 条乱序事件验证一次合并的顺序与截断。

## 3. 默认预算

| 指标 | 默认预算 | 可覆盖方式 |
|---|---|---|
| 并发 4 个 Run 全部 Done | 10,000 ms | `--max-runs-ms` 或 `MAX_RUNS_MS` |
| 1000 条入站触发器 | 60,000 ms（≈1000/min） | `--max-triggers-ms` 或 `MAX_TRIGGERS_MS` |
| 审批端到端 | 5,000 ms | `--max-approval-ms` 或 `MAX_APPROVAL_MS` |
| 首次重连退避 | < 2,000 ms | 固定断言 |
| 1000 条时间线 reducer | < 500 ms | 固定断言（宽松上限） |
| 10 万事件回放 | 无强制预算 | 报告 append p50/p95/max、回放与重建耗时 |

预算刻意宽松：CI runner 与开发机差异大，M1 阶段的目标是阻止数量级回归，而不是
做微基准排名。真实模型延迟、网络 RTT、TLS/隧道握手和 UI 渲染不在这些预算内。

## 4. 运行方式

```bash
# 仅报告，不因超预算失败
cargo run -p xtask -- load-bench --runs 4 --triggers 1000

# 强制预算
cargo run -p xtask -- load-bench --runs 4 --triggers 1000 --enforce

# 调整预算
MAX_TRIGGERS_MS=180000 cargo run -p xtask -- load-bench --enforce

# 10 万事件回放
cargo run --release -p xtask -- replay-bench --events 100000

# 完整性能冒烟（release 构建 + 回放 + load-bench --enforce）
scripts/perf-smoke.sh

# 复用已构建的 release 二进制
SBOT_SKIP_BUILD=1 scripts/perf-smoke.sh

# 只跑 Web 侧时间线与重连检查
node --test crates/sbot-server/web/logic.test.mjs
```

减少规模做本机验证：

```bash
cargo run -p xtask -- load-bench --runs 4 --triggers 200
```

本机参考值（2026-12-04，开发容器；release 为 `scripts/perf-smoke.sh` 全量运行，
debug 为 `cargo run -p xtask -- load-bench`）：

| 场景 | 规模 | 耗时 |
|---|---|---|
| `replay-bench` append p50/p95/max | 100k 事件 | 0.019 / 0.039 / 28.2 ms |
| `replay-bench` replay | 100k 事件 | 251 ms |
| `replay-bench` projection rebuild | 14,286 tasks/runs | 644 ms |
| `concurrent_runs`（release） | 4 runs | 10.2 ms |
| `inbound_triggers`（release） | 1000 triggers | 242.8 ms（≈247,000/min） |
| `approval_e2e`（release） | 1 | 11.3 ms |
| `concurrent_runs`（debug） | 4 runs | 18.3 ms |
| `inbound_triggers`（debug） | 200 triggers | 104.8 ms（≈114,000/min） |
| `approval_e2e`（debug） | 1 | 11.1 ms |

这些数字只用于说明场景可以运行；CI 的门禁预算远高于它们。

## 5. 已知边界

- **Mock 模型**：Provider 立即返回，不包含真实首 token 延迟、限流、重试、网络
  抖动或 Provider 并发排队。`load-bench` 测的是 Engine 调度、store、策略、审批
  状态机与工具路径的本地开销。
- **内存数据库**：`load-bench` 使用 in-memory SQLite；`replay-bench` 才覆盖真实
  文件 I/O。两者不能互相替代。
- **触发器不落地任务**：`inbound_triggers` 故意让 Router 忽略全部消息，因此不测
  量“1000 个任务同时执行”；那属于并发运行与容量测试的范畴。这样 1k/min 的
  指标只反映摄取和路由，不受 worker 数量影响。
- **审批路径在进程内**：审批由同一个 Engine 实例直接响应，不包含 WebSocket/
  HTTP 往返、用户阅读时间和 UI 渲染。远程审批的真实端到端时间会更高。
- **重连是退避函数测试**：`backoffDelay` 只验证首次重试 < 2s，不启动真实隧道。
  隧道/网络恢复时间受 DNS、TLS、Cloudflare 等外部因素影响，见 ADR-0039。
- **单机、非浸泡**：不覆盖长时间运行的内存增长、SQLite 锁竞争、磁盘写满等；
  这些由混沌/故障注入与资源预算检查单独覆盖。
- **CI 抖动**：共享 runner 的 CPU/IO 噪声可能导致偶发超预算，因此 perf 任务
  不放在每个 PR 上；预算也留有很大余量。

## 6. CI 策略

- `.github/workflows/ci.yml` 新增 `perf` 任务，仅在 **push 到 main** 或手动
  `workflow_dispatch` 时运行，不在 PR 上运行。
- `perf` 在 ubuntu 上构建 release `xtask`，先跑 10 万事件 `replay-bench`，再跑
  `load-bench --enforce`；通过 `MAX_RUNS_MS=30000`、`MAX_TRIGGERS_MS=180000`、
  `MAX_APPROVAL_MS=15000` 放宽预算。
- PR 仍然运行 `web` 任务里的 Node 测试，包含首次重连 <2s 与 1000 条时间线的
  宽松上限检查；这些测试是纯函数、无网络，适合每次提交执行。
- 需要临时跳过构建时使用 `SBOT_SKIP_BUILD=1`；二进制路径可用
  `SBOT_XTASK_BIN` 覆盖。
