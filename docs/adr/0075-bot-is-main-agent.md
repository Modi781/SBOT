# ADR-0075：Bot 是主 Agent（Superagent），Router 是它的入站职责

| 项目 | 内容 |
|---|---|
| 状态 | Accepted |
| 日期 | 2026-12-06 |
| 关联 | ADR-0067、ARCHITECTURE §4.4、README 核心架构 |

## 背景

ADR-0067 用“Bot 就是 Router”统一了原先分离的 Bot 与 Router 两条路径，解决了“两个编排器”的问题。但这个说法容易被理解为 Bot 只是 Router 层的一个实例，或工作区存在一个共享的全局 Router。实际设计是：

- **Bot 就是主 Agent**，每个 Bot 是一个完整的 Superagent。
- 工作区可以创建**多个主 Agent**，它们彼此并列、各自独立。

需要把这一语义明确写进架构，避免后续实现把 Bot 当成信道适配器、把 Router 当成跨 Bot 的单例，或把多个 Bot 收敛成一个全局编排器。

## 决策

1. **Bot 是主 Agent / Superagent**。Bot 不是信道适配器，也不是某个全局 Router 的子组件；它是用户创建并长期对话的独立主 Agent，负责自己的会话、规划、派工、跟踪与汇总。
2. **多 Bot 并列**。工作区可创建多个 Bot；每个 Bot 都是独立的 Superagent 实例，拥有自己的：
   - `BotMessage` 会话；
   - `MemoryScope::Bot` 私有记忆分区；
   - `Task.bot_id` 归属的 Worker 池；
   - 持久化入站队列与批处理 worker；
   - 回合锁、模型覆盖与用户指令。
3. **没有全局单例 Router**。`Router` 是每个 Bot 的入站评估职责（两级过滤、批处理、direct-pass 判定），不是跨 Bot 共享的实体，也不存在工作区级唯一 Router。
4. **事件归属由绑定决定**。入站优先级为 Thread > Channel > 工作区默认 Bot；默认 Bot 只承接未绑定事件，不改变“多个并列主 Agent”的语义。
5. **共享基础设施，隔离私有状态**。多个 Bot 共用 Task/Run、审批、设备、策略、工作区 core 记忆、事件总线与审计；私有会话、私有记忆、入站队列和回合锁不跨 Bot 共享。
6. **私有记忆的读取路径一致**。Bot 交互回合、入站评估、`memory.search` 与 Bot 派生的 Worker 都召回“Bot 私有分区 + 工作区共享 core”；不能只召回工作区记忆，也不能读取其他 Bot 的私有分区。

## 后果

- 每个 Bot 是完整 Superagent，跨会话连续性与多主 Agent 并存；新增 Bot 不需要新增全局编排器。
- Bot 数量增加会带来等量的入站队列与回合锁，资源按 Bot 线性增长；这是独立主 Agent 语义的直接代价。
- Thread 订阅是 Task 级：显式订阅可以让不同 Bot 的 Worker 收到同一 Thread 的事件，但每个 Worker 的报告仍回流到它所属的 Bot，不会写入其他 Bot 的会话。
- Bot 交互回合必须使用 `recall_for_bot`，与入站评估、`memory.search`、Worker 召回保持一致；测试覆盖“两个 Bot 的私有记忆互不可见”。
- 文档与 ADR 不再用“Bot 就是 Router”作为唯一表述，统一为“Bot 是主 Agent / Superagent，Router 是其入站评估职责”。

## 备选方案

- **全局单例 Router + 多 Bot**：会让 Router 重新变成第二个编排器，破坏每个 Bot 的连续性与私有上下文，也会让 Bot 退化为信道适配器，否决。
- **每个 Channel 一个主 Agent**：把 Bot 绑定到信道，无法支持一个主 Agent 跨多个信道长期工作，否决。
