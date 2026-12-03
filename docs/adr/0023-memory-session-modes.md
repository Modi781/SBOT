# ADR-0023：记忆会话模式

| 项目 | 内容 |
|---|---|
| 状态 | Accepted |
| 日期 | 2026-12-03 |
| 关联 | M1-H11 |

## 背景

任务默认会读取工作区/核心记忆并在完成时抽取候选记忆。用户需要按任务控制“是否使用记忆、
是否记住这次对话”，而 `.sbotmem` 归档/导入/硬删除已提供数据生命周期能力。

## 决策

1. 新增 `MemorySessionMode`：`inherit`（默认）、`read_only`、`off`、`ephemeral`。
2. `tasks.memory_mode`（迁移 0009）持久化该选择；创建任务时写入，重试继承原任务。
3. `inherit` 允许语义/情节召回与完成时抽取；`read_only` 只读；`off` 与 `ephemeral`
   不做长期召回或抽取，`ephemeral` 表示本次任务内自包含、不晋升。
4. 引擎在 worker 组装上下文与 `finish_done` 抽取两个检查点执行模式；召回失败或抽取
   失败只记日志，不阻塞任务。
5. 协议 `task.create.memory_mode`、CLI `sbot run --memory`、Web 创建表单提供选择。
6. 归档/恢复、硬删除、`.sbotmem` 导入导出已由 H11 前序工作提供；本 ADR 只补充会话模式。

## 后果

- 敏感任务可以选择 `off`/`ephemeral`，不会污染工作区记忆。
- `read_only` 允许利用既有知识但禁止写入，适合临时排障。
- 模式按任务生效，不做全局默认覆盖；工作区级默认留给 M2 设置扩展。
