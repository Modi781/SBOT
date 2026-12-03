# ADR-0052：监控中心 UI（Watches）

| 项目 | 内容 |
|---|---|
| 状态 | Accepted |
| 日期 | 2026-12-04 |
| 关联 | M2-F3、原型 10、[ADR-0051](0051-watches.md)、`crates/sbot-server/web/app.js`、`logic.mjs`、`logic.test.mjs`、`styles.css`、`docs/plan/IMPLEMENTATION-PLAN.md`（不修改） |
| 范围 | Web 控制台的 Watch 列表、创建/编辑、测试、命中历史、启用切换与删除；复用 M2-F1 的 `watches.*` RPC。不实现自然语言创建（M2-F2）、批量编辑或新的后端规则语义。 |

## 背景

M2-F1 已提供 `watches.create/list/update/delete/test/hits` 与 `watch_hits` 命中日志，但用户只能通过 CLI 管理规则。M2-F3 需要在不改变后端语义的前提下，把确定性规则、动作、冷却和命中回放暴露到监控中心页面，并让远程只读角色可以查看与测试，但不能修改规则。

## 决策

| 决策 | 内容 |
|---|---|
| 路由与导航 | 新增 `#/watches` 与侧边栏/底部导航项 “Watches”（glyph `Wt`）。进入路由时调用 `watches.list { enabled_only: false, limit: 500 }`，因此已禁用规则也会显示。 |
| 列表 | 表头提供 “Create watch” 与 “Refresh”。桌面为表格，窄屏通过 CSS 转为卡片式行。每行展示名称与 `wh_` id、启用开关、动作徽标、条件摘要、冷却时间、更新时间，以及 Edit / Test / Hits / Delete 按钮。无规则时显示空状态与创建入口。 |
| 条件摘要 | `watchConditionSummary` 复用后端语义：字段之间为 AND，列表内部为 OR；空 `channel_kinds`/`actors` 显示为 any channel/any actor，空关键词显示 any text；`keywords_all` 与 `keywords_any` 以引号列出；仅当存在关键词过滤时标注 case-insensitive/case-sensitive。未知或畸形字段按空列表降级，不抛错。 |
| 动作标签 | `watchActionLabel` 将 `notify`/`auto_task`/`ignore` 显示为 Notify/Auto task/Ignore；未知值原样透传，空值显示 Unknown。动作徽标颜色只作辅助，文本始终可读。 |
| 创建/编辑 | 同一模态框：名称必填（≤200 字符）、启用复选、动作下拉、冷却秒数（0 = 不冷却）、七个渠道复选（cli/feishu/email/webhook/timer/web/github，空 = 任意）、actors 与两组关键词逗号分隔输入、case-insensitive 复选。提交前在模态框内校验名称、冷却整数、列表项数与单项长度，并以 `aria-invalid` 标出问题字段。保存调用 `watches.create` 或 `watches.update`，成功后关闭并重新加载列表。 |
| 测试 | 测试模态框要求样例文本，可选渠道与 actor；调用 `watches.test { watch_id, text, channel_kind?, actor? }`。留空渠道跳过渠道过滤，留空 actor 时若规则要求 actor 会得到 `actor is missing`。结果显示 Matched/Not matched 与后端 reason；该调用无副作用，不写命中、通知或任务。 |
| 命中历史 | 调用 `watches.hits { workspace_id, watch_id, limit: 100 }`，按后端 `matched_at DESC, id DESC` 展示时间、outcome、action、trigger id、task id 与 payload.reason。task id 链接到 `#/tasks/<id>`。`watchHitLabel` 将 notified/task_created/ignored/suppressed 转为可读标签；空结果给出提示。 |
| 命中回放 | 列表与命中历史只读取既有 `watch_hits`，不重新执行规则。suppressed 行的 reason（如 `cooldown`、`auto_task_priority`、`ignore_priority`、`notification_cap`）直接显示，便于解释“为什么没有通知/建任务”。Test 用同一纯函数匹配逻辑但不产生 hit，二者合起来覆盖“先验证、再回放”。 |
| 启用/删除 | 启用开关调用 `watches.update { watch_id, enabled }`；删除先弹出确认框，再调用 `watches.delete`。删除会移除规则及命中日志，但不删除已创建的通知或任务。 |
| 本地/远程与错误 | `watches.create/update/delete` 在后端要求 local controller 且 local-only；远程会话仍可 list/test/hits。UI 在远程时禁用创建、编辑、启用切换和删除并显示 local-only 标记；若后端仍返回 local-only 或权限错误，模态框/页面显示错误正文与 local-only 提示，不静默失败。 |
| 自然语言边界 | 本 ADR 不提供自然语言生成或修改 watch。页面只编辑结构化条件；自然语言解析、预览与确认属于 M2-F2。 |
| 纯函数与测试 | `logic.mjs` 新增 `watchConditionSummary`、`watchActionLabel`、`watchHitLabel` 及渠道/动作常量；`logic.test.mjs` 覆盖空条件、完整条件、重复/空白项、畸形响应、未知动作/outcome 与大小写透传。 |

## 后果

- 用户可以在产生副作用前用 Test 验证规则，再从 Hits 看到每次命中的动作、结果与抑制原因，误报和冷却行为变得可解释。
- 列表一次加载最多 500 条规则，命中历史最多 100 条；规则很多或命中频繁时仍是单次读取，后续需要分页或保留策略。
- 远程 viewer 可以查看与试跑规则但不能修改，降低了误操作风险；本地 controller 才能创建 auto_task/ignore 这类会绕过路由的规则。
- UI 不新增数据库或 RPC 语义，M2-F2 的自然语言入口可以直接复用同一创建/编辑表单与测试流程。
- 条件摘要只是展示层格式化，匹配仍以后端 `WatchCondition::evaluate` 为准；UI 与后端在大小写和空列表语义上保持一致，避免“界面看起来匹配但实际不匹配”。
