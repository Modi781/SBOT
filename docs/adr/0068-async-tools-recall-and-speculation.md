# ADR-0068：全双工工具、链式召回与投机执行

| 项目 | 内容 |
|---|---|
| 状态 | Accepted |
| 日期 | 2026-12-05 |
| 关联 | ARCHITECTURE §4.5–4.6、§4.12、RESEARCH §2.3 |

## 背景

原文要求把耗时工具改为异步 `start()` / `stop()`，上下文按引用逐跳召回，并支持“有价值才交付”的投机执行。原实现只有接口：
`ToolStart::Started` 被压平成一次工具结果后丢弃 handle，`context.expand` 不存在，投机执行只有设计。

## 决策

1. **全双工工具**：`ToolContext` 增加 `ToolReporter` 完成槽；registry 增加 `start()` 保留 `Started` handle；`shell.exec {background:true}` 作为真实异步生产者。RunControl 保存 pending 调用，模型每轮前 drain 完成事件并写 `ToolProgress`/`ToolCallFinished`、回执与撤销；`tool.status`/`tool.stop` 由引擎处理；最终回答会等待 pending（受 Run deadline 约束）。
2. **链式召回**：`RegionInput`/`SpillRef` 带稳定 `refs`；spill 写 `<id>.json` sidecar；近期输入内联 trigger/thread ID；`read_object` 返回 refs；`context.expand` 支持 trigger/thread/task/run/memory/approval/context，返回摘要与下一跳；`ContextBudgeted` 事件持久化预算结果。
3. **投机执行**：`speculative_tasks` 侧表记录 verdict/score；独立并发信号量与 R1 风险上限；确定性价值评分（长度、引用、交付物）达到阈值则正常交付，否则任务转 `TaskState::Discarded`，只写审计与 `Silenced` 通知；Bot 通过 `worker.speculate` 发起。

## 后果

- 异步工具需要保持 reporter 单次完成语义；引擎等待与 drain 必须避免消费后丢失（`wait_ready` + `try_take`）。
- 价值评分为确定性启发式，后续可叠加 `judge` 模型复核与按项目阈值配置。
- Spill sidecar 增加了清理项；`cleanup` 需同时回收 `.json` 元数据。
- `TaskState::Discarded` 是终态，UI、指标与诊断按“静默丢弃”处理，不触发 Bot 汇报。
