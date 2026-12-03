# ADR-0051：规则引擎与 Watch 迁移（Watches）

| 项目 | 内容 |
|---|---|
| 状态 | Accepted |
| 日期 | 2026-12-04 |
| 关联 | M2-F1、`migrations/sqlite/0012_watches.sql`、`crates/sbot-domain/src/watches.rs`、`crates/sbot-store/src/watches.rs`、`crates/sbot-engine/src/engine.rs`、`crates/sbot-protocol`、`crates/sbot-client`、`apps/cli`、`docs/plan/IMPLEMENTATION-PLAN.md`（不修改） |
| 范围 | 确定性 watch 规则、命中记录、通知/自动建任务/忽略动作、冷却与回放读取；不实现自然语言 watch（M2-F2），不实现完整监控中心 UI（M2-F3）。 |

## 背景

M2 需要让用户用可解释、可测试的规则替代“每条入站消息都调用路由模型”。现有 `submit_inbound` 已有确定性快筛、线程直通和 router eval 三条路径，但缺少用户可管理的 Source 规则、频率控制和命中审计。M2-F1 引入 `watches` / `watch_hits` 两张表与对应 RPC/CLI，为后续监控中心（M2-F3）和自然语言创建（M2-F2）提供稳定底座。

## 决策

| 决策 | 内容 |
|---|---|
| 条件语义 | `WatchCondition` 字段之间为 AND：`channel_kinds`、`actors`、`keywords_all`、`keywords_any` 必须同时满足。列表内部为 OR，但 `keywords_all` 是例外：其中每个词都必须是触发文本的子串。空列表表示“不过滤”：空 `channel_kinds` 匹配任意渠道，空 `actors` 匹配任意/缺省 actor，空关键词组不限制文本。 |
| 关键词与大小写 | 关键词按子串匹配，不做分词。默认 `case_insensitive = true`，文本与关键词统一转小写后比较；可通过 `case_sensitive` 关闭。actor 始终按大小写不敏感的精确值比较，不受该开关影响。 |
| 校验 | 每个过滤列表最多 32 项；每项 trim 后不得为空且不超过 200 字符。`name`、`created_by` 不得为空且不超过 200 字符。store 在写入前 trim、去重并校验，非法输入返回 `validation`，不会落库。 |
| 模型 | `Watch { id, workspace_id, name, enabled, condition, action, cooldown_secs, created_by, created_at, updated_at }`；`WatchHit { id, watch_id, workspace_id, trigger_id, matched_at, action, outcome, task_id?, payload }`。id 前缀分别为 `wh_`、`whh_`。 |
| 动作与副作用 | `notify`：写入 `NeedsDecision` 通知（标题 `Watch: <name>`，正文截断 500 字符，why 为 `watch <name>`，payload 仅含 watch/trigger/channel/actor id），随后路由照常继续。`auto_task`：以 `<watch name>: <触发文本标题>` 创建任务，输入为触发文本，`thread_id` 继承触发线程，幂等键为 `watch:<hit_id>`，并绕过线程直通与 router。`ignore`：只记录命中，入站结果为 `accepted=false, disposition=watch_ignored`。 |
| 多规则优先级 | 同一触发命中多条规则时按 `auto_task > ignore > notify` 决策。仅第一条（store 的 `created_at, id` 稳定顺序）命中的 `auto_task` 创建任务；其余命中记录为 `suppressed` 并写明原因（`auto_task_priority`、`ignore_priority`）。`notify` 每次触发最多创建 3 条通知，超出部分记录 `suppressed` + `notification_cap`。 |
| 冷却/静默 | `cooldown_secs` 以 `watch_hits` 的最新 `matched_at` 为冷却时钟。冷却期内的命中不执行动作，但记录 `outcome=suppressed`、`payload.reason=cooldown`。因此持续命中会延长静默窗口；这是有意的防抖语义，也让“为什么没通知”可回放。`cooldown_secs=0` 表示不冷却。 |
| 命中日志 | 每次条件命中（包括被冷却、被更高优先级动作或通知上限压制的命中）都写一条 `watch_hits`，并追加 `watch_hit` 事件。`payload` 只含 id、channel、actor、action、outcome 和原因，不写消息正文或凭据。`watches.hits` 按 `matched_at DESC, id DESC` 返回，可按 watch 过滤。 |
| 引擎集成 | watch 只在慢路径评估：确定性快筛（空文本、自身消息）不评估；线程直通与 router eval 前先计算候选，若有可执行的 `auto_task`/`ignore` 则先持久化触发器再执行动作并直接返回；只有 `notify` 时在触发器落库后附加通知，不改变路由结论。直通路径上的 `notify` 同样附加，`auto_task`/`ignore` 会拦截直通。 |
| 鉴权 | `watches.create/update/delete` 需要 `task.write`、controller 角色且 local-only；`watches.list/test/hits` 需要 `task.read`，viewer 可读、可测试，但不能改规则。`watch_id` 纳入统一 workspace scope 校验。规则会自动执行动作，因此远程客户端不能创建或改规则。 |
| 审计 | `watch_created/updated/deleted` 记录 watch id、name、action、enabled、cooldown 等元数据，不记录条件全文或触发正文。`watches.test` 无副作用，不写审计、不写命中、不发通知。 |
| 测试与回放 | `watches.test` 用现有规则对合成文本做纯函数匹配，返回 `{matched, reason}`；`channel_kind` 省略时跳过渠道过滤。`watches.hits` 与 `watch_hits.payload` 提供完整决策轨迹：同一 watch + trigger + outcome + reason 可在离线测试中重放，不需要再次调用模型或产生副作用。 |
| 迁移 | `0012_watches.sql` 新增 `watches`（按 workspace/enabled/created_at 索引）与 `watch_hits`（按 watch、workspace 的 matched_at 索引）。两者都带 workspace 外键级联；命中还级联 watch 与 trigger。旧库升级仅新增表，不改动既有数据。 |
| 暂缓 | M2-F2 的自然语言生成/修改 watch、M2-F3 的监控中心 UI 与批量编辑、M2-F4 的更多 Source/调度语义不在本 ADR 实现。本 ADR 只提供确定性模型与 RPC/CLI 基础。 |

## 后果

- 用户可以用稳定的 JSON 条件表达“某渠道、某人、包含这些词”的规则，并通过 `watches.test` 在产生副作用前验证。
- `auto_task` 绕过 router，节省模型调用并让紧急 Source 具备确定性入口；代价是规则写错会直接建任务，因此创建/修改仅限本地 controller，并保留命中日志。
- 冷却基于最新命中（含 suppressed），能抑制持续刷屏；但若外部系统持续发送匹配消息，静默会一直延长。运维需要看到 `suppressed/cooldown` 才能理解这一行为。
- 每次命中都写一行日志，规则很多或流量很高时 `watch_hits` 会增长；当前列表有上限，后续可加保留策略（F3/F4）。
- `notify` 不改变路由，因此用户可能同时收到 watch 通知和普通任务；通知标题与 `why` 明确带 `watch <name>`，便于区分。
- 快筛路径与 `auto_task`/`ignore` 之外的直通路径保持低延迟；watch 评估是纯内存/单表查询，不调用模型。大 workspace 的规则数当前上限 500，超出需后续分页或索引优化。
- RPC/CLI 已可管理、测试和回放；M2-F2/F3 可在这些接口上增加自然语言编辑、监控中心列表与可视化，而不需要改变本 ADR 的存储或匹配语义。
