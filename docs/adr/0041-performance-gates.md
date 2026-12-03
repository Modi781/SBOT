# ADR-0041：性能冒烟门禁（load-bench、报告/强制与 CI 调度）

| 项目 | 内容 |
|---|---|
| 状态 | Accepted |
| 日期 | 2026-12-04 |
| 关联 | M1-O3、ADR-0017、ADR-0034、ADR-0039、`xtask/src/main.rs`、`scripts/perf-smoke.sh`、`docs/tech/PERFORMANCE.md` |

## 背景

M1-O3 要求覆盖 1000 条时间线、10 万事件、4 并发运行、1k triggers/min、远程
重连 <2s、审批端到端 <5s。仓库已有 `xtask replay-bench`（真实 SQLite 文件的
10 万事件追加/回放/投影重建）以及 Web `logic.mjs` 的纯函数测试，但缺少：

1. 用真实 Engine、默认策略、内置工具和审批状态机测并发与端到端延迟的入口；
2. 可重复、无网络的入站触发器吞吐测量；
3. 统一的 PASS/FAIL 预算报告与 CI 调度；
4. 明确的“测了什么、没测什么”文档。

## 决策

| 决策 | 内容 |
|---|---|
| 基准入口 | 扩展 `xtask`，新增 `load-bench` 子命令，固定三个场景：`concurrent_runs`、`inbound_triggers`、`approval_e2e`；10 万事件继续由 `replay-bench` 覆盖。两者都输出单行 JSON，便于人工与脚本消费。 |
| 隔离范围 | `load-bench` 使用 in-memory SQLite、临时 workspace 目录、`ToolRegistry::builtin()`、`PolicyEngine::from_default_toml()`、默认 `MemoryService` 和脚本化 Mock Provider。不访问网络、不读取真实密钥、不包含真实模型延迟。`replay-bench` 保留真实临时文件，覆盖文件 I/O。 |
| 并发运行定义 | 默认 4 个任务；Engine 并发度与 Provider 并发上限都不低于任务数。所有 Run 由 Mock Provider 立即返回最终文本，测量从第一个任务创建到最后一个任务 Done 的墙钟，并记录每个 Run 的 p50/max。 |
| 触发器定义 | 默认 1000 条入站事件，每条使用独立线程与唯一 external id；自定义 Router Provider 固定返回 `{"decision":"ignore"}`，因此不创建任务、不启动 worker。断言 `tasks_spawned=0`，吞吐折算为每分钟。这样 1k/min 只衡量摄取 + router，不受 worker 容量影响；并发执行能力由 `concurrent_runs` 单独覆盖。 |
| 审批定义 | 脚本化模型先发出一次 `shell.exec`（R2）调用，等待 Pending 审批后以 `Approve` 批准，再等待任务 Done。计时从 `create_task` 到观察到 Done，包含审批等待、工具执行和第二次模型回复；命令为无副作用的 `echo load-bench`。 |
| 默认预算 | 并发运行 10,000 ms；1000 条触发器 60,000 ms（≈1000/min）；审批端到端 5,000 ms。可通过 `--max-runs-ms`/`MAX_RUNS_MS`、`--max-triggers-ms`/`MAX_TRIGGERS_MS`、`--max-approval-ms`/`MAX_APPROVAL_MS` 覆盖。预算按数量级回归设计，远高于本机实测。 |
| Web 预算 | 首次重连退避在最大正向抖动下仍 < 2,000 ms；1000 条事件通过 `applyEventsToState` 的纯 reducer 处理 < 500 ms（宽松上限），并断言按 `seq` 升序与 `MAX_TIMELINE = 1000` 截断。只防数量级退化，不做微基准。 |
| 报告与强制 | `load-bench` 默认只打印 JSON 和人类可读摘要，超预算也以 0 退出；`--enforce` 时任一预算超限或场景失败则非零退出。`scripts/perf-smoke.sh` 固定使用 `--enforce`，作为发布前/主干门禁。 |
| CI 调度 | `ci.yml` 新增 `perf` 任务，仅在 push 到 main 或 `workflow_dispatch` 运行，不在 PR 上运行，避免共享 runner 抖动造成误报。CI 使用更宽松的预算（30s / 180s / 15s）。PR 仍运行 Web 纯函数测试（含 1000 条时间线与首次退避 <2s）。 |
| 跳过构建 | `perf-smoke.sh` 支持 `SBOT_SKIP_BUILD=1` 复用 `target/release/xtask`，并支持 `SBOT_XTASK_BIN`、`SBOT_EVENTS`、`SBOT_RUNS`、`SBOT_TRIGGERS` 调整规模，便于本机定位。 |
| 不做 | 不测量真实 Provider 首 token/重试/限流、真实网络/TLS/隧道恢复、WebSocket/HTTP 审批往返、UI 帧率/滚动、长时间浸泡、磁盘写满与锁竞争。重连预算用 `backoffDelay` 纯函数作为代理；隧道与网络恢复见 ADR-0039，资源占用见 ADR-0034。 |

## 后果

- M1-O3 的六个指标都有可执行入口：`replay-bench`（10 万事件）、Web Node 测试
  （1000 条时间线、首次重连 <2s）、`load-bench`（4 并发运行、1k triggers/min、
  审批 <5s）。
- 基准完全本地、无网络依赖，开发者与 CI 都能重复运行；失败时能直接区分场景
  （JSON 中每个场景独立 `pass`/`budget_ms`）并调整预算。
- 默认非强制使日常 `cargo test` 与手工探查不会因机器抖动变红；发布前通过
  `scripts/perf-smoke.sh` 显式强制。
- 触发器场景不创建任务，避免 1000 个任务把测量变成 worker 容量测试；代价是
  1k/min 指标不覆盖“任务实际执行”的吞吐，需要结合 `concurrent_runs` 与后续
  容量测试解读。
- Mock Provider 与内存 store 使数字偏乐观；文档明确其只反映 Engine 本地调度、
  store、策略和审批状态机开销，不能当作真实用户端到端延迟的承诺。
- CI 不在每个 PR 跑 perf，回归发现可能滞后到 main；作为补偿，release 冒烟脚本
  可在发布前手动执行，且 Web 侧低成本检查仍在每个 PR 运行。
- 未来若引入历史基线/趋势对比，需要增加机器信息、重复次数与统计口径；当前
  JSON 结构已为逐场景扩展预留空间。
