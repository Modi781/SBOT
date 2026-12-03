# ADR-0045：成本控制台、预算告警与导出

| 项目 | 内容 |
|---|---|
| 状态 | Accepted |
| 日期 | 2026-12-04 |
| 关联 | M2-M2、ADR-0014、`crates/sbot-store/src/costs.rs`、`crates/sbot-server/src/rpc.rs`、`crates/sbot-server/web/app.js`、`migrations/sqlite/0001_init.sql`（`receipts.actions_json`） |

## 背景

M1 的 `cost.summary` 只按 model/tool 汇总最近 500 个任务，成本数据来自 run report
与 receipt action；没有时间窗口、任务、工作区或按天视图，也没有预算、告警和导出。
用户需要回答“今天/本月花了多少、哪个任务最贵、哪个工作区在用钱”，并希望把结果
交给财务或离线分析。

项目（project）维度尚不存在（M2-G 才引入项目模型），本期只实现任务、工作区、
模型、工具与 UTC 日维度；项目维度将在 M2-G 接入同一套聚合。

## 决策

| 决策 | 内容 |
|---|---|
| 数据来源 | 所有窗口/维度成本来自 `receipts.actions_json` 的 `cost_micros` 与 `at`；使用 SQLite `json_each` 展开数组，`julianday(json_extract(action.value,'$.at')) >= julianday(?)` 做时间过滤，避免依赖字符串精度。`receipts` 按 `workspace_id` 过滤，天然隔离工作区。 |
| Store API | 新增 `cost_since(workspace, since) -> u64`、`cost_totals(workspace, since) -> {micros,calls}`、`cost_by_task(workspace, limit)`、`cost_by_day(workspace, since)`。无数据返回 0 或空列表，不报错。 |
| 任务维度 | `cost_by_task` 用 `tasks.title` 作为名称，任务行缺失时回退到 task id；按 micros/calls/name 降序取前 20。只包含有 receipt action 的任务。 |
| 工作区维度 | 遍历调用者可见的工作区，对每个工作区执行一次 `cost_totals(UNIX_EPOCH)`；本地调用看到全部工作区，绑定工作区的 token 只看到自身，避免跨工作区名称/成本泄露。 |
| 模型/工具维度 | 保持 M1 语义：最近 500 个任务的 run report（model）与 receipt action（tool）；`total_micros` 仍是 receipt 总额与 report 总额的较大值。因此窗口/任务维度与 summary total 可能有差异，UI 与 ADR 明确说明。 |
| 时间边界 | 今天/本月使用 **UTC** 日界与月界：`today_start = UTC 00:00`，`month_start = UTC 当月 1 日 00:00`。服务器与客户端不读取本地时区，避免多设备不一致；UI 在文案中标注 UTC。 |
| 按天视图 | 最近 30 个 UTC 日（含今天），由 store 返回有数据的日期，RPC 补齐缺失日期为 0，顺序从旧到新；日期格式固定 `YYYY-MM-DD`。 |
| 预算存储 | 预算放在 `workspaces.settings_json` 的 `budget` 键：`{daily_micros, monthly_micros, alert_at_percent}`。`cost.budget.set` 先读取完整 settings 再合并，避免覆盖 policy/model 等其他键。缺失或损坏的 `budget` 回退为“未设置 + 80%”。 |
| 预算校验 | `daily_micros`/`monthly_micros` 若提供必须 > 0（0 拒绝）；`alert_at_percent` 必须为 1..=100，未提供时默认 80。两者都不提供表示清除限额。校验失败不写 settings、不写审计。 |
| 告警语义 | `alert = (today_percent >= alert_at_percent) || (month_percent >= alert_at_percent)`，仅在对应预算已配置时参与；百分比可超过 100。本期告警只显示在成本控制台顶部（`role="alert"`），不发送推送；M2-M6 的通知/推送复用同一状态。 |
| 新增 RPC | `cost.budget.get` 返回 `{budget, status}`；`cost.budget.set` 返回同样结构并写审计 `cost_budget_updated`；`cost.export` 返回 `{path, bytes, format, generated_at}` 并写审计 `cost_exported`。`cost.summary` 向后兼容地新增 `by_task`、`by_workspace`、`by_day`、`budget` 字段，旧字段语义不变。 |
| 授权 | `cost.summary`、`cost.budget.get` 要求 `receipt.read`（viewer 可读）；`cost.budget.set`、`cost.export` 为 local-only + controller（远程 controller 也不能改预算/写本地文件）。 |
| 导出格式 | 仅本地文件，父目录必须已存在，沿用 `write_export_atomic`（同目录临时文件、Unix 0600、rename）。JSON 是完整 summary 加 `generated_at`；CSV 是稳定的 `dimension,name,micros,calls` 平表，summary 与 budget 标量也放入同一张表（budget 的数值列复用 `micros`，百分比显示为数值，alert 为 0/1，未设置限额为空）。CSV 对逗号/引号/换行加引号，并对 `= + - @` 等公式前缀加 `'`，防止表格软件公式注入。 |
| 有界扫描 | receipt 展开只针对单个工作区；model/tool 仍限制最近 500 个任务；按天只取最近 30 天；任务维度 LIMIT 20。工作区维度为每个可见工作区各一次聚合，工作区数量在 M2 规模很小。未新增 SQLite 索引，避免本期引入迁移；若工作区 receipt 量级变大，可后续在 `receipts(workspace_id)` 上补索引。 |
| 项目维度 | 延后到 M2-G：项目模型与 `tasks.project_id` 到位后，在同一 `cost_by_*` 模式上增加 `by_project`，预算可扩展为 project 级；本期文档与 UI 不展示空的 project 表。 |
| 控制台 | Settings 的 Cost 卡片扩展为控制台：总量/任务数/今天/本月与百分比、预算编辑表单、五个维度 tab（Tasks/Models/Tools/Workspaces/Days）表格、导出表单与结果。复用 `kv-grid`、`data-table`、`tab`、`field`、`button` 等既有 helper；移动端沿用响应式网格与横向滚动。纯逻辑 `budgetPercent`/`costRows` 放在 `logic.mjs` 并由 Node 测试覆盖。 |
| 客户端 | `sbot-client` 增加 `cost_budget_get`、`cost_budget_set`、`cost_export` 包装，复用协议类型。 |

## 后果

- 成本从“单一总数”变为可下钻的多维控制台；用户无需手工调用多个 RPC 或解析
  receipt JSON。
- 预算与告警只覆盖已记账的 receipt action 成本，不包含尚未写入 receipt 的
  provider 实时消耗；`total_micros` 与预算口径的差异在 UI/ADR 中明确，避免误读。
- UTC 边界使跨时区团队看到一致的“今天/本月”，但对接近本地午夜的消费可能显示在
  相邻日期；需要本地日历时可后续增加时区设置。
- 导出为 local-only，避免远程 token 在服务器主机上写任意文件；CSV 公式防护会
  改变以 `= + - @` 开头的任务标题，读取方需知道这一点。
- 本期不发送推送，告警仅在控制台可见；M2-M6 可复用 `CostBudgetStatus.alert`
  接入通知中心，而不改变协议。
- 项目维度缺失是已知限制；M2-G 只需新增聚合与 UI 列，不改变现有字段含义。
- 未新增索引与迁移，升级只需代码发布；大工作区下的聚合成本会随后续数据量增长，
  已通过 30 天窗口、500 任务上限和 LIMIT 20 控制响应规模。
- 本 ADR 不修改 `docs/plan/IMPLEMENTATION-PLAN.md`；计划状态由维护者统一更新。
