# ADR-0069：Watchdog Agent（系统 Bot + 受控工具）

| 项目 | 内容 |
|---|---|
| 状态 | Accepted |
| 日期 | 2026-12-05 |
| 关联 | ARCHITECTURE §4.10、RESEARCH §2.3(5)、ADR-0019/0032/0033 |

## 背景

原文把 Watchdog 定义为独立控制回路，并进一步要求它本身是具备完整工具能力的 Agent Session。原实现只有规则状态机与一次性诊断摘要，没有会话、没有工具、也没有跨回合上下文。

## 决策

1. 每个工作区自动创建一个 `BotKind::Watchdog` 系统 Bot，复用 Bot 会话、模型回合、记忆与事件流；普通 `bot.list` 过滤系统 Bot。
2. Watchdog Bot 使用固定工具集：`run.inspect`、`run.trace`、`run.prompt`、`run.restart`、`run.terminate`、`run.notify`、`device.inspect`。这些工具由引擎内联处理，不经过 `sbot-tools::ToolRegistry`，因此没有 shell/文件/浏览器能力。
3. 现有 Watchdog 规则 tick 继续负责确定性检测；每次告警写入 Watchdog 会话（`BotMessage(event)`）并触发一次回合，由模型选择最小干预动作。
4. `run.restart` = 停止当前 run + 以同一任务创建新 run；`run.terminate` = 停止并保持取消。
   两者先按 `watchdog.run.*` 交给策略引擎：显式 allow 直接执行，默认 ask 时在被影响任务的
   审批流中创建 R2 审批，批准后由审批响应路径执行；拒绝只留审计。重复待审批动作复用同一行。
5. 诊断仍保留规则优先 + 可选模型摘要；Watchdog 会话是更完整的交互面。

## 后果

- 告警会产生模型调用成本；回合按 Bot 串行，且只在规则触发时发生。
- Watchdog 与主系统仍同进程；`sbot-watchdogd` 独立进程承担 tick 租约与 Core 不可达告警。
- 系统 Bot 的会话/工具权限通过 `watchdog.ask` 暴露，普通用户 Bot 列表不显示。
