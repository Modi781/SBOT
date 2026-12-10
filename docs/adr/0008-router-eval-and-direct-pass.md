# ADR-0008：Router 模型 Eval 与线程直通

| 项目 | 内容 |
|---|---|
| 状态 | Accepted |
| 日期 | 2026-12-03 |
| 关联 | ARCHITECTURE §4.3–4.4、M1-A1/A2/A6 |

## 背景

M0 的入站路径只有确定性快筛，直接创建任务；M1 要求常驻编排器（Router）用轻量模型做
结构化决策，并把同一 Thread 的后续事件直通已订阅的执行器，避免每条消息都新建任务。

## 决策

1. 非过滤入站先跑程序快筛（空文本、自身消息、外部 ID 去重），再调用 Router 角色模型。
   显式 `task.create`（CLI/Web）不经过 Router。
2. Router prompt 包含工作区摘要（活跃任务数与标题、策略版本）、最近 5 条 Thread Trigger 与
   当前消息；要求只返回 JSON：
   `{"decision":"accept|ignore|unavailable","title":"<=80","goal":"self-contained worker brief","reason":"..."}`。
3. 防御式解析：去代码围栏、截取首个完整 JSON 对象；超时 4 秒。任一失败（无模型、非法
   JSON、未知 decision、超时、Provider 错误）都进入有界指数退避重试，达到上限后标记
   `Filtered` 并向收件箱写 Anomaly 通知；记录 `inbound_retry` 审计（只含类别/延迟，不含正文）。
4. Trigger 在决策后以最终 disposition 插入；重复外部 ID 返回 duplicate，不重复建任务。
5. 每个 Thread 同一时刻只有一个 Router Eval（per-thread async lock）；锁外做模型调用，
   不持有全局锁。
6. Thread 直通：维护 `thread_tasks` 映射；同 Thread 的后续事件若存在活跃任务，直接
   `send_task` 进入该 Run 的 follow-up 队列（Running/Paused/WaitingInput/Blocked），返回
   `disposition="direct"`，不再调用 Router、不创建第二个任务。WaitingApproval/Proposed
   无法接收 follow-up，回落到 Eval。
7. 直通只提供上下文与后续输入，不授予新权限；工具调用仍走策略/审批。审计只记录
   task/thread/trigger/state，不记录正文。

## 后果

- 入站消息不会因 Router/Provider 故障而丢失，但可能产生一个本应忽略的任务；可通过策略/
  审批/停止纠正。这是有意的可用性取舍。
- 直通显著降低同一线程的重复任务与 Router 成本；跨线程仍各自 Eval。
- 批量合并与策略变更使在途 Eval 失效仍是简化实现，后续可在此结构上增加批次队列。
