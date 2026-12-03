# ADR-0048：反馈采集（Feedback Capture）

| 项目 | 内容 |
|---|---|
| 状态 | Accepted |
| 日期 | 2026-12-04 |
| 关联 | M2-L1、ADR-0028、`migrations/sqlite/0010_feedback.sql`、`crates/sbot-domain/src/entities.rs`、`crates/sbot-store/src/feedback.rs`、`crates/sbot-server/src/rpc.rs`、`crates/sbot-server/web/app.js`、`apps/cli/src/main.rs` |
| 范围 | 仅采集。L2 候选生成/策略变更、L3 回归评估不在本 ADR 内，`docs/plan/IMPLEMENTATION-PLAN.md` 不修改。 |

## 背景

任务完成后，用户对结果的判断（好用/不好用、哪里需要纠正、以后要记住或别再
做）目前只存在于对话或用户记忆中，系统没有结构化记录。L2 的候选规则/记忆
生成和 L3 的回归评估都需要一份可追溯、可审计的原始信号，但在这之前不能直接
改变策略或长期记忆，否则一次误点就会污染行为。

M2-L1 先解决“可靠地记下来”：新增 `feedback` 表与 `feedback.create` /
`feedback.list` / `feedback.update`，在任务详情页和 CLI 暴露最少必要的采集
入口，并把记录与任务、Run 关联。

## 决策

| 决策 | 内容 |
|---|---|
| 数据模型 | 新增 `feedback` 表（migration 0010）。字段：`id`、`workspace_id`、`task_id`（可空）、`run_id`（可空）、`kind`、`comment`（可空）、`created_by`、`created_at`、`state`（默认 `new`）、`processed_at`、`metadata_json`（默认 `{}`）。`workspace_id` 外键级联删除；`task_id` 外键为 `ON DELETE SET NULL`，任务删除后反馈作为工作区记录保留但不再指向该任务。索引：`(workspace_id, created_at DESC)` 与 `(task_id)`。 |
| 标识 | `FeedbackId` 为新 ULID newtype，前缀 `fb_`，沿用 `crates/sbot-domain/src/ids.rs` 的可解析前缀/裸 ULID 约定。 |
| 反馈类型 | `FeedbackKind { up, down, correction, remember, forget }`，serde `snake_case`、`as_str`/`from_wire` 与事件/JSON/数据库使用同一 wire 字符串。含义：`up`/`down` 是结果评价；`correction` 是“应该怎样”；`remember` 是“以后要记住”；`forget` 是“以后别再这样”。 |
| 处理状态 | `FeedbackState { new, linked, processed, dismissed }`。`new` 表示未关联任务/Run；`linked` 表示已关联；`processed`/`dismissed` 由本地控制者审阅后设置，`dismissed` 只改变状态，不删除记录。 |
| 来源与创建者 | `created_by` 由服务端从 `AuthContext.principal_id` 填充（本地为 `local`，远程为配对主体），客户端不能伪造。`created_at` 由服务端时间生成；SQLite 存储毫秒精度。`metadata` 允许客户端补充轻量上下文（Web 写 `surface: web`，CLI 写 `surface: cli`）。 |
| 事件 | 创建追加 `feedback_recorded`，更新追加 `feedback_updated`；`aggregate_id` 均为 `feedback_id`，payload 为完整反馈记录（含 comment），与既有 `email_draft_updated` 等实体事件一致，便于 L2/L3 重放。事件是业务数据，不等同于审计链。 |
| 审计 | `feedback_recorded` / `feedback_updated` 审计条目只写 `feedback_id`、`kind`、`task_id`（更新时加 `state`），**不写 comment 内容**，避免用户原文进入长期保留且要求可导出的审计链。审计失败只记录日志，不影响反馈采集。 |
| 任务与 Run 关联 | 创建时可只给 `task_id`、只给 `run_id`、同时给或都不给。只给 `run_id` 时服务端解析该 Run 并补全 `task_id`；同时给出时必须一致，否则 `40001`。服务端校验任务与 Run 都属于解析后的工作区，未知或跨工作区引用返回 `404`。有关联的反馈初始状态为 `linked`，否则为 `new`。 |
| 创建授权 | `feedback.create` 需要 `task.write` 能力且必须是控制者（local 或 controller）；viewer 可读不可提交。反馈被视为用户意图，不开放给只读远程客户端。 |
| 列表授权 | `feedback.list` 需要 `task.read`，支持按 `task_id` 过滤，按 `created_at DESC, id DESC` 返回，上限 500 条。 |
| 更新授权 | `feedback.update` 仅本地（`local-only`）且 controller；远程调用返回 `local_only`。仅更新 `state` 与 `processed_at`，不修改 comment/kind/关联。 |
| 工作区隔离 | 所有方法经统一 `workspace_id` 绑定与 `enforce_id_scope`：`feedback_id`、`task_id`、`run_id` 必须属于 token 绑定的工作区；列表只返回当前工作区。 |
| 不自动改行为 | 本阶段没有规则、策略、记忆或候选的写入路径。`remember`/`forget` 只是信号，L2 才会基于它们生成候选并走既有审批/审核流程；L3 才会用 `up`/`down` 做回归对比。 |
| Web | 任务详情新增 Feedback 卡片：👍 Good、👎 Bad 一键提交；Correct / Remember this / Don't do this again 打开可选评论弹窗后提交。卡片展示该任务最近反馈（类型、状态、评论、创建者、相对时间）。本地控制者可将 `new`/`linked` 标为 Processed 或 Dismissed；远程只读用户可看到“本地专属”提示。复用 `openModal`、`button`、`badge`、`setBusy`、`reportError`、`setNotice`，并在窄屏让按钮换行拉伸。 |
| 纯逻辑 | `logic.mjs` 提供 `FEEDBACK_KINDS`、`feedbackKindView/Label`、`feedbackStateLabel`，集中文案与“是否需要评论”的判断；`logic.test.mjs` 覆盖全部类型、评论要求、未知值降级与状态标签，不依赖 DOM。 |
| CLI | `sbot feedback add <task_id> --kind up|down|correction|remember|forget [--comment ...] [--run ...]` 与 `sbot feedback list [--task ...] [--limit N]`，默认将 `metadata.surface` 标为 `cli`；Clap 解析测试覆盖默认值与显式参数。 |
| 客户端 | `SbotClient` 增加 `create_feedback`、`list_feedback`、`update_feedback` 三个类型化包装，沿用现有 `call`/错误映射。 |

## 后果

- 用户反馈从“聊天里的口头信息”变为可查询、可审计（不含原文）的结构化记录，
  为 L2/L3 提供稳定输入，同时保持当前策略与记忆不被自动修改。
- `created_by` 与时间由服务端决定，远程客户端无法伪造来源；审计链不泄漏评论
  原文，但事件日志仍保留完整记录供工作区内重放，二者的保留策略分别由既有
  审计保留与任务/工作区删除路径管理。
- 任务删除后反馈行通过 `ON DELETE SET NULL` 与任务解绑并保留；工作区删除会
  级联删除反馈。L2 若需要“随任务删除反馈”的更强语义，可在后续迁移中收紧。
- 反馈采集是追加型写入，现有 `task.write`/controller 权限模型不变；viewer 仍
  可读取任务反馈，但无法提交或审阅。
- 卡片、弹窗与 CLI 命令都很轻量，L2/L3 可以直接消费 `feedback` 表或事件流，
  不需要重新解析 UI 文案或非结构化日志。
