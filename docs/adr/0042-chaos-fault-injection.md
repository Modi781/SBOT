# ADR-0042：混沌与故障注入策略

| 项目 | 内容 |
|---|---|
| 状态 | Accepted |
| 日期 | 2026-12-04 |
| 关联 | M1-O2、ADR-0017、ADR-0034、ADR-0037、ADR-0039、ADR-0040、`docs/tech/CHAOS.md` |

## 背景

M1-O2 要求覆盖 Core 崩溃、设备掉线、隧道断开、模型 429/超时、数据库锁、磁盘满、
重复/乱序事件。仓库已零散具备恢复、设备、隧道、重试与幂等测试，但缺少：

1. 一个把全部故障映射到可执行测试的入口；
2. Core 崩溃恢复与模型挂起超时的端到端验证；
3. 真实 SQLite 写锁与写满时的错误语义验证；
4. 对“为什么不在 CI 里做内核级故障注入”的书面决策。

## 决策

| 决策 | 内容 |
|---|---|
| 注入层次 | 故障在进程内注入：真实 Engine、真实 SQLite、真实策略/工具注册表，仅模型与隧道子进程使用可控替身。不引入 chaos-mesh、LD_PRELOAD 或内核模块。 |
| Core 崩溃 | 不 kill 进程，而是直接用 store 写入 `running` 的 Task/Run 模拟上次遗留，再调用 `Engine::recover_interrupted_runs`。覆盖恢复计数、状态迁移、审计、通知与重复恢复幂等；真实信号/WAL 时序留给手工演练。 |
| 设备掉线 | 绑定 `offline` 设备验证创建即阻塞与心跳恢复；mid-run 掉线由 `Engine::check_device_health` 的既有路径覆盖。通过 store 的 `touch_device` 驱动心跳，避免网络与时钟不确定性。 |
| 隧道断开 | 继续使用 `crates/sbot-server/tests/tunnel_named.rs` 的假 `cloudflared` 可执行脚本：子进程退出、健康检查失败、停止后重启。不连接真实 Cloudflare，不依赖令牌。 |
| 模型 429/超时 | 用自定义 `ModelProvider`：首次返回 `RateLimited`、第二次成功；或返回永不产出的流。Gateway 重试使用毫秒级退避；超时使用 `EngineConfig.run_timeout=300ms` 与 deadline `select!`。不使用真实 API、不 sleep 数十秒。 |
| 数据库锁 | 打开真实文件 Store，第二个原生 `rusqlite::Connection` 执行 `BEGIN IMMEDIATE` 持锁，断言写入返回结构化 busy/locked 错误，解锁后重试成功。为把 5s 生产超时缩短，新增仅测试可见的 `Store::open_with_busy_timeout`；生产默认不变。 |
| 磁盘满 | 用连接级 `PRAGMA max_page_count` 让 SQLite 返回 `SQLITE_FULL`，断言不 panic、失败事务回滚、`integrity_check` 仍 ok、旧数据可读。新增仅测试可见的 `Store::execute_pragma` / `query_pragma_i64`；不创建满分区。 |
| 低磁盘告警 | 复用 Watchdog 单元测试：观测 `disk_low=true` 只产生通知。真实 `statvfs` 阈值属于宿主环境，不在 CI 伪造。 |
| 重复/乱序 | 引擎层连续两次 `submit_inbound` 验证只建一个任务；store 层验证 `events_since` 严格升序、无重复、游标不重不漏。既有 trigger/outbox 幂等测试继续作为补充，不重复实现。 |
| 确定性 | 所有等待使用 20ms 轮询 + 30s 上限；超时/退避使用毫秒级配置；不使用真实网络、随机延迟或依赖机器负载的 sleep。整套故障测试目标 < 30s。 |
| 不做的注入 | 不在 CI 注入真实 ENOSPC、网络分区（iptables/netem/tc）、内核 OOM、SIGKILL、SQLite 页损坏或时钟跳变；这些需要特权、会导致不可复现，或缺少稳定注入点。 |
| 文档 | 故障到测试的映射、运行命令与未覆盖项记录在 `docs/tech/CHAOS.md`；本 ADR 只记录决策与后果。不修改 `docs/plan/IMPLEMENTATION-PLAN.md`。 |

## 后果

- M1-O2 的七类故障都有可重复、无网络的测试入口，默认 `cargo test` 即可执行。
- 测试速度快（整套目标 <30s），适合每个 PR 运行；不会因共享 runner 抖动而误报。
- 生产代码只增加两个 `#[cfg(test)]` 的 Store 辅助方法（可调 busy timeout、执行
  PRAGMA），不改变运行时 API 与默认 5s busy timeout。
- 逻辑写满与真实 ENOSPC 的错误码同为 `SQLITE_FULL`，但 I/O 错误、fsync 失败、
  WAL 损坏等真实磁盘故障未覆盖；需要手工演练或后续专用环境。
- 未 kill 真实进程，恢复测试验证的是恢复逻辑而非操作系统信号与崩溃一致性；后者
  仍是发布前手工演练项。
- 隧道测试验证监督器行为，不验证 Cloudflare 侧断连、DNS/TLS 与边缘节点故障。
- 模型测试验证引擎/Gateway 的错误与重试路径，不代表真实供应商的限流曲线或长尾
  延迟。
