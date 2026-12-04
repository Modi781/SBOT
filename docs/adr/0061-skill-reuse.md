# ADR-0061：技能复用闭环（M2-K3）

| 项目 | 内容 |
|---|---|
| 状态 | Accepted |
| 日期 | 2026-12-04 |
| 关联 | M2-K3、ADR-0059（技能草案抽取与审核）、ADR-0060（技能控制台）、`migrations/sqlite/0015_skill_tasks.sql`、`crates/sbot-domain/src/entities.rs`、`crates/sbot-store/src/tasks.rs`、`crates/sbot-engine/src/engine.rs`、`crates/sbot-engine/src/skills.rs`、`crates/sbot-protocol`、`crates/sbot-server/src/rpc.rs`、`crates/sbot-client`、`apps/cli`、`crates/sbot-server/web/app.js`、`docs/plan/IMPLEMENTATION-PLAN.md`（不修改） |
| 范围 | 用已审核的 active 技能作为提示词指导创建普通任务；记录任务→技能 lineage；失败走普通重试；RPC/CLI/Web 入口与审计。不实现确定性的步骤回放/执行引擎，不自动套用技能权限，不修改 `IMPLEMENTATION-PLAN.md`。 |

## 背景

M2-K1/K2 已能把成功任务的工具轨迹抽取为可审核、可版本的技能，M2-K 的控制台也完成了“抽取 → 编辑 → 激活/归档”的审核闭环。但用户仍无法把审核后的技能用于新工作：技能是惰性内容，激活不会执行或重放任何步骤。

K3 需要补上“录制 → 审核 → 复用”的最后一环，同时避免把技能变成绕过策略的确定性执行器。关键约束：

- 技能步骤包含工具名、风险与已脱敏/裁剪的参数副本；参数可能仍带有业务内容，不能整段回灌到任务提示词。
- 新任务必须继续走普通任务路径：项目策略、能力令牌风险上限、工具策略与审批全部照常生效。
- 失败不能卡住用户：没有步骤回放器，模型按提示自行适配；无法适配时按普通任务失败并允许重试。
- 任务需要保留“由哪个技能版本指导”的 lineage，供审核/审计与后续列表使用，但删除技能不能删除任务。

## 决策

| 决策 | 内容 |
|---|---|
| 复用入口 | 新增 RPC `skills.reuse {skill_id, input, project_id?, device?}`，返回 `{task, run}`（`SkillReuseResult`，字段与 `TaskCreateResult` 一致）。`input` 去除首尾空白后必须非空，否则 `BAD_PARAMS` / `input_required`。 |
| 提示词复用而非步骤回放 | 仅把技能作为任务目标的文字指导：`Use the reviewed skill "<name>" (v<version>) as a guide.`，随后按序输出 `1. <tool> — <summary>`，最后是 `Task: <input>` 与失败回退说明。绝不按历史参数调用工具、绝不重建历史 Run、绝不重放审批结果。 |
| 步骤摘要与隐私 | 每个步骤只输出工具名和 `summary`，摘要裁剪到 200 字符；步骤参数（即使已脱敏）不进入任务目标。最多渲染 200 个步骤，超出部分以 “(N more steps omitted)” 标注，避免目标超过普通任务文本上限并挤占用户输入。 |
| 目标结构 | 目标固定包含：技能名与版本、步骤列表、`Task: <input>`、以及 “Follow policy and approvals; if a step is unavailable or fails, adapt or report the failure so the task can be retried.”。模型可据此适配当前环境，也可报告失败。 |
| 仅 active 版本 | `skills.reuse` 只接受 `state = active` 的技能版本，且技能必须与任务同一 workspace。draft/archived 返回 `Validation`（RPC 40001 `invalid_params`）；跨 workspace 在引擎侧返回 `Validation`，带 workspace 绑定的令牌在 RPC 层返回 `POLICY_DENIED` / `workspace_scope_denied` 或 `NOT_FOUND`。 |
| 普通任务路径 | 复用内部调用既有 `create_task`：标题为 `Skill: <name>`（裁剪到 200 字符），`input` 为组合后的目标，`skill_id = Some(skill.id)`，`workspace_id` 来自技能所在 workspace。策略版本、autonomy/risk 默认、设备绑定、上下文包、Run 启动、receipt 与通知全部复用普通路径。 |
| 项目归属显式 | `project_id` 只来自请求参数。技能自身的 `project_id` 不会被自动继承，避免把技能来源项目的历史策略/归属强加给新任务。若请求提供 `project_id`，仍由项目策略填充未指定的 autonomy/risk，并由 RPC 在创建前应用能力令牌风险上限检查（与 `task.create` 一致）。 |
| 不自动套用技能权限 | `SkillPermissions` 只是审核用的声明包络。复用不会自动批准工具、不会提高 autonomy、不会绕过策略；每个工具调用仍按当前策略重新评估，需要审批的仍进入审批流程。 |
| 任务 lineage | `tasks.skill_id` 为可空外键 `REFERENCES skills (id) ON DELETE SET NULL`，并建立 `idx_tasks_skill (skill_id, state)`。技能被删除时任务保留（目标已包含指导文本），仅 lineage 置空。`Task.skill_id` 序列化时省略 `None`，旧客户端/旧事件保持兼容。 |
| 重试继承 | 重试（`task.retry`）继承原任务的 `skill_id`，与 `project_id` 一样属于 lineage。重试不重新要求技能仍为 active：原任务目标已经包含审核后的指导，归档技能不应阻塞用户重试。重试仍是普通新任务/新 Run，重新走策略与审批。 |
| 失败回退 | 没有确定性步骤回放引擎。步骤不可用、工具失败或模型偏离时，任务按普通任务失败/阻塞，用户可停止、重试或改写输入；提示词明确要求模型在失败时报告原因，便于重试。 |
| 鉴权与审计 | `skills.reuse` 要求 `task.write` 且为 controller；远程 controller 允许（创建的是普通工作，不是本地破坏性操作），不设 local-only。成功后写入审计 `skill_reused`，detail 仅包含 `skill_id`、`skill_key`、`version` 与 `task_id`，不包含用户输入文本或步骤参数。 |
| CLI | `sbot skills run <skill_id> <input> [--project <id>] [--device <id>]` 调用 `skills.reuse`；JSON 模式直接输出 `{task, run}`，文本模式输出任务 id/状态、Run id 与标题。 |
| Web | 技能详情提供 “Use skill” 按钮，打开弹窗：必填任务输入、可选 active 项目下拉、可选设备 id。仅 active 版本可提交；非 active 就地显示错误。成功后合并任务并跳转 `#/tasks/<id>`。 |
| 不做的事项 | 不实现步骤回放、不自动执行技能工具序列、不自动复制技能历史审批、不新增技能执行 Run 类型、不修改 `docs/plan/IMPLEMENTATION-PLAN.md`。 |

## 后果

- 用户可以在一次审核后反复用同一技能指导新任务，同时保留完整 lineage：通过 `tasks.skill_id` 与 `idx_tasks_skill` 可以列出某技能版本指导过的任务（`Store::list_tasks_by_skill`），审计也能回答“谁在何时用哪个技能创建了哪个任务”。
- 复用质量依赖模型对文字步骤的遵循程度，而不是确定性执行。相同输入可能产生不同工具调用；这是有意的取舍，避免技能参数中的敏感或过期内容被原样重放。
- 步骤摘要只保留工具名与简短说明，复杂依赖（前置文件、环境变量、特定仓库路径）可能不足以让模型一次成功；用户可在任务输入中补充，或失败后普通重试/改写输入。技能编辑者应把关键前置条件写进步骤摘要或描述。
- 最多渲染 200 个步骤并裁剪摘要，可能省略超长技能的后半部分；这是为了守住普通任务文本上限和提示词相关性。超长技能应拆分为多个技能或把关键步骤前移。
- 技能归档后仍可在历史任务/重试中保留 lineage，但不能再创建新的指导任务。删除技能（当前只有任务/工作区清理路径）会把任务 `skill_id` 置空，任务本身与目标文本保留。
- 远程 controller 可以触发复用，因此移动端/远程桌面能发起工作；仍然不能执行技能审核类 local-only 操作。风险上限、审批与本地策略不变，不会因为“来自技能”而降低门槛。
- 失败不会自动切换到某个“步骤回放器”，也不会自动重新激活已归档技能；用户必须显式重试或选择新的 active 版本。这保持了技能的审核语义：激活只表示“可作为指导”，不是执行授权。
