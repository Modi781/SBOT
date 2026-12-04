# ADR-0057：线程中心（M2-J3）

| 项目 | 内容 |
|---|---|
| 状态 | Accepted |
| 日期 | 2026-12-04 |
| 关联 | M2-J3、原型 11、ADR-0049（上下文图谱）、ADR-0050（订阅）、ADR-0053/0055（项目）、`crates/sbot-store`、`crates/sbot-protocol`、`crates/sbot-server/src/rpc.rs`、`crates/sbot-client`、`apps/cli`、`crates/sbot-server/web/app.js`、`crates/sbot-server/web/logic.mjs`、`docs/plan/IMPLEMENTATION-PLAN.md`（不修改） |
| 范围 | 线程详情聚合 RPC、只读线程中心（订阅列表入口 + `#/threads/<id>` 深链）、图谱复用与 CLI 查看；不新增线程写操作、不引入新表或新迁移、不实现外部 provider 轮询。 |

## 背景

M2-J1 已有用户订阅（`subscriptions`）及其列表 UI：每行显示状态、目标、直通徽标和活跃任务链接。底层已经存在线程（`threads`）、触发器（`triggers`）、任务（`tasks.thread_id`）、订阅（`subscriptions.thread_id`）以及引擎内存中的线程→活跃任务绑定（`EngineApi::thread_active_task`）。但这些数据没有单一线程视图，用户只能从订阅卡片看到“直通/无任务”，无法在一个地方回答：这个线程有哪些任务、最近收到什么消息、直通到哪个任务、属于哪个项目、相关上下文图谱是什么。

原型 11 要求一个“线程中心”。直接为前端增加多次 RPC 会带来 N+1 和跨调用不一致；同时线程数据的 workspace 归属必须由服务端统一校验，不能依赖前端过滤。

## 决策

| 决策 | 内容 |
|---|---|
| 单一聚合 RPC | 新增 `threads.get { thread_id }`，一次返回 `thread`、可选 `channel {id, kind}`、最近 50 条 `triggers`、最多 100 个 `tasks`、本线程的 `subscriptions`、`direct_pass_task`、可选 `project {id, name}` 与 `generated_at`。客户端只发一次请求，各区块来自同一快照。 |
| 存储来源 | `get_thread` 使用既有 `Store::get_thread`（线程必须存在，否则 `thread_not_found`）；新增只读查询 `list_tasks_for_thread`（按 `created_at DESC`）与 `list_subscriptions_for_thread`（按 `last_activity_at DESC`）。不新增表、不新增迁移、不写事件。 |
| 通道信息 | 通过 `get_channel(thread.channel_id)` 补充 `kind`。通道缺失或不属于同一 workspace 时返回 `channel = null`，线程仍可读取；线程行本身已有 `channel_id`，不会因通道被删除而 404。 |
| 触发器窗口与顺序 | 触发器按 `received_at ASC, id ASC` 读取后只保留最后 50 条，返回时仍为升序，便于按时间阅读。`threads.get` 不提供分页；这是“最近活动优先”的明确取舍。 |
| 文本裁剪与不可信标签 | 每条触发器只返回 `text`、`external_id`、`actor`、`received_at` 与 `clipped`。服务端在 UTF-8 边界裁剪到 500 字符；`clipped = true` 表示原始文本更长，前端据此显示 clipped 徽标而不是暗示消息到此结束。触发器正文与 actor 均视为不可信输入：Web 端只用 `textContent` 渲染，并标注 “untrusted input”，绝不作为 HTML/链接执行。`logic.mjs` 的 `threadTriggerPreview` 再做 240 字符显示裁剪并合并服务端 `clipped` 标记。 |
| 任务 | 任务查询限制 100 条，返回 `{id, title, state, created_at, ended_at}`，按创建时间倒序；前端链接到 `#/tasks/<id>`。服务端再次过滤 `task.workspace_id == thread.workspace_id`，防止手工修改数据库造成跨 workspace 泄漏。 |
| 直通任务 | `direct_pass_task` 不存储，读取时调用引擎 `thread_active_task(thread_id)`；无活跃任务时省略该字段。与 `subscriptions.list` 的 `direct_pass` 使用同一判定，任务结束或引擎重启后不会残留。 |
| 项目归属 | 从返回的任务中取第一个带 `project_id` 的任务（任务按创建时间倒序），再读取项目并校验同一 workspace，返回 `project {id, name}`。线程可能关联多个项目时只展示最新任务的归属，避免额外聚合 RPC。 |
| 订阅 | 只返回 `thread_id = thread.id` 的订阅行，包含 active/muted/archived 全部状态，上限 500（与 store 的列表上限一致）。前端展示 kind/state/label/target；本地会话可直接 Mute/Unmute/Archive，远程会话只显示 `local only` 标签并保留 “Manage” 链接到 `#/subscriptions`。 |
| 鉴权与 workspace 边界 | `threads.get` 需要 `task.read`；远程 viewer 可读。`thread_id` 纳入统一 `enforce_id_scope`：能力令牌绑定的 workspace 与线程 `workspace_id` 不一致时返回 `workspace_scope_denied`；handler 再做一次 `ensure_workspace_scope`。该方法不是 local-only，也不要求 controller。 |
| 无新存储 | 线程中心是纯读视图：没有新表、没有新字段、没有事件追加，也不改变触发器/任务/订阅的写入路径。订阅活动时间仍只由 inbound trigger 路径维护。 |
| Web 入口 | 订阅卡片新增 “Open thread” 动作，打开线程详情模态框；模态框带 Refresh/Close，加载、错误、重试和空区块状态复用现有 `loadingBlock` / `errorBlock` / `emptyBlock`。异步响应在写入 DOM 前检查 `dialog.token === modalToken`；认证失效时关闭模态框并交给 `handleAuthLost`。 |
| 深链路由 | 额外支持 `#/threads/<id>`：同一渲染函数用于页面，`loadThreadDetail` 调 `threads.get`；错误进入既有 `screenError` + Retry，认证失效走统一处理。导航高亮映射到 Subscriptions。`#/threads`（无 id）回落到订阅列表。 |
| 图谱复用 | 线程页的 “Context graph” 按钮选择直通任务、首个非终态任务或最新任务，直接调用既有 `openContextGraph(task)`（`memory.episodes`，深度 2、上限 10），不新增图谱后端或前端渲染逻辑。 |
| 纯逻辑与测试 | `logic.mjs` 新增 `threadTaskSummary`（有效任务计数、active/terminal、最新创建时间标签）和 `threadTriggerPreview`（actor/external id 回退、相对时间、1..500 字符裁剪、clipped 合并）。`logic.test.mjs` 覆盖空值、畸形行、终态判定、UTC 文本裁剪边界和未知 actor。Rust 侧覆盖 store 查询的顺序/过滤/上限、协议 round-trip、RPC 聚合与 workspace/鉴权拒绝。 |
| CLI | `sbot threads show <id>` 输出线程头、直通任务、项目、任务表、最近触发器（clipped 后缀）与订阅表；`--json` 返回完整 `ThreadGetResult`。客户端新增 `get_thread` 包装。 |

## 后果

- 订阅列表到线程详情的路径从“多次查询 + 前端拼装”变为一次 `threads.get`，各区块的计数与列表同源，不会出现互相矛盾的快照。
- 线程中心是只读的：用户不能在线程页创建任务、修改订阅之外的状态或发送消息；所有写操作仍回到任务/订阅的既有入口。这避免了线程页成为第二个写接口。
- 触发器只返回最近 50 条且正文裁剪到 500 字符。更早的消息仍在 `triggers` 表中，但当前没有线程级分页 RPC；需要完整历史时应通过导出或后续分页接口获取。裁剪是展示层的损失，不是存储删除。
- `direct_pass_task` 依赖引擎实时绑定：daemon 重启后引擎尚未恢复内存映射时，线程会暂时显示“无活跃任务”，直到绑定重建。这是与 `subscriptions.list` 一致的行为。
- 项目字段只反映最新带项目归属的任务；一个线程跨多个项目时，页面不会列出全部项目。需要完整归属时仍应使用 `projects.overview`。
- 深链 `#/threads/<id>` 与模态框共享渲染函数，但模态框的订阅操作通过 `dialog.token === modalToken` 防止过期响应覆盖新弹窗；页面路由的刷新则走 `loadRoute`，两者的刷新路径不同但数据契约相同。
- 没有新增存储意味着线程中心可以安全地部署在旧数据上；回滚只需移除 RPC 与前端入口，数据库无需降级。
- 服务端一次聚合会执行线程、通道、触发器、任务、订阅、项目与引擎绑定查询；当前上限（50/100/500）下成本可控。若未来触发量或任务量显著增长，应在保持响应结构的前提下增加分页游标，而不是放宽当前硬上限。
