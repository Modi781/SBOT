# ADR-0067：Bot 即 Router，入站事件队列与多对多线程订阅

| 项目 | 内容 |
|---|---|
| 状态 | Accepted |
| 日期 | 2026-12-05 |
| 关联 | ARCHITECTURE §4.3–4.4、README 核心架构 |
| 后续 | [ADR-0075](0075-bot-is-main-agent.md)：Bot 是主 Agent（Superagent），Router 是其入站职责 |

## 背景

原实现把“面向人的主 Agent（Bot）”和“面向信道的入站评估器（Router）”拆成两条互不感知的路径：
Router 创建的任务 `bot_id = None`，报告不进入 Bot 会话；Bot 的回复也无法回到原 Channel。
系统实际存在两个编排器，与 DeepSeek Super-agent 的“单 Router + 多 Worker”不一致。

## 决策

1. **Bot 就是 Router**。每个 Bot 是一个独立 super-agent，拥有自己的会话、入站评估、Worker 池与私有记忆；工作区可以有多个 Bot，但每个 Bot 只有一个编排主 Agent。
2. **绑定与默认**：入站按 Thread > Channel > 工作区默认 Bot 解析；没有 Bot 时惰性创建默认 Bot。Channel/Thread 绑定持久化在 `bot_bindings`，默认 Bot 用工作区唯一的部分索引保证。
3. **持久化入站队列**：非直通 Trigger 以 `Pending` 落库并写入 `inbound_jobs`；每个 Bot 的队列 worker 按批窗口合并事件，一次有界路由回合返回逐条 `accept / stop / ignore`。Router 可在决策前使用最多两轮只读上下文工具（线程消息、任务列表、任务报告、记忆搜索、只读 git 状态/差异/日志），但没有执行工具；Worker 不注册 git 工具，git 操作统一走 `shell.exec`。失败按指数退避重试，达到上限后标记 `Filtered` 并写收件箱通知，不会批量 accept；崩溃后重领未决事件。
4. **事件可见性**：accepted / ignored / direct / stopped 都写 `BotMessage(event)`；Worker 终态与待审批报告继续以 `BotMessage(report)` 回流并触发 Bot 汇总回合。
5. **回复归属**：Bot 拥有 Channel 回复。Bot 的 Assistant 消息携带 thread/channel/trigger，经 outbox 幂等投递；`task.bot_id` 非空的终态任务不再走旧的 Task 回复路径，避免双投；Bot 回合失败时写一条兜底 Assistant 消息。
6. **多对多订阅**：`thread_task_subscriptions` 成为真实路由源；`primary` 拥有回复目标，`context` 只接收事件；Thread 直通扇出到所有活跃订阅者，启动时从 DB 重建。
7. **记忆分区**：新增 `MemoryScope::Bot`（scope_id = bot_id）；Bot 与它派生的 Worker 召回 Bot 私有分区 + 工作区共享 core。
8. **管理面**：协议提供 `bot.create/list/get/message/set_default/bind/unbind/bindings.list`；CLI 提供
   `sbot bot list/create/get/say/set-default/bind/unbind/bindings`。Web 控制台新增 Bots 页面
   （列表、详情、发消息、默认、绑定/解绑）；NSH 已有 Bot 会话、默认标记与事件卡，但绑定管理
   与线程切换器仍未实现。

## 后果

- 入站与 Bot 会话统一，跨信道连续性与报告回流成立；Webhook 不再被模型延迟阻塞。
- Bot 回合与路由批次可能并发；两者只共享身份/记忆，写入通过 `dedupe_key` 幂等。
- 旧 Router 同步路径与 `router_eval` 审计被移除；协议扩展了 `TriggerDisposition::Pending`、`BotMessageRole::Event` 与 bot binding/task subscribe 方法。
- 多对多订阅要求启动时重建内存映射；事件扇出上限与背压仍需在实现中保持。
