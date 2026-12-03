# ADR-0050：订阅管理（Subscriptions）

| 项目 | 内容 |
|---|---|
| 状态 | Accepted |
| 日期 | 2026-12-04 |
| 关联 | M2-J1、M2-J3（后续 UI）、`migrations/sqlite/0011_subscriptions.sql`、`crates/sbot-domain`、`crates/sbot-store/src/subscriptions.rs`、`crates/sbot-engine/src/engine.rs`、`crates/sbot-server/src/rpc.rs`、`crates/sbot-client`、`apps/cli`、`crates/sbot-server/web/app.js`、`docs/plan/IMPLEMENTATION-PLAN.md`（不修改） |
| 范围 | 通用订阅模型、订阅/退订、活动时间与直通状态读取；不调用 GitHub/Slack/IMAP 等外部 API，不实现外部轮询或推送通道适配。M2-J3 的完整订阅 UI 另行跟进。 |

## 背景

用户需要关注外部对象（PR、邮件串、群话题或本地线程），并知道“这个关注对象现在是否会把新消息直通给一个活跃任务”。现有系统已经具备线程（`threads`）、触发器（`triggers`）和线程到活跃任务的绑定（引擎内存中的 `thread_tasks`），但没有任何用户可管理的关注列表。M2-J1 需要在不引入外部 API 依赖的前提下，提供通用、可审计的订阅模型，并为 M2-J3 的控制台界面准备读取接口。

迁移命名冲突：`0001_init.sql` 已经存在一个内部的 `subscriptions` 表，只用于记录线程到任务的主绑定（`thread_id, task_id, kind, created_at`，写入方为 `create_task_with_run`）。该表没有读取方，也不是用户订阅。M2-J1 需要同名表承载用户订阅，因此 `0011_subscriptions.sql` 将旧表重命名为 `thread_task_subscriptions` 并保留其数据与写入路径，再创建新的 `subscriptions`。

## 决策

| 决策 | 内容 |
|---|---|
| 通用模型 | `Subscription` 只包含 `id`、`workspace_id`、`kind`、`target`、可选的 `thread_id` 与 `label`、`state`、创建者/时间以及 `last_activity_at`。`kind` 为 `thread`、`pr`、`email_thread`、`group_topic`；`target` 是外部系统提供的稳定键（PR 编号、邮件串 id、群话题 key 等）。不建立 provider 专属表，也不在 M2-J1 引入 GitHub/Slack/IMAP 客户端。 |
| 唯一目标 | 同一 workspace 内 `(workspace_id, kind, target)` 唯一；不同 workspace 可以关注同一外部目标。重复创建返回 `conflict`，而不是静默合并，避免用户误以为更新了标签或线程绑定。 |
| 可选线程锚点 | `thread_id` 可为空；为空表示只记录关注与活动，不参与直通计算。赋值时 store 校验线程存在且属于同一 workspace；线程被删除时 `ON DELETE SET NULL`，订阅本身保留。 |
| 状态 | `active`、`muted`、`archived` 三种状态。`muted` 不接收活动时间更新且默认不出现在活跃视图；`archived` 保留审计记录但同样不更新活动时间。状态可反向恢复（`archived → active`），删除才是不可逆的退订。 |
| 活动时间 | 引擎在 `submit_inbound` 中，触发器成功持久化后（过滤、直通、慢路径接受/忽略）尽力调用 `touch_subscription_activity`，只更新同一 workspace、同一线程、`state = 'active'` 且时间更晚的订阅。失败只记录日志，绝不让入站消息失败。活动时间单调递增，乱序/并发触发器不会回拨。 |
| 直通状态 | 直通不是存储字段，而是读取时计算：`subscriptions.list` 对每个有 `thread_id` 的行调用引擎 `thread_active_task(thread_id)`，返回当前非终态任务（与 `mapped_thread_task` 同一判定）。无活跃任务时 `direct_pass = false` 且不返回 `task_id`。这样任务结束时直通状态自动消失，不需要回写订阅。 |
| 事件 | 创建、状态更新、删除分别追加 `subscription_created`、`subscription_updated`、`subscription_deleted` 事件；活动时间不写事件，避免高频噪音。删除事件携带被删除的订阅快照，便于审计重建。 |
| 鉴权 | `subscriptions.create` 需要 `task.write` 且 role 为 controller；`subscriptions.list` 需要 `task.read`；`subscriptions.update` / `subscriptions.delete` 仅本地（local-only）且需要 controller。`subscription_id` 纳入统一的 workspace id scope 校验，能力令牌不能跨 workspace 操作。 |
| 审计 | `subscription_created/updated/deleted` 审计条目记录 `subscription_id`、`kind`、`target`、`thread_id`（更新时再加 `state`）。不记录消息正文、凭据或 provider token。 |
| 无外部轮询 | M2-J1 不启动任何 GitHub/Slack/邮件轮询器，也不新增 webhook 路由。外部活动必须经既有 inbound trigger 路径进入引擎；订阅只消费“已有线程上的触发器”，因此活动时间反映的是 SBOT 实际收到的消息。 |
| 控制台 | 增加 `#/subscriptions` 基础列表：状态筛选、kind 徽标、label/target、线程 id、直通徽标与活跃任务链接、相对活动时间，以及 Mute/Unmute/Archive/Delete 和创建表单。前端只做本地校验，最终约束由 RPC/store 执行。 |
| 迁移兼容 | 0011 先 `ALTER TABLE subscriptions RENAME TO thread_task_subscriptions`，重建索引，再创建新的 `subscriptions`；`create_task_with_run` 改为写入重命名后的表。旧库升级时内部绑定数据保留，用户订阅从空列表开始（旧表中没有用户数据可回填）。 |

## 后果

- 用户获得了跨渠道的统一关注列表；无需为每种 provider 建表，也无需在 M2-J1 引入外部 SDK。
- `target` 的唯一性让“重复关注”成为显式冲突；如果需要更新 label/thread，走更新或删除后重建，而不是隐式 upsert。
- 直通状态始终与引擎的实时线程绑定一致，不会因任务结束或引擎重启而残留；代价是 `subscriptions.list` 每行可能触发一次线程→任务查询，当前上限 500 行、控制台请求 200 行，规模可控。
- 活动时间依赖 inbound trigger；如果外部系统不推送、适配器未接入或用户没有配置渠道，订阅会显示“无活动”，这是准确性优先于“看起来有数据”的选择。
- 内部 thread→task 绑定表被重命名，任何绕过 store 直接读取 `subscriptions` 的脚本/文档需要更新；本仓库内唯一的写入点（`create_task_with_run`）已同步修改，`docs/tech/ARCHITECTURE.md` 的表结构描述也已同步。
- 迁移后用户订阅表初始为空；旧 `subscriptions` 行是内部绑定而非用户关注，不做语义回填。
- M2-J3 可以在此 API 之上增加分组、批量操作、按 provider 过滤和更丰富的活动时间线；本 ADR 的读取接口（`direct_pass`、`task_id`、`last_activity_at`）已经为这些视图提供稳定输入。
