# ADR-0047：运维中心（Ops）聚合总览

| 项目 | 内容 |
|---|---|
| 状态 | Accepted |
| 日期 | 2026-12-04 |
| 关联 | M2-M4、原型 31、ADR-0044、ADR-0045、ADR-0046、`crates/sbot-server/web/app.js`、`crates/sbot-server/web/logic.mjs`、`docs/adr/0018-audit-retention-and-export.md` |

## 背景

M2-M1（健康中心）、M2-M2（成本控制台）与 M2-M3（工作区导出）已经分别落地，
但运维入口分散在 `#/health`、`#/watchdog` 和 Settings 的不同区块。操作员需要
一个类似原型 31 的总览页，在一次加载中看到“服务是否健康、今天/本月花了多少、
预算是否告警、Provider 角色是否配置、Watchdog 是否有异常、导出和诊断入口在哪”，
同时避免把现有的健康/成本编辑逻辑再复制一遍。

## 决策

| 决策 | 内容 |
|---|---|
| 路由与导航 | 新增独立路由 `#/ops` 和导航项 “Ops”（glyph `Op`），放在 Health 与 Settings 之间。`parseRoute`、`routeKey`、`renderCurrentScreen`、`loadForRoute` 与 Inspector 都显式处理 `ops`；未知路由仍回退 inbox。 |
| 聚合而非新后端 | 不新增 RPC。总览只调用既有包装：`health.status`、`cost.summary`、`watchdog.status`、`server.info`，使用 `Promise.allSettled` 并行加载，一个失败不阻塞其他卡片。所有接口沿用既有授权：`server.info` 无工作区参数，其余使用当前 `workspace_id`。 |
| 数据落点 | 成功结果写回既有 `state.health`、`state.costs`、`state.watchdog`、`state.serverInfo`，供 Health、Watchdog、Settings 复用，不建立第二套数据模型；失败信息单独放在 `state.opsErrors`，重试中状态放在 `state.opsLoading`。 |
| 分节错误隔离 | 每个数据源对应卡片独立显示 `errorBlock` + 局部 Retry；如果之前已有成功快照，则保留快照并提示“Showing the last successful snapshot”。只有鉴权失败（401/403）向上抛出并进入统一登录/配对门禁，避免每个卡片都弹出登录提示。 |
| 不重复既有屏幕 | Ops 只展示摘要与跳转，不复刻 Health 的通道/设备探针列表、Settings 的预算编辑和导出表单、Watchdog 的干预审计表。健康与预算的详细操作通过 “Open Health”“Open Cost settings” 跳转；Watchdog 只显示最近 3 条告警并复用 `openDiagnosis(task_id)`。 |
| 成本与预算摘要 | `cost.summary.total_micros`、`budget.today_micros`、`budget.month_micros` 显示为 USD；日/月百分比由纯函数 `opsBudgetView` 计算，未配置限额显示 `unset`，告警沿用 `budget.alert` 与 `alert_at_percent`（默认 80）。文案明确“receipted action cost、UTC 日/月边界”，与 ADR-0045 口径一致。 |
| Provider 角色 | Provider 来自 `health.status.providers`，按 `default / worker / router / utility / judge` 固定顺序补全；缺失角色显示 `not configured`，额外角色按后端顺序追加。排序与补全由纯函数 `opsProviderRows` 负责。 |
| Watchdog 摘要 | 展示 running、last tick、active runs、告警总数；最近 3 条告警由 `opsWatchdogAlerts` 归一化（action、reason、time、task/run 引用），按时间倒序，`task_id` 存在时提供 Diagnose。完整告警、阈值与干预列表仍在 `#/watchdog`。 |
| 导出与诊断入口 | “Diagnostics export”“Workspace export”“Audit export” 是跳转到 Settings 对应区块的入口，不复制导出表单；Settings 增加稳定的区块锚点 `settings-cost`、`settings-diagnostics`、`settings-workspace`、`settings-audit`，并用 `#/settings?focus=<key>` + `scrollIntoView` 聚焦。既有 Settings Cost 的 CSV/JSON 导出保留为唯一完整表单；Ops 的成本导出快捷按钮只调用既有 `cost.export`，通过小型弹窗输入路径。 |
| 审计导出 | 为满足总览的“导出/诊断”入口，Settings 增加轻量 Audit 区块，调用既有本地 `audit.export`（JSON Lines、脱敏、父目录必须存在）并显示 path/bytes/entries；不实现 M2-O1 的完整会话审计浏览。该动作继承 daemon 的 local-only + controller 约束。 |
| 本地与脱敏 | 所有导出都是本地文件写入，远程 token 会收到 `local_only` 错误；UI 在 Ops 与 Settings 中标注 local-only，并提示诊断/审计包虽已脱敏仍可能含本地元数据，分享前需复核。 |
| 移动端 | 新增 `.ops-grid`：桌面为 `auto-fit minmax(320px, 1fr)` 双列/多列，窄屏切为单列；卡片头与操作按钮自动换行，告警条目与导出入口纵向排列，表格沿用 `.table-wrap` 横向滚动。复用 `screenHead`、`card`、`kv`、`badge`、`button`、`errorBlock`、`emptyBlock`、`setBusy`、`reportError`、`confirmDialog`。 |
| 纯逻辑与测试 | `logic.mjs` 新增 `opsBudgetView`、`opsProviderRows`、`opsWatchdogAlerts`；`logic.test.mjs` 覆盖限额百分比/告警文案、Provider 补全与额外角色、最新告警排序与缺省字段。Node 测试不依赖 DOM。 |
| 范围 | 后端、协议、Store 与 `crates/sbot-client` 均不改动；这是前端聚合页。`docs/plan/IMPLEMENTATION-PLAN.md` 由维护者统一更新，本 ADR 不修改计划文件。 |

## 后果

- 操作员从“在三个屏幕间来回找状态”变为一次 `#/ops` 总览，异常卡片可局部重试，
  不必因为某一路 RPC 失败而刷新整页或丢失其他数据。
- 单一数据源与“只链接、不复制”原则避免 Ops 与 Health/Settings 出现不一致的
  探针按钮、预算表单或导出结果；代价是 Ops 不能完成所有操作，需要一次跳转。
- 进入 Ops 会并行触发 4 个 RPC；`health.status` 含 SQLite 完整性检查，成本摘要
  含聚合查询，因此仍只在进入路由或手动 Refresh 时加载。失败时保留旧快照，避免
  网络抖动把页面变空。
- 分节错误隔离让部分失败可见（例如仅 `server.info` 失败），但用户需要理解
  “stale snapshot” 提示；鉴权失败仍统一退出，防止在已失效会话上继续操作。
- 预算百分比只反映已写入 receipt 的成本，不含未记账的 provider 实时消耗；
  UTC 边界可能让本地午夜的消费出现在相邻日期，和 ADR-0045 的已知限制一致。
- 审计导出 UI 提前提供最小可用入口，M2-O1 的完整 Web 会话/审计浏览仍保留；
  两处都必须遵守 local-only 与脱敏约束，后续若重构应复用同一导出路径。
- 移动端单列布局让长卡片可读，但 Ops 页面比 Health/Watchdog 更长；通过锚点
  跳转和分区标题减轻滚动负担。
- 新增的 Settings 锚点是前端内部约定，不构成协议或持久化契约；修改区块 ID 时
  需同步 `SETTINGS_SECTION_IDS`，否则跳转退化为打开 Settings 顶部。
