# ADR-0063：Watch 误报抑制（M2-F4）

| 项目 | 内容 |
|---|---|
| 状态 | Accepted |
| 日期 | 2026-12-04 |
| 关联 | M2-F4、ADR-0044（watch 规则）、`migrations/sqlite/0017_watch_suppression.sql`、`crates/sbot-domain/src/watches.rs`、`crates/sbot-store/src/watches.rs`、`crates/sbot-engine/src/engine.rs`、`crates/sbot-protocol`、`crates/sbot-server/src/rpc.rs`、`crates/sbot-client`、`apps/cli`、`crates/sbot-server/web/app.js`、`docs/plan/IMPLEMENTATION-PLAN.md`（不修改） |
| 范围 | watch 每小时命中阈值、cooldown 去重语义、抑制命中审计、单次命中用户反馈（useful / false-positive）；不包含自动改写规则。 |

## 背景

M2 的 watch 已有 `condition`、`action` 和 `cooldown_secs`：每次匹配都会写入一条 `watch_hits`，冷却期内的匹配记录为 `suppressed`/`cooldown`。但只有“时间窗”这一层抑制：

- 突发流量可能在窗口外反复触发，产生大量通知或任务；
- 没有按小时的总量上限，无法约束“规则太宽”导致的持续误报；
- 用户看到误报后没有结构化反馈入口，无法积累修正规则的依据；
- 抑制记录虽已落库，但缺少按周窗口统计“有效动作”的查询。

本次只做确定性的阈值、去重与反馈采集，不引入模型判断，也不让反馈自动修改 watch。

## 决策

| 决策 | 内容 |
|---|---|
| 数据模型 | `watches` 增加 `max_hits_per_hour INTEGER NOT NULL DEFAULT 0`；`0` 表示不限，旧规则迁移后行为不变。`watch_hits` 增加 `feedback TEXT`，取值 `useful`、`false_positive` 或 `NULL`（未评价）。迁移 `0017_watch_suppression.sql` 只加列，不回填业务数据。 |
| 域校验 | `Watch.max_hits_per_hour: u32` 合法区间 `0..=1000`，越界在 domain/store/RPC 一并拒绝（`Validation` / `BAD_PARAMS`）。`WatchFeedback` 为 `Useful` / `FalsePositive`，serde snake_case，和 CLI/Web/RPC 使用同一套 wire 值。 |
| 每小时阈值语义 | 引擎在匹配并完成 cooldown 判断后，若 `max_hits_per_hour > 0`，统计该 watch 在“当前时刻往前滚动 1 小时”内的**有效命中**数（`outcome != suppressed`，即 `notified`、`task_created`、`ignored`）。达到或超过上限时不再执行动作，只记录一条 `suppressed`/`hourly_cap` 命中。 |
| 抑制计数 | `Store::count_actionable_watch_hits_since(watch_id, since)` 明确排除 `suppressed`。因此 cooldown、优先级、通知上限和 `hourly_cap` 自身的抑制记录不会消耗配额，也不会延长上限窗口；只有真正产生动作（或显式 ignore）的命中才计数。 |
| Cooldown 与去重 | `cooldown_secs` 即 watch 级去重：同一 watch 在冷却窗内不会因任何文本再次动作，命中仍记录为 `suppressed`/`cooldown`。`last_watch_hit_at` 包含抑制命中，所以持续活跃会持续延长冷却。本次不引入独立的文本 hash 去重；按 watch 的去重已覆盖“同一规则重复命中”，且避免对正常的多来源告警误杀。 |
| 优先级与阈值 | `hourly_cap` 在 cooldown 之后、AutoTask/Ignore/Notify 优先级之前判断。被小时上限抑制的候选不参与 `auto_task` / `ignore` 的优先级选择，避免一个已达上限的规则压制其他仍可执行的规则。 |
| 抑制审计 | 每次 watch 匹配仍只写一条 `watch_hits` 并发出 `EventKind::WatchHit`。payload 包含 `action`、`outcome`，抑制时包含 `reason`（`cooldown` / `hourly_cap` / `auto_task_priority` / `ignore_priority` / `notification_cap`），并新增 `max_hits_per_hour` 快照。事件与行数据足以重放“为什么没动作”。 |
| 反馈采集 | 新增本地方法 `watches.hit_feedback {hit_id, feedback}`，返回更新后的 hit。Store 更新 `watch_hits.feedback` 并再次发出 `EventKind::WatchHit`，payload 为更新后的 hit 加 `"transition": "feedback_set"`；重复提交同一 verdict 为 no-op，不重复发事件。设置后可从 `watches.hits`、CLI、Web 读回。 |
| 反馈审计 | RPC 写审计 `watch_hit_feedback`，detail 仅含 `hit_id`、`watch_id`、`feedback`，不复制 trigger id、actor 或正文，避免把敏感消息文本带进审计链。 |
| 反馈不自动改规则 | feedback 只作为人工信号落库和审计，绝不自动调整条件、cooldown 或阈值。后续如要基于 `false_positive` 推荐规则修改，由 L2 候选机制显式生成并等待人工确认。 |
| 权限 | `watches.hit_feedback` 与 watch 写操作一致：需要 controller 能力（`task.write`）且 local-only；远程 viewer 只能读 `watches.hits`，不能评分。缺少 hit 返回 `NOT_FOUND` / `watch_hit_not_found`；workspace 绑定调用方不能给其他 workspace 的 hit 评分。 |
| RPC/客户端/CLI | `watches.create` 与 `watches.update` 增加可选 `max_hits_per_hour`（缺省 0；update 缺省保留原值），watch 响应原样返回。客户端新增 `set_watch_hit_feedback`。CLI 新增 `watches add --max-hits-hour N`、`watches hit-feedback <hit_id> useful\|false-positive`，`watches hits` 输出 FEEDBACK 列。 |
| Web | watch 表单增加 “Max hits per hour”（0–1000，0 为不限，前端与后端同校验）；watch 列表在 cooldown 下显示每小时上限。hit 历史表新增 Feedback 列，显示 `Useful` / `False positive` 徽章，并在本地控制台提供两个评分按钮；按钮调用 `watches.hit_feedback` 后刷新命中列表。远程只读连接不显示可点击按钮。 |
| 窗口边界 | 使用事件持久化的 `matched_at` 与固定 1 小时滚动窗口（UTC 毫秒），没有整点对齐；同一秒边界按 `>= since` 包含。引擎在提交 inbound 时取 `now()`，测试通过写入历史命中模拟时间流逝。 |

## 后果

| 项目 | 内容 |
|---|---|
| 正向 | 突发/宽规则有了硬上限，且抑制记录不会自我续期；所有决策仍可在 `watch_hits` 与事件链中重放；误报有了结构化反馈与审计入口，为后续规则收敛提供数据。 |
| 成本 | 每个匹配 watch 每个 trigger 增加一次计数查询（走 `idx_watch_hits_watch_matched`）；本轮不做缓存。反馈为事后追加，`watch_hits` 不再是严格不可变行，但只允许写 `feedback` 列并有事件记录。 |
| 兼容性 | 新列均有默认值，旧 watcher/旧事件可读；旧客户端不传 `max_hits_per_hour` 时行为保持“不限”。CLI/Web 新增展示不影响旧调用。 |
| 延期 | 自动根据反馈调整规则、跨 watch 的文本去重、按自然小时/时区配额、反馈聚合报表与告警均延期；本次不修改 `docs/plan/IMPLEMENTATION-PLAN.md`。 |
