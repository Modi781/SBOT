# ADR-0071：独立 Watchdog 进程与租约

| 项目 | 内容 |
|---|---|
| 状态 | Superseded by v1 scope（`sbot-watchdogd` 已删除，仅保留进程内 tick） |
| 日期 | 2026-12-05 |
| 关联 | ARCHITECTURE §4.10、§4.11 |

## 背景

Watchdog 原先只有 Core 内的 Tokio 循环：Core 进程崩溃时无人观察，且告警与恢复动作与 Core
同生命周期。原文要求独立控制回路，Core 内置 tick 仅作为降级模式。

## 决策

1. **新增 `sbot-watchdogd`**：独立二进制，通过现有 JSON-RPC/HTTP 调用 `watchdog.tick`，
   不直接访问数据库。`watchdog.tick` 只允许本机控制器。每次调用携带 pid/hostname/version。
2. **租约**：Core 记录外部进程的最后 tick 时间；3 个观察周期内有效。有效期内内置
   `spawn_watchdog_loop` 跳过 tick，租约过期后自动恢复。这样 watchdogd 崩溃或 Core 单独
   启动时都不会失去观察。
3. **跨进程观察**：tick 复用 `check_device_health` 与 Run 观察，因此执行器断线、设备队列与
   远程会话都进入同一套告警；`watchdog.status` 返回外部租约信息。
4. **Core 不可达处理**：watchdogd 在连续失败达到阈值时发送可选的 JSON webhook，并按冷却
   窗口执行可选的 shell 重启命令（服务管理器负责真正拉起 Core）；`--max-restarts` 限制
   重启次数，避免重启风暴。告警与重启都写 watchdogd 日志。
5. **测试**：控制循环以 `WatchdogBackend` trait 抽象，测试覆盖阈值失败、恢复与单次 tick；
   Core 测试覆盖租约写入、状态回显与本地租约过期。

## 后果

- 本机与远程观察都依赖 Core RPC；Core 完全不可达时只能依赖 webhook/服务管理器，这是
  独立进程必须接受的边界。
- 重启命令是显式 opt-in 的运维能力，不是默认行为；命令由部署者配置并自行负责幂等。
- `watchdog.ask` 已接入隐藏 Watchdog Bot 会话（CLI `sbot watchdog ask`）；规则热更新与
  `policy.preview` 见 ADR-0072。
