# 混沌与故障注入矩阵（M1-O2）

| 项目 | 内容 |
|---|---|
| 状态 | M1-O2 已实现 |
| 日期 | 2026-12-04 |
| 关联 | [M1-O2](../archive/IMPLEMENTATION-PLAN-v0.58.md) · [ADR-0042](../adr/0042-chaos-fault-injection.md) · [ADR-0017](../adr/0017-crash-recovery-backup.md) · [ADR-0037](../adr/0037-named-tunnel-supervisor.md) |

本文把 M1-O2 要求的七类故障映射到仓库中的可执行测试。故障注入全部在进程内
完成：真实 SQLite 文件与锁、真实 Engine 状态机、脚本化 Provider 和假
`cloudflared` 子进程；不依赖 root、内核故障注入或真实网络分区。

## 1. 故障矩阵

| 故障 | 注入方式 | 测试 | 关键断言 |
|---|---|---|---|
| Core 崩溃 | 直接写入 `running` 的 Task/Run，模拟上次进程遗留 | `crates/sbot-engine/tests/chaos.rs::core_crash_recovery_resumes_safe_work`、`core_crash_recovery_blocks_a_task_after_a_tool_started` | 无工具调用证据的任务新建 Run 重派；已有 `ToolCallStarted` 的任务转 `Blocked` 并通知；重复恢复幂等 |
| 设备掉线 | 设备先注册为 `offline`，任务绑定该设备 | `crates/sbot-engine/tests/chaos.rs::device_offline_blocks_then_heartbeat_resumes`；既有 `engine_flow.rs::offline_device_blocks_then_heartbeat_resumes_the_task` | 任务 `Blocked`、通知存在；心跳 + `resume_device_tasks` 后追加新 Run 并 `Done` |
| 隧道断开 | 假 `cloudflared` 可执行脚本主动退出 / 健康检查失败 | `crates/sbot-server/tests/tunnel_named.rs::exited_named_child_is_restarted_with_backoff`、`health_failures_trigger_restart` | 监督器按退避重启子进程，状态与日志可观测 |
| 模型 429 | Provider 首次返回 `ModelError::RateLimited`，Gateway 重试配置为 2 次 | `crates/sbot-engine/tests/chaos.rs::model_rate_limit_retries_then_completes` | 调用次数 ≥2、任务 `Done`、引擎 `model_errors == 0`（重试被 Gateway 吸收） |
| 模型超时 | Provider 的流永不产出，`EngineConfig.run_timeout=300ms` | `crates/sbot-engine/tests/chaos.rs::model_hang_hits_run_timeout_and_fails_cleanly` | 任务离开 `Running`、Run `Failed/Cancelled`、失败通知、`integrity_check.ok`、无遗留后台任务 |
| 数据库锁 | 第二个原生 `rusqlite::Connection` 执行 `BEGIN IMMEDIATE` 并持锁 | `crates/sbot-store/src/tests.rs::database_lock_returns_busy_error_then_recovers` | 写入返回 `StoreError::Sqlite`（busy/locked）而非 panic；解锁后重试成功 |
| 磁盘满 | `PRAGMA max_page_count = page_count + 4` 后持续追加 8KiB 事件 | `crates/sbot-store/src/tests.rs::sqlite_full_returns_clean_error_and_keeps_data_readable` | 返回 `SQLITE_FULL`（`DiskFull`）而非 panic/损坏；失败事务回滚；已有行仍可读、`integrity_check.ok` |
| 磁盘低水位告警 | Watchdog 观测 `disk_low=true` | `crates/sbot-watchdog/src/lib.rs::disk_and_memory_alarms_are_notifications_only` | 仅产出 `Notify` 告警，不终止 Run |
| 重复入站 | 同一 `external_id`/thread 连续 `submit_inbound` | `crates/sbot-engine/tests/chaos.rs::duplicate_inbound_is_not_spawned_twice`；既有 `crates/sbot-engine/tests/router.rs::concurrent_inbound_same_thread_and_external_id_does_not_deadlock_or_duplicate` | 第二次 disposition 为 `duplicate`，只创建一个 Task/一条 Trigger |
| 重复/乱序事件 | `append_event` 批量写入后从 0 与游标读取 | `crates/sbot-store/src/tests.rs::events_since_is_ordered_and_duplicate_free`；既有 `event_seq_is_workspace_monotonic_and_ordered`、`trigger_insert_is_idempotent_on_external_id`、`outbox_is_idempotent_and_tracks_attempts` | `seq` 严格递增、事件 id 无重复、游标不重不漏 |

## 2. 分项说明

### 2.1 Core 崩溃

`Engine::start()` 在 spawn worker 之前启动汇报监听，再执行一次
`Engine::recover_interrupted_runs()`。恢复按任务分类：`Proposed/Running` 且当前 Run
没有 `ToolCallStarted` 的任务创建新 Run 重派；存在工具调用证据的任务标记
`Blocked` 并写 `Anomaly` 通知，避免重复 shell/邮件/文件副作用；`WaitingApproval`
的 pending approval 过期并转 `WaitingInput`；`WaitingInput/Paused` 保持原状态；
绑定设备且设备离线的任务留给 `resume_device_tasks`。测试直接用
`Store::create_task_with_run` 种入 `Running` 行，再显式调用恢复方法，避免依赖
真实进程 kill。恢复后再次调用不得追加 Run 或重复通知，保证启动幂等。

关联实现：`crates/sbot-engine/src/engine.rs` 的 `recover_interrupted_runs`；
数据完整性由 `Store::integrity_check()` 覆盖
（`crates/sbot-store/src/tests.rs::integrity_check_reports_ok_and_schema_version`）。

### 2.2 设备掉线 / 心跳恢复

任务创建时绑定 `offline` 设备会立即进入 `Blocked` 并写通知；设备心跳
（`Store::touch_device` 置 `Online`）后调用 `Engine::resume_device_tasks`，为任务
追加新 Run 并重新 spawn worker。重复心跳返回空列表，天然幂等。Mid-run 掉线由
`Engine::check_device_health(cutoff)` 覆盖：把超时在线设备标记 `offline`、取消
在途 Run、阻塞任务并写通知（实现位于 `engine.rs`）。

### 2.3 隧道断开

`crates/sbot-server/tests/tunnel_named.rs` 使用假 `cloudflared` 脚本，不访问真实
Cloudflare。`exited_named_child_is_restarted_with_backoff` 让子进程退出并断言退避
重启；`health_failures_trigger_restart` 通过失败的本地健康检查触发重启；
`stop_cancels_supervisor_and_restarts` 覆盖停止后重新启动。设计见 ADR-0037、
ADR-0038、ADR-0039。

### 2.4 模型 429 / 超时

- 429：Gateway 对可重试错误按 `RetryConfig` 指数退避并吸收重试。混沌测试把
  `max_attempts` 设为 2、退避 10ms，Provider 首次返回 `RateLimited`，第二次返回
  `done`；断言任务完成且引擎 `model_errors` 为 0。Gateway 自身重试的细粒度测试
  在 `crates/sbot-model/src/gateway.rs::retryable_errors_are_retried_with_backoff_then_succeed`。
- 超时：`Engine::stream_batch` 在打开流和读取每个流项时都与
  `EngineConfig.run_timeout` 的 deadline 做 `select!`，超时返回可重试网络错误；
  引擎内一次快速重试后进入 `fail_run`，Run=`Failed`、Task=`Blocked` 并写异常通知。
  测试使用 300ms deadline 保证快速、确定。

### 2.5 数据库锁

生产 `Store::open` 固定 5s `busy_timeout`，测试需要快速失败，因此新增
`#[cfg(test)] Store::open_with_busy_timeout(path, timeout)`。测试用第二个原生连接
持有 `BEGIN IMMEDIATE` 写锁，断言 `append_event` 返回 `StoreError::Sqlite` 且错误码
为 `DatabaseBusy`/`DatabaseLocked`；回滚并释放后同一 Store 重试成功，证明连接未被
污染、事务未半提交。

### 2.6 磁盘满

SQLite 的 `PRAGMA max_page_count` 在连接级生效。测试通过
`#[cfg(test)] Store::execute_pragma` 将上限设为当前页数 + 4，再追加 8KiB 事件直到
提交返回 `SQLITE_FULL`。断言错误是 `StoreError::Sqlite(ErrorCode::DiskFull)`，
不是 panic；失败的那次写入回滚，之前成功的写入仍存在；`quick_check` 与外键检查
仍为 `ok`。真实磁盘 ENOSPC 不注入，原因见 ADR-0042。

低磁盘的事前告警由 Watchdog 覆盖：`Observation::disk_low` 只产生
`WatchdogAction::Notify`。引擎侧 `disk_low()` 使用 `statvfs`（Unix）读取 workspace
所在分区，阈值判定属于环境相关逻辑，CI 不伪造真实文件系统耗尽。

### 2.7 重复与乱序事件

- 入站去重：`submit_inbound` 以 `(channel_id, external_id)` 在 store 中去重；同一
  线程有活跃任务时先走 direct-pass，重复 trigger 返回 `duplicate`。混沌测试提交
  两次同一事件，断言只创建一个任务、一条 Trigger。
- 事件顺序：`events_since(workspace, after_seq, limit)` 按 `seq ASC` 返回。
  测试追加 25 条事件后断言 `seq` 严格递增、id 唯一，并用中间游标续读验证不重不
  漏。既有 `event_seq_is_workspace_monotonic_and_ordered` 覆盖并发全局单调性。
- 其它幂等：`trigger_insert_is_idempotent_on_external_id`、outbox 入队幂等
  （`outbox_is_idempotent_and_tracks_attempts`）以及 outbox worker 的
  `crates/sbot-server/tests/outbox.rs`。

## 3. 运行方式

```bash
cargo test -p sbot-engine --test chaos -- --nocapture
cargo test -p sbot-store database_lock_returns_busy_error_then_recovers
cargo test -p sbot-store sqlite_full_returns_clean_error_and_keeps_data_readable
cargo test -p sbot-store events_since_is_ordered_and_duplicate_free
cargo test -p sbot-server --test tunnel_named
cargo test -p sbot-watchdog
```

全部混沌与故障测试目标在 30 秒内完成；无网络访问、无真实模型调用、无 root 权限
要求。

## 4. 边界与未覆盖项

| 项 | 说明 |
|---|---|
| 真实进程崩溃/kill -9 | 用“数据库遗留非终态行 + 显式恢复”建模；不测试 OS 级信号与 WAL 恢复时序 |
| 真实磁盘 ENOSPC | 用 SQLite `max_page_count` 模拟逻辑写满；不创建回环/满分区，避免 CI 特权与不稳定 |
| 真实网络分区/丢包 | 隧道用假子进程与本地健康检查；模型用立即错误/挂起流；不注入 iptables/netem |
| 多进程并发写锁竞争 | 只验证单写者被外部锁阻塞后的 busy 错误与恢复；不测量长时间锁竞争吞吐 |
| 隧道 DNS/TLS 失败 | 不在本矩阵内，属 ADR-0039 的传输安全验收范围 |
| 数据库文件损坏 | 事件不可变、`integrity_check` 已验证；不主动写坏页（SQLite 无稳定注入点） |
