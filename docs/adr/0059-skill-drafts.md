# ADR-0059：技能草案抽取与审核（M2-K1/K2）

| 项目 | 内容 |
|---|---|
| 状态 | Accepted |
| 日期 | 2026-12-04 |
| 关联 | M2-K1/K2、M2-G1（项目归属）、M1-H（轨迹事件）、`migrations/sqlite/0014_skills.sql`、`crates/sbot-domain/src/skills.rs`、`crates/sbot-store/src/skills.rs`、`crates/sbot-engine/src/skills.rs`、`crates/sbot-protocol`、`crates/sbot-server/src/rpc.rs`、`crates/sbot-client`、`apps/cli`、`docs/plan/IMPLEMENTATION-PLAN.md`（不修改） |
| 范围 | 从 `Done` 任务的持久化工具轨迹生成技能草案、人工审核/编辑、版本化与激活/归档、RPC/CLI 入口与审计；不包含技能执行、重放或复用引擎（K3 延后），不包含技能 UI（下一项）。 |

## 背景

任务执行过程中，引擎把 `ToolCallStarted` / `ToolCallFinished`、审批与报告写入追加型事件日志。一次成功的任务实际上包含了一段可复用的操作轨迹：调用了哪些工具、参数是什么、哪些步骤经过人工审批、整体风险上限是多少。M2-K1 需要把这段轨迹固化为可审核的技能草案；M2-K2 需要让用户审核后保存、版本化，并保持敏感步骤的审批约束。

关键约束：

- 轨迹来自不可变的持久化事件，而不是重新执行任务；抽取本身必须是只读投影加一次新草案写入。
- 工具参数可能包含凭据、令牌或大段内容，草案必须是已脱敏、已裁剪的副本。
- 技能是版本化内容：编辑不能原地改写历史激活版本；激活新版本必须让同一 lineage 的旧激活版本失效。
- K1/K2 不执行技能，因此“权限”只是声明与审核用的能力包络，不是执行授权。
- 敏感步骤在技能被审核/激活后仍然保留“需要审批”的标记，K3 执行时必须重新走审批。

## 决策

| 决策 | 内容 |
|---|---|
| 抽取来源 | 仅允许 `TaskState::Done` 的任务。引擎扫描该 workspace 的持久化事件，筛选 `kind = tool_call_started` 且 payload `task_id` 等于目标任务的事件，按 `(ts, seq)` 排序得到步骤序列。`tool_call_finished` 只用于确认执行结果，不单独生成步骤。失败/取消/拒绝的任务没有“成功轨迹”，直接以 `InvalidState` 拒绝。其他任务的事件不会混入。 |
| 无轨迹处理 | 若 `Done` 任务没有任何 `tool_call_started` 事件，返回 `Validation("task has no tool trajectory")`，不写入空技能。 |
| 幂等抽取 | 抽取前按 `source_task_id` 查找该任务已有的 `draft` 版本；存在则原样返回，不重复写入。`source_task_id` 是普通 TEXT 列（无外键），抽取幂等与任务清理都通过该列过滤。同一任务在草案被激活/归档后再次抽取会生成新的草案（新的 `skill_key` lineage），不会改写已审核版本。 |
| 参数脱敏与裁剪 | 每个步骤的 `arguments` 先经 `redact_value` 递归清洗字符串，再序列化并调用 `redact_secrets`（不解析任何 credential handle）按常见令牌形态脱敏，最后裁剪到 2000 字符。裁剪后若不再是合法 JSON，则保存为裁剪后的字符串，避免产生损坏的 JSON 文档。审计与事件都不记录原始参数。 |
| 步骤风险 | 步骤风险取工具注册表 `risk(name, args)`，并复用执行时的两条升级规则：无补偿器的 R1 变更工具升为 R2；参数中存在 `cred://` handle 时至少 R3。若匹配到对应审批，则取二者较大值。这样草案声明的风险不会低于任务实际面对的风险。 |
| 审批标记 | 审批按 `task_id`、工具名与时间顺序匹配：为每个步骤消费一条 `requested_at <= 步骤时间` 的未消费审批，记录 `approved = Some(true/false)`；没有匹配审批时为 `None`。`Some(false)` 表示该步骤对应的审批被拒绝（通常不会出现在 `Done` 轨迹中），保留它便于审核者发现异常。 |
| 权限包络 | `permissions.tools` 为按首次出现顺序去重的工具名；`permissions.max_risk` 为所有步骤风险最大值；`permissions.requires_approval` 在任何步骤有审批记录或风险默认需要审批（R2/R3）时为 true。该包络是声明性的，不是执行令牌。 |
| 草案元数据 | `name = task.title`；`description` 取最新非空 `Run.report.summary` 并裁剪到 500 字符；`project_id = task.project_id`；`source_task_id = task.id`；`created_by = "extractor"`。RPC 审计的 actor 是实际调用者，草案行本身不伪造用户身份。 |
| 版本与 lineage | `skill_key` 表示逻辑技能 lineage（`skl_...`），`version` 在同一 `(workspace_id, skill_key)` 内递增，`UNIQUE (workspace_id, skill_key, version)` 保证不重复。K1 抽取产生 version 1；K2 通过 `skills.new_version` 显式派生下一版草案，不提供就地改写 active 行的隐式编辑。 |
| 新版本派生 | `skills.new_version` 以任意状态（draft/active/archived）的现有版本为源，计算同一 `(workspace_id, skill_key)` 的 `max(version)+1`，插入新 `SkillId`、新版本号、`state = draft` 的行，复制 `skill_key`、workspace、project、名称、描述、步骤、权限与 `source_task_id`，事件为 `skill_created`。`created_by` 由调用者传入并校验非空；源版本保持不变，旧 active 版本在新草案激活前继续生效。保留 `source_task_id` 是为了让派生版本仍能追溯原始成功任务，也让同一任务的重复抽取返回该 lineage 的最新草案。 |
| 仅草案可编辑 | `skills.update` 只接受 `draft`。对 `active`/`archived` 的编辑返回 `BAD_PARAMS`（store 层为 Validation）；修订 active 版本的唯一路径是先 `skills.new_version` 派生草案，编辑后再 `skills.activate`。名称、描述、步骤与权限均可在草案上替换；缺省字段保持原值，空描述表示清空。 |
| 激活与归档 | `skills.activate` 在一个写事务内：把同一 `(workspace_id, skill_key)` 的其他 `active` 行改为 `archived` 并逐条追加 `skill_archived` 事件，再把目标任务置为 `active` 并追加 `skill_activated`。只有 `draft` 可激活；重复激活或激活归档版本返回 `INVALID_TRANSITION`。`skills.archive` 可归档草案或激活版本，已归档再次归档同样拒绝。因此任一 lineage 在任一时刻最多只有一个 `active` 版本。 |
| 敏感步骤仍受审批约束 | 激活只改变 review 状态，不会把 `approved` 变成自动放行，也不会降低 `risk` 或清空 `requires_approval`。技能中的 R2/R3 步骤、带凭据的步骤和曾经需要审批的步骤都保留风险与审批标记；K3 若执行技能，必须重新经过策略与审批，不能复用抽取时的历史审批。 |
| 不做执行/重放 | K1/K2 不新增执行入口、不调用工具、不重建 Run。`skills.extract` 只读事件并写入草案；`activate`/`archive` 只改状态。K3 的复用/重放引擎与审批重校验延后，本 ADR 不定义其语义。 |
| 鉴权与作用域 | `skills.list`/`skills.get` 需要 `task.read`，viewer 可用。`skills.extract`、`skills.update`、`skills.activate`、`skills.new_version`、`skills.archive` 需要 `task.write`、必须是 controller，且为 local-only：抽取会读取任务轨迹，修改会改变可复用内容，均不开放给远程配对客户端。能力令牌的 `skill_id` 进入既有 `enforce_id_scope`，不能读写其他 workspace 的技能。 |
| 审计 | RPC 层在成功后追加 `skill_extracted`、`skill_updated`、`skill_activated`、`skill_version_created`、`skill_archived` 审计，detail 仅含 skill id、`skill_key`、名称、版本、状态、工具名列表和来源任务 id；不记录任何步骤参数或参数摘要。Store 层的 `skill_*` 事件用于同步与时间线。 |
| 删除与级联 | `workspace` 删除通过外键级联删除技能。`project` 删除通过 `ON DELETE SET NULL` 仅解除归属，技能保留。`source_task_id` 无外键：任务 purge 时按 `(workspace_id, source_task_id)` 显式删除派生技能及其 `skill_*` 事件，避免草案参数比源任务存活更久。 |
| 文档与 UI | 本项只提供 RPC/CLI 与审计。技能审核 UI 属于后续项；`IMPLEMENTATION-PLAN.md` 不修改。 |

## 后果

- 用户可以把一次成功任务的工具轨迹变成可审核草案，而不需要手工复述步骤；重复抽取是安全的，不会产生重复草案。
- 草案参数是脱敏、裁剪后的副本，不能作为原始审计证据使用；需要追溯原始调用时应查看任务事件/轨迹，并受既有访问控制约束。裁剪可能让超大参数退化为字符串，审核者应结合步骤摘要判断。
- 激活是不可逆的“当前版本”切换：旧激活版本变为 `archived` 但内容保留，历史仍可查询；需要修订或回滚时应先对目标版本执行 `skills.new_version` 派生草案，编辑后再激活，而不是原地修改 active/archived 行。
- 版本派生会复制当时的名称、描述、步骤、权限和 `source_task_id`，新草案与源版本内容独立；源版本在派生后继续可用或继续 active，直到新草案显式激活。审核者因此可以先保留当前生效版本，准备并验证下一版，再一次性切换。
- 因为 K1/K2 不执行技能，`permissions` 与 `approved` 只是审核信息，不能据此判断某次未来执行已被授权。K3 必须重新检查策略、风险和审批；本 ADR 特意不在技能中保存任何可重放的审批令牌或凭据。
- 远程 controller 不能抽取或修改技能，必须在主机本地操作；这减少了轨迹数据经配对通道外泄的面，但也意味着移动端审核 UI 只能查看，修改需回到本地。
- 任务 purge 会连带删除由该任务派生的技能草案/版本及其事件；如果用户希望长期保留技能，应在 purge 前另行导出/保存内容（K2 暂未提供技能导出）。
- 新增迁移 `0014_skills.sql` 为纯新增表与索引，旧数据可直接升级；回滚只需移除 RPC/CLI 入口与新表，不影响任务、项目或事件日志的既有格式。
