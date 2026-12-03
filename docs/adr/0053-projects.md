# ADR-0053：Project 聚合、策略默认与任务归属（M2-G1）

| 项目 | 内容 |
|---|---|
| 状态 | Accepted |
| 日期 | 2026-12-04 |
| 关联 | M2-G1、`migrations/sqlite/0013_projects.sql`、`crates/sbot-domain/src/projects.rs`、`crates/sbot-store/src/projects.rs`、`crates/sbot-engine/src/engine.rs`、`crates/sbot-protocol/src/params.rs`、`apps/cli`、`crates/sbot-server/web`、`docs/plan/IMPLEMENTATION-PLAN.md`（不修改） |
| 范围 | Project 聚合、状态（active/archived）、项目级策略（自治等级与风险上限）、成员列表、任务归属、归档/恢复、RPC/CLI/Web。项目记忆分区、artifact 集合、context pack、决策记录属于 M2-G2，本 ADR 不实现。 |

## 背景

M2 需要把分散的任务按目标组织起来，让一个目标下的任务共享默认自治等级与风险上限，并支持归档后只读保留历史。现有 `tasks` 只有 `workspace_id`、`device_id` 等归属维度，没有“项目”这一层；记忆表虽已有 `project_id` 字段，但缺少 `projects` 聚合，无法引用。

M2-G1 只建立最小可用的项目边界：项目名称、目标、状态、策略默认、成员 id 列表，以及通用的 item 归属行。成员沿用现有用户 id，不新增角色系统；项目记忆、artifact 集合、context pack 与决策沉淀留给 M2-G2。

## 决策

| 决策 | 内容 |
|---|---|
| 聚合与表结构 | 新增 `projects` 表：`id`（`prj_` ULID）、`workspace_id`、`name`、`goal`、`status`、`policy_json`、`members_json`、`created_by`、`created_at`、`updated_at`。新增 `project_items` 表：`id`、`project_id`、`workspace_id`、`kind`、`item_id`、`created_at`。`tasks` 增加可空 `project_id`（`ON DELETE SET NULL`）。迁移 0013 幂等执行，迁移头版本为 13。 |
| 名称唯一性 | `UNIQUE (workspace_id, name)`。名称在写入前 trim，空名称拒绝；同名冲突映射为 `CONFLICT`。不同工作区可以使用相同名称。 |
| 状态与转换 | `ProjectStatus = active | archived`。只有 `active -> archived`（归档）与 `archived -> active`（恢复）两种合法转换；重复归档/恢复返回 `InvalidTransition`。归档只改 `status` 与 `updated_at`，不删除任务、item 或历史。 |
| 项目级策略 | `ProjectPolicy { autonomy: Option<AutonomyLevel>, risk_ceiling: Option<RiskLevel>, memory_scope: Option<String> }`，以 `policy_json` 存储。每个字段独立可选；空策略序列化为 `{}`。`memory_scope` 仅保存，M2-G1 不改变记忆读写行为。 |
| 策略默认的应用边界 | 创建任务时，若请求显式提供 `autonomy` 或 `risk_ceiling`，始终以请求为准；仅当对应字段缺省时使用项目策略，最后才回退到引擎默认。项目策略不会覆盖显式任务值，也不会修改已有任务。Web 任务表单在选择项目后把自治/风险默认项切换为“Project / engine default”；CLI `sbot run --project` 在未传 `--autonomy`/`--risk-ceiling` 时不填充默认值，从而允许项目策略生效。 |
| 任务归属 | 任务归属同时写入 `tasks.project_id`（便于按项目过滤）与 `project_items`（`kind = task`）。`create_task_with_run` 在同一事务内插入任务行、`task_created` 事件、`project_items` 行与 `project_item_added` 事件，避免“任务已建但未归属”的半状态。重试任务继承原任务的 `project_id`，并同样写入 item 行。 |
| 项目必须同工作区 | 创建任务、添加 item、RPC 绑定工作区时都校验项目属于当前工作区；跨工作区引用返回 `Validation`/`NOT_FOUND`，不会把两个工作区的数据连接起来。 |
| 归档只读语义 | 归档项目拒绝新任务：引擎在 `create_task_inner` 校验项目必须存在且为 `active`，否则返回 `Validation`；重试同样受此约束。归档项目仍可查询任务、item、策略与成员，也可恢复。删除项目则解除任务归属（`tasks.project_id = NULL`）、级联删除 item 行，但保留任务历史与事件中已有的任务记录。 |
| 成员 | `members_json` 保存去重后的用户 id 列表（最多 100 个），仅作为项目成员标记，不引入新的角色/权限系统。项目权限仍由工作区能力令牌与 controller 角色控制。 |
| Item 归属 | `ProjectItemKind = task | thread | artifact | context_pack | decision`，`UNIQUE (project_id, kind, item_id)`。M2-G1 只自动写入 `task` 类型；其他类型可通过 store 能力写入，供 M2-G2 使用。任务永久删除（`task.purge`）时同步删除对应 task item 与该 item 的事件，避免悬挂归属。 |
| RPC 与鉴权 | 新增 `projects.create/list/get/update/archive/restore/delete/tasks/items`。读方法使用 `task.read`；`create/update/archive/restore` 使用 `task.write` 并要求 controller，远程 controller 同样可以管理；`delete` 额外要求 local-only（破坏性操作与既有删除路径一致）。`project_id` 参与 id scope 校验，令牌绑定的工作区无法读取或修改其他工作区的项目。审计记录 `project_created`、`project_updated`、`project_archived`、`project_restored`、`project_deleted`。 |
| CLI 与 Web | CLI 新增 `sbot projects list/create/show/archive/restore/delete/tasks`，`sbot run --project <prj_...>` 可直接归属任务。Web 新增 `#/projects` 列表与 `#/projects/<id>` 详情，支持状态过滤、创建表单（名称/目标/自治/风险/记忆范围/成员）、归档/恢复/删除，任务表单提供项目选择，任务列表与详情显示项目徽标链接。 |
| M2-G2 推迟项 | 项目记忆分区与 `memory_scope` 的执行语义、artifact 集合、context pack 归属策略、决策记录（decision）的 UI/API、项目级检索与上下文打包均不在 M2-G1 实现；本期只保留字段与通用 item 类型。 |
| 纯函数与测试 | Web `logic.mjs` 新增 `projectStatusLabel`、`projectPolicySummary`、`filterProjects`、`validateProjectDraft`、`parseProjectMembers` 并由 `logic.test.mjs` 覆盖。Rust 侧覆盖迁移头 13、项目 CRUD/唯一名/状态转换/归档恢复删除、item 唯一性与查询、任务 `project_id` 持久化/隔离/级联、引擎策略继承/显式值优先/归档拒绝/重试继承。 |

## 后果

- 任务可以按项目聚合，项目策略为同类任务提供一致的自洽等级与风险上限，同时保留单个任务显式覆盖的能力。
- `tasks.project_id` 让列表与统计无需 join；`project_items` 保留统一的归属扩展点，M2-G2 可以在不迁移任务表的情况下加入 artifact、context pack 与 decision。
- 归档是可逆的只读边界：历史与统计保留、新工作被拒绝；删除是不可逆但温和的边界：任务历史仍在，仅解除归属。
- 项目名称唯一性限制在同一工作区内，跨工作区不会互相冲突；重命名冲突会在 store 层映射为 `CONFLICT`。
- 项目成员只是用户 id 列表，不构成权限模型；真正的权限仍由工作区能力与 controller 判定，避免在 M2 提前引入项目级角色系统。
- 归档项目下已存在的任务不会被停止或修改；是否自动暂停属于后续工作流策略，M2-G1 不做隐式副作用。
- RPC 允许远程 controller 管理项目（创建、更新、归档、恢复），降低了本地依赖；删除与既有破坏性操作一样仅限本地，读用户仍只能查看。若后续希望远程 controller 也能删除，只需在 `is_local_only` 中移除 `projects.delete`，不改变存储语义。
