# ADR-0049：上下文图谱（Context Graph UI）

| 项目 | 内容 |
|---|---|
| 状态 | Accepted |
| 日期 | 2026-12-04 |
| 关联 | M2-J2、ADR-0028、`crates/sbot-memory/src/episodes.rs`、`crates/sbot-server/src/rpc.rs`、`crates/sbot-server/web/app.js`、`crates/sbot-server/web/logic.mjs`、`crates/sbot-server/web/logic.test.mjs`、`crates/sbot-server/web/styles.css` |
| 范围 | 仅 Web 控制台的读取与可视化。`memory.episodes` 后端、遍历算法、节点/边上限与存储模型均不改动；`docs/plan/IMPLEMENTATION-PLAN.md` 不修改。 |

## 背景

`memory.episodes` 在给定 `task_id` 时已经返回链式召回：任务、Run、线程、
触发器、产物、审批与派生记忆组成的引用图（`nodes`、`edges`、
`truncated`），节点 ID 为稳定的 `kind:id`。但 Web 控制台此前只能按任务或
关键词读取 episode 摘要，用户无法看到“这次任务关联了哪些来源、它们之间是
什么关系”，也无法把一条来源 ID 作为后续召回的输入。M2-J2 需要在不引入图
数据库或图形库的前提下，把已有的引用边投影成可读、可追溯的界面。

## 决策

| 决策 | 内容 |
|---|---|
| 数据来源 | 唯一数据源为现有 `memory.episodes` RPC，参数固定为 `{ task_id, depth: 2, limit: 10 }`。前端不重新遍历任务/Run/线程，不推断未返回的边；`limit` 仅随请求发送，实际返回仍由后端链式召回的上限决定。 |
| 只读 | 图谱是只读投影：不提供节点/边编辑、不写记忆、不改变任务状态。所有操作只有刷新、跳转到任务与关闭。 |
| 入口 | 任务详情页在 Feedback 卡片之后新增 “Context graph” 卡片，包含说明、`read-only` 标记和 “Open context graph” 按钮；不新增全局导航项，避免把仅对单个任务有意义的视图提升为一级入口。 |
| 弹窗 | `openContextGraph(task)` 复用 `openModal`（`wide: true`）与 `loadingBlock` / `errorBlock` / `replaceModalBody`，沿用现有 modal token 检查和 `handleAuthLost` 处理；加载失败可 Retry，弹窗内提供 Refresh 与 Close。 |
| 默认深度 | 固定 depth 2。深度 1 只能看到直接引用，深度 3 在大型工作区容易触达节点上限并让弹窗过于拥挤；2 能展示“线程 → 兄弟任务”这类多跳关系，又与后端默认值 `DEFAULT_CHAIN_DEPTH` 一致。 |
| 深度列 | 只渲染实际存在的深度列（0/1/2），按深度升序排列。宽屏横向多列、窄屏（≤640px）单列堆叠；使用 CSS Grid，不使用绝对定位或画布。 |
| 节点卡片 | 每个节点显示 kind 徽标（颜色+文字）、标题和完整稳定 ID。标题按 72 字符软截断并用 CSS `text-overflow: ellipsis` 收尾，完整文本放在 `title` 提示中；ID 使用等宽字体并可选中、可换行，避免长 ULID 被截断后无法复制。 |
| 任务链接 | `task` 节点从 `task:<id>` 提取原始任务 ID，链接到 `taskHref(id)`，包括根任务与同线程兄弟任务；其他 kind 不生成臆造的深链，只展示 ID/标题。 |
| 来源追溯 | 在节点列之后单独列出 `artifact`、`memory`、`approval` 节点，展示 kind、标题与稳定 ID，并说明 ID 可回填到召回的检索输入。当前 Memory 页面不支持 `#/memory?focus=<id>`，因此 memory 节点不放置链接，避免点击后无效果。 |
| 边 | 使用 `from / relation / to` 三列表格，ID 等宽并 CSS 截断（完整值在 `title`），relation 以徽标呈现并带方向箭头。表格替代 SVG 连线：引用关系数量小、语义清晰、天然可访问，也避免布局与缩放失真。 |
| 摘要头 | 显示有效节点数、有效边数、请求深度（tooltip 说明实际达到的最大深度）以及 `truncated` / `complete` 标记；`truncated` 使用警示色而非红色（红色保留给 R3、错误与撤销过期）。另以 chips 展示 `countsByKind`。 |
| 空状态 | 无有效节点且无有效边时显示空状态，说明任务尚未产生可追溯引用；节点存在但边为空时仍渲染节点列，并在 Edges 区域显示“无边”。ID 非法或结构损坏的节点/边不渲染。 |
| 纯逻辑 | `logic.mjs` 新增 `groupGraphNodes`、`graphEdges`、`graphNodeLabel`、`graphKindLabel`：按深度分组、按 kind 规范顺序与 ID 排序、按 ID 去重节点、按 `(from,to,relation)` 去重边、丢弃缺失字段或深度非整数/为负的条目。渲染层只消费规范化结果。 |
| 容错 | 后端返回的 `nodes`/`edges` 非数组、元素为 `null`/非对象、必填字段为空、重复 ID 或重复边时，前端静默降级为可渲染子集；所有文本通过 `textContent` 写入，不拼接 HTML。 |
| 样式 | 复用现有 token 与 `.badge`/`.chip`/`.data-table` 约定；kind 颜色仅使用 accent、green、text 三档，红色不参与。新增 `.context-graph-*` 与 `.badge-warn`，无新依赖、无内联样式、无第三方图库。 |
| 测试 | `logic.test.mjs` 增加分组/排序/去重/非法输入/标题与 kind 标签降级测试；`node --check` 覆盖语法，Rust 侧不变。 |

## 后果

- 用户可以直接看到任务周围的引用结构，并从节点或边拿到稳定的 `kind:id`
  作为后续召回/排查的输入；不需要解析日志或逐个打开 Run。
- 视图完全跟随 `memory.episodes` 的既有语义：深度、节点上限与 `truncated`
  的判定仍由后端负责，前端不会把不完整的结果伪装成完整图。
- 不使用图形库意味着没有缩放、拖拽和自动布局。对当前最多 100 个节点、
  深度 ≤3 的引用图，按深度分列加边表格足够；若未来需要大规模交互图，
  应重新评估引入专用图形库的成本。
- 任务链接之外不提供跨页面深链。Memory 页面目前没有 focus 机制，因此在
  该页面支持 `#/memory?focus=` 之前，memory 节点保持纯文本可复制状态。
- 图谱是只读的，不会改变策略、记忆或任务状态；`truncated` 只提示遍历被
  截断，不自动扩大深度或节点上限。
- 纯函数集中在 `logic.mjs`，可以在无 DOM 环境下测试；后续如增加“按 kind
  过滤”或“聚焦某条边”等交互，可复用同一规范化结果扩展。
