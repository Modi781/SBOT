# ADR-0019：Watchdog 观测项、动作分级与防误杀

| 项目 | 内容 |
|---|---|
| 状态 | Accepted |
| 日期 | 2026-12-03 |
| 关联 | M1-J1、M1-J2、M1-J3、M1-J4、M1-J7 |

## 背景

M0 的 Watchdog 只有内存中的控制表和无进展计时器，`RunObservation` 的
`last_tool_started_at` 与 `model_errors` 始终为 `None`/`0`，宽限期、模型错误与
基础设施异常路径实际不可达；`RestartRun` 动作存在但没有实现。本轮将观测输入、
动作阶梯、队列/基础设施信号和混沌场景测试补齐，同时保持 Watchdog 本身无存储
依赖、可在无数据库与无真实模型的环境中单测。

## 决策

1. **真实观测输入**：`RunControl` 记录当前工具签名、`last_tool_started_at`、
   `long_task`、连续模型错误计数 `model_errors`。工具开始时写入开始时间，工具
   返回（成功、失败或取消）时清空；每次成功模型响应清空连续错误计数。引擎在
   每个 tick 把上述字段、控制表长度 `queued_tasks`、磁盘/内存信号传入
   `RunObservation`。模型错误与 `EngineMetrics.model_errors` 在同一处递增。
2. **长任务白名单**：`WatchdogConfig.long_task_tools`（默认含 `shell.exec`、
   `pty.exec`、`http.request`、`browser.navigate`）与 `long_task_grace`
   （默认 15 分钟）。工具在宽限期内时，无进展阶梯整体抑制，绝不下发重启或终止；
   只有循环/模型错误等独立告警仍可触发。`pty.exec` 永远视为长任务。
3. **动作阶梯**：无进展按时间升级
   `Notify`（默认 5 分钟）→ `PromptRun`（+1 分钟）→ `RestartRun`（再 +3 分钟）
   → `TerminateRun`（再 +4 分钟）。一次 tick 若已越过多个阈值，直接执行当前最高
   阶段；每级每 run 只触发一次。`RestartRun` 取消旧 worker、把旧 run 标记为
   `Failed`（reason=`watchdog restart`）、为同一 task 追加新 run（继承 model）、
   写 `watchdog_restart` 审计并发送告警通知；同一任务 60 秒内不会再次重启，且
   task 已终态、旧 run 已终态或已有新 run 时直接跳过。`TerminateRun` 取消 worker、
   run 标记 `Failed`、task 标记 `Cancelled`，写 `watchdog_terminate` 审计；通用
   告警通知由告警入口统一持久化。watchdog 已接管状态转换后，worker 取消路径不再
   覆盖 task 状态。
4. **基础设施异常**：`queued_tasks`（控制表长度）达到
   `backlog_threshold`（默认 64）时只告警一次，回落后重置；连续 provider 错误
   达到 `provider_error_threshold`（默认 5）告警一次；`disk_low`（<5% 可用）与
   `memory_high`（Linux `MemAvailable` <10%）同样只告警一次。基础设施告警只
   产生 `Notify`，不终止 run。所有阈值可通过 `WatchdogConfig` 的 serde 默认值
   覆盖。
5. **混沌测试**：`sbot-watchdog` 覆盖无进展/循环/宽限期/队列积压/provider 错误/
   磁盘内存/动作顺序；`sbot-engine` 集成测试用真实 worker、mock 模型和 shell
   工具注入卡死，验证告警、重启（新 run + 审计）、终止（Cancelled + 审计）、
   健康长任务不被误杀、队列积压去重和连续模型错误告警。测试使用毫秒级阈值，
   不依赖分钟级真实等待。

## 后果

- 宽限期内的长任务不会因无事件被误杀；超出宽限期后恢复正常升级。
- 重启会取消旧 run 的在途工具，旧 run 不会完成；是否续跑由新 run 从任务目标
  重新开始。
- 基础设施信号是进程级告警，最多每个 episode 一条，不会为每个活跃 run 重复
  刷屏。
- 磁盘/内存阈值目前为常量；后续可移入配置而不改变动作语义。
