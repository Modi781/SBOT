# ADR-0055：项目驾驶舱（M2-G3）

| 项目 | 内容 |
|---|---|
| 状态 | Accepted |
| 日期 | 2026-12-04 |
| 关联 | M2-G3、ADR-0053、ADR-0054、`crates/sbot-server/web/app.js`、`crates/sbot-server/web/logic.mjs`、`crates/sbot-server/web/logic.test.mjs`、`crates/sbot-server/web/styles.css`、`docs/plan/IMPLEMENTATION-PLAN.md`（不修改） |
| 范围 | 仅 Web 控制台的项目列表与项目详情（`#/projects`、`#/projects/<id>`）；不改动 `projects.overview` 后端、存储模型、RPC 参数或能力校验。 |

## 背景

M2-G1 提供了项目聚合、策略默认、成员与归档/恢复，M2-G2 增加了项目记忆分区、线程/交付物/上下文包/决策归属以及 `projects.overview` 聚合 RPC。但 Web 项目详情仍使用 `projects.get` + `projects.tasks` 两次调用，只展示任务卡片与一串 `kind: item_id` 徽标，项目记忆没有入口，也无法编辑名称、目标、策略和成员。

M2-G3 需要把项目详情变成“项目驾驶舱”：一次读取项目的任务、交付物、决策、线程、上下文包、项目记忆与成员，同时保持现有的归档/恢复/删除边界，并避免为每个项目额外拉取详情（N+1）。

## 决策

| 决策 | 内容 |
|---|---|
| 概览优先加载 | 项目详情以 `projects.overview { project_id }` 为主数据源，单次调用取得 project、policy、members、status、任务（服务端上限 200）、items 及 `items_by_kind`、项目记忆（上限 200）、counts 与 `generated_at`。Web 端把响应规范化为 `state.projectDetail`，任务、分区计数与项目记忆来自同一快照，避免各区块数字不一致。 |
| 降级路径 | 仅当 RPC 返回 JSON-RPC `-32601`（`method_not_found`，旧版 daemon）时回退到 `projects.get` + `projects.tasks`，并用 `items` 重建分区。该路径没有项目记忆与 `generated_at`，页面显示 “detail fallback” 徽标并说明记忆不可用；其他错误（鉴权、404、网络）不做静默回退，直接由现有 `screenError` 卡片展示并保留 Retry。 |
| 页面结构 | 详情页顺序为：头部（名称、状态、策略摘要、成员数与成员 chips、创建者/时间、更新时间、目标、概览生成时间、操作按钮）→ 统计行 → 任务 → 交付物/决策/线程/上下文包双列网格 → 项目记忆 → 成员/策略卡片。宽屏使用 CSS Grid（`minmax(300px, 1fr)`），≤760px 单列堆叠；不引入新依赖、不使用内联样式。 |
| 统计行 | 统计行固定六格：Tasks、Deliverables、Decisions、Threads、Context packs、Project memories。计数直接复用分组结果与 `tasks`/`memories` 数组的有效条目数，由纯函数 `projectOverviewStats` 生成，保证与下方列表一致。 |
| ID 优先渲染 | `items_by_kind` 只返回 id，因此交付物、决策、线程以稳定 id（等宽字体、可换行、`title` 提示完整值）为主展示；不为标题做逐项 `task.get`/`receipt.get`，避免 N+1。上下文包 id 链接到既有 `#/context-packs/<id>`；任务链接到 `#/tasks/<id>`。决策 id 暂不生成任务深链（概览不返回 approval→task 映射），线程保持纯文本（任务列表尚无 thread 过滤）。区块标题旁标注 “Artifact ids only / Approval ids only / Thread ids only”，明确标题需回任务查看。 |
| 项目记忆 | 记忆卡片展示 title、state、kind、tier、confidence、scope、更新时间与内容预览（截断 260 字符）。Memory 页当前没有 `focus`/`q` 深链支持，因此不伪造单条记忆链接，只在区块头部提供 “Open memory” 进入记忆列表。 |
| 成员与策略编辑 | 创建与编辑共用 `openProjectEditor(project?)`：名称、目标、默认自治（L0-L4）、默认风险上限（R0-R3）、memory_scope、逗号分隔成员。编辑时预填当前值并调用 `projects.update`；策略字段整体发送，空字段组成 `{}` 以清除默认值，目标发送空字符串以清除。成员经 `parseProjectMembers` 去重，再由既有 `validateProjectDraft` 做本地校验（必填、长度、枚举、100 人上限）。创建仍调用 `projects.create`，提交后清理 `projectDetail` 并跳转详情。 |
| 操作与本地限制 | 编辑、归档、恢复对 controller 开放（与 ADR-0053 的后端能力一致）；远程会话仍显示 `local only` 提示。删除按钮在 `state.isLocal === false` 时禁用，并在确认框中说明只解除项目归属、保留任务历史。归档/恢复成功后刷新路由，使状态徽标、统计和任务可用性同步更新。 |
| 列表页 | 列表继续使用 `projects.list`，不做逐项目 `projects.overview`。新增汇总卡：Projects、Active、Archived、With defaults、Members，由纯函数 `projectListSummary` 基于列表已有字段统计。项目卡片继续展示状态、目标、策略摘要、成员数与更新时间；任务/交付物计数仅存在于详情，从而避免 N+1。 |
| 纯逻辑与测试 | `logic.mjs` 新增 `formatProjectMembers`、`projectItemGroups`、`projectOverviewStats`、`projectListSummary`：分组去重、未知 kind/空 id/非数组容错、`items_by_kind` 与 `items` 合并、统计键顺序稳定、列表汇总。`logic.test.mjs` 覆盖正常、缺失、畸形输入与计数结果。`node --check`、`node --test` 为前端验证；Rust 侧无改动。 |

## 后果

- 项目详情一次 RPC 即可渲染完整驾驶舱，减少首屏往返；任务上限 200、items 上限 1000、记忆上限 200 仍由服务端控制，前端不额外放大响应。
- 统计行与列表来自同一份规范化数据，不会出现“统计说 3 个交付物、列表却只有 1 个”的分叉；旧 daemon 的降级路径也会用 `items` 重建分区，只是缺少记忆区块。
- 交付物/决策/线程暂时只有 id，这是 `items_by_kind` 的契约而非 UI 缺陷；将来若增加批量 metadata 或标题解析 RPC，可在不改页面结构的情况下替换 `renderProjectIdList` 的数据源。
- 不做逐项详情请求意味着任务成本只在客户端已经缓存 receipt/详情时显示；这是“避免 N+1”与“展示成本”之间的明确取舍，页面在任务区块说明成本何时出现。
- 策略整体替换语义与 `projects.update` 一致：清空 autonomy/risk/memory_scope 会真正移除对应默认值；目标清空会写入 `NULL`，而不是保留旧目标。
- 删除仍仅限本地控制台，归档/恢复/编辑允许远程 controller；若后续收紧权限，只需调整按钮的 disabled/title 或后端能力，不影响数据结构。
- 项目记忆没有单条深链；在 Memory 页面支持 focus 之前，用户从项目页进入记忆列表后需要自行搜索标题。后续可复用本 ADR 的记忆卡片结构增加 `#/memory?focus=`。
