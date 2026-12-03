# ADR-0054：项目记忆分区与项目归属（M2-G2）

| 项目 | 内容 |
|---|---|
| 状态 | Accepted |
| 日期 | 2026-12-04 |
| 关联 | M2-G2、`crates/sbot-store/src/memories.rs`、`crates/sbot-store/src/projects.rs`、`crates/sbot-store/src/tasks.rs`、`crates/sbot-store/src/purge.rs`、`crates/sbot-memory/src/lib.rs`、`crates/sbot-engine/src/engine.rs`、`crates/sbot-engine/src/memory_extract.rs`、`crates/sbot-protocol/src/params.rs`、`crates/sbot-server/src/rpc.rs`、`crates/sbot-client/src/client.rs`、`docs/plan/IMPLEMENTATION-PLAN.md`（不修改） |
| 范围 | 项目级记忆分区与跨任务召回；任务/线程/交付物/上下文包/决策的项目归属；任务与工作区清理；`projects.overview` 聚合。项目 UI 细节属于 M2-G3。 |

## 背景

M2-G1 建立了 `projects`、`project_items` 与 `tasks.project_id`，但只自动写入 `task` 类型归属，记忆提取始终写入 Workspace 分区。M2-G2 需要让同一项目内的任务跨任务召回项目结论，同时保证项目外任务看不到项目专属记忆；还需要把线程、上下文包、工具执行产生的 artifact 与审批决策沉淀到项目。

## 决策

| 决策 | 内容 |
|---|---|
| 项目记忆不变量 | `Memory.scope = project` 时必须有 `project_id`，且 `scope_id` 必须等于 `project_id.to_string()`；Workspace/User/Session 记忆不得携带 `project_id`。`MemoryService::remember` 在写入前校验，违反返回 `Validation`。提取器使用 `Candidate::into_project_memory` 一次性设置 `scope`、`scope_id` 与 `project_id`。 |
| 存储隔离 | 新增 `Store::list_project_memories(workspace_id, project_id, states)`，查询同时按 `workspace_id` 与 `project_id` 过滤；`states=None` 返回该分区全部状态，召回显式传 `active`。新增 `search_project_memories` 仅在项目分区内做 FTS5。工作区召回改用 `list_workspace_core_memories` / `search_workspace_memories`，二者排除 `scope_type = 'project'` 或带 `project_id` 的行，避免项目记忆泄漏给工作区任务。 |
| 召回归并 | `MemoryPort::recall_scoped(workspace, Option<ProjectId>, query, budget)` 默认回退到 `recall`；SQLite 服务在 `Some(project)` 时执行 `recall_for_project`。召回结果 = 工作区 core + 项目 core（均进入 `core`）+ 工作区命中 + 项目命中（均进入 `relevant`）。按 memory id 去重；core 共用 `core_budget_tokens`，relevant 共用 `recall_budget_tokens`，两者都受调用方 `budget` 上限约束；预算耗尽置 `truncated`，仓库错误仅置 `degraded`，不阻塞任务。项目 core 优先级低于/等于工作区 core，按查询结果顺序累计预算。 |
| 提取作用域 | 引擎在 `finish_done` 提取时，若 `task.project_id` 为 `Some`：确定性候选使用 `into_project_memory(..., Candidate)`，模型候选在 `extract_with_model` 中携带同一 `Option<ProjectId>`，持久化前统一设置 Project 分区，状态仍为 `candidate`。无项目任务保持 Workspace/`project_id = None`，行为不变。`memory_mode` 门控不变。 |
| 归属类型 | `project_items.kind` 使用既有 `task/thread/artifact/context_pack/decision`。任务创建事务内写 `task` 行；若 `task.thread_id` 存在，同事务写 `thread` 行。任务创建时绑定上下文包后最佳努力写 `context_pack` 行。工具执行产生 undo artifact 成功后最佳努力写 `artifact` 行。审批创建成功后最佳努力写 `decision` 行（item id 为 approval id）。 |
| 最佳努力语义 | 新增 `Store::add_project_item_if_project(project_id, workspace_id, kind, item_id)`：校验项目存在且同工作区，使用 `INSERT OR IGNORE` 保证幂等；重复返回 `None` 且不重复发事件。任务热路径上的 context pack/artifact/decision 归属失败只记录 `warn`，不回滚任务、运行或审批；任务与线程归属仍在任务创建事务内原子写入。artifact 只在引擎实际创建 undo artifact 的路径归属；`finish_done` 的 report artifacts 当前为空，未新增伪归属。 |
| 清理 | `task.purge` 删除该任务的 `task` 归属、其 artifact 的 `artifact` 归属、其审批的 `decision` 归属，以及对应的 `project_item_added` 事件；`thread` 与 `context_pack` 归属属于项目元数据，保留。`workspace.purge` 依赖 `project_items.workspace_id` 外键级联，随工作区删除全部归属。删除项目继续由 `project_items.project_id` 级联并保留任务历史。 |
| 概览 RPC | 新增 `projects.overview { project_id }`，能力 `task.read`，按 token 绑定工作区校验。返回 project、policy、members、status、最近 200 个任务、最多 1000 条 item 及按 kind 分组的 item id、最多 200 条项目记忆（含 content，本地可读）、counts 与 `generated_at`。客户端新增 `SbotClient::project_overview`。Web 项目详情暂继续使用 `projects.get`/`projects.tasks`，概览区块留待 M2-G3。 |
| 兼容性 | 无新迁移：复用 0013 的 `tasks.project_id` 与 `project_items`，以及 0001 的 `memories.project_id`。既有 Workspace 记忆与无项目任务行为不变；旧记忆 `project_id` 为空，不受新校验影响。 |

## 后果

- 项目内新任务可以召回同项目已激活（或用户复核后激活）的记忆，项目 core 记忆固定进入 core 区块；工作区任务与其它项目任务在存储层就被隔离，而不是只靠提示词过滤。
- `Candidate::into_memory` 保持 Workspace 语义，`into_project_memory` 明确表达分区，提取器无需在多个位置手工修补字段。
- 归属行让项目页无需 join 即可列出线程、交付物、上下文包与决策；热路径失败只影响归属完整性，不影响任务执行，可通过 `project_items` 与事件补齐。
- `task.purge` 同时清理执行产物与决策归属，但保留线程/上下文包等可复用的项目元数据；工作区级删除仍由外键保证彻底清理。
- `projects.overview` 为 M2-G3 UI 提供单次调用聚合数据，避免前端多次查询；任务上限 200、item 上限 1000、记忆上限 200 控制响应大小。
- 当前 artifact 归属覆盖引擎创建的 undo artifact；若后续新增模型报告 artifact 或工具直接落 artifact，应在对应创建成功后复用 `add_project_item_if_project`，本 ADR 的幂等 helper 已为此准备。
