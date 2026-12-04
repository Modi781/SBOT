# ADR-0060：技能控制台（M2-K 审核 UI）

| 项目 | 内容 |
|---|---|
| 状态 | Accepted |
| 日期 | 2026-12-04 |
| 关联 | M2-K、ADR-0059（技能草案抽取与审核）、`crates/sbot-server/web/app.js`、`crates/sbot-server/web/logic.mjs`、`crates/sbot-server/web/logic.test.mjs`、`crates/sbot-server/web/styles.css`、`docs/plan/IMPLEMENTATION-PLAN.md`（不修改） |
| 范围 | 仅 Web 控制台：技能列表、详情、草案编辑、抽取、激活、归档与新版本入口；不新增 RPC、表或迁移，不实现步骤编辑器、技能执行/重放、删除入口。 |

## 背景

M2-K1/K2 已经提供完整的技能后端：`skills.extract/list/get/update/activate/archive/new_version`，`Skill` 包含 `skill_key` lineage、单调递增的 `version`、`draft|active|archived` 状态、已脱敏裁剪的步骤、声明式权限包络和 `source_task_id`。但这些能力此前只有 RPC 与 `sbot skills ...` CLI 入口，用户在桌面控制台里无法查看草案、比较版本或完成“审核 → 激活”的闭环。

本 ADR 只补齐控制台审核面。技能仍然不是执行单元：列表、详情和激活都不会运行工具、重建 Run 或复用抽取时的历史审批。K3 的执行/重放与审批重校验不在范围内。

## 决策

| 决策 | 内容 |
|---|---|
| 路由与导航 | 新增 `#/skills` 与侧栏 “Skills”（glyph `Sk`）。进入路由时调用 `skills.list`，不传 `state`，一次取回全部状态，`limit` 为 500（与后端上限一致）。错误沿用路由级错误面板与 Retry；页头提供 Refresh。 |
| 状态筛选 | 列表在客户端按 `draft`/`active`/`archived` 过滤，另提供 `all`。筛选页签显示各状态数量；切换只重绘当前数据，不重新请求，避免为简单的视图切换增加 RPC。 |
| 列表卡片 | 每张卡展示名称、`skill_key` 与版本、状态徽章、项目（有 `project_id` 时链接到项目页）、工具名摘要、最大风险徽章、是否要求审批徽章、来源任务链接（有 `source_task_id` 时）和更新时间。不含步骤参数正文。 |
| 列表操作 | 草稿显示 Activate、Archive；激活版本显示 Archive、New version；归档版本显示 New version。View 始终可用。不提供 Delete：后端没有 `skills.delete`，归档是保留历史的终点，删除/清理留给后续显式设计。 |
| 详情弹窗 | 通过 `skills.get` 加载，宽版 modal。标题为名称，副标题为 lineage 与版本；元信息含状态、版本、`skill_key`、项目链接、来源任务链接、创建者与更新时间。正文展示描述、权限包络和步骤。 |
| 权限展示 | 工具列表、`max_risk`、`requires_approval` 分别以 chip/徽章展示，并用 `skillPermissionSummary` 给出紧凑摘要。明确提示这是声明式包络，激活不会预批准任何步骤，未来执行仍必须重新经过策略与审批。 |
| 步骤展示（只读） | 每个步骤显示序号、工具名、风险徽章、审批标记（approved / rejected / no approval）、摘要，以及折叠的 `<pre>` 参数。参数按 `SKILL_ARGUMENT_MAX`（2000 字符）裁剪，并标明已由抽取器脱敏；无法解析的超大参数按字符串原样展示。控制台不提供步骤编辑。 |
| 草案编辑 | 仅 `draft` 可进入编辑弹窗。表单包含名称与描述，调用 `skills.update` 且只发送这两个字段，因此服务端保留原有 `steps` 与 `permissions`；空描述表示清空。弹窗展示只读步骤数量，并说明步骤替换需通过 `skills.update` API（CLI 的 `sbot skills update` 目前只覆盖名称/描述）。 |
| 抽取入口 | Done 任务页显示 “Extract skill”，先确认再调用 `skills.extract { task_id }`。`#/skills` 另有 “Extract from task” 折叠表单，输入任务 id 调用同一 RPC。成功后刷新列表、显示通知并直接打开新草案详情。重复抽取仍由服务端按 `source_task_id` 幂等处理；无工具轨迹或非 Done 任务返回错误并就地展示。 |
| 激活/归档/新版本 | 分别调用 `skills.activate`、`skills.archive`、`skills.new_version`。成功后用响应中的 skill 更新本地列表，再重新 `skills.list` 获取权威状态（激活会把同 lineage 旧 active 变为 archived，必须刷新同 lineage 的其他行）；详情重新 `skills.get`。New version 成功后切换到新草案详情，提示编辑后再激活。 |
| 本地与控制器门控 | 所有变更按钮在 `state.isLocal` 为 false 时禁用并显示 local-only 标记；本地控制台对应 controller。服务端仍按 ADR-0059 强制 `task.write`、controller 与 local-only，UI 的禁用只是提前反馈，不是安全边界。远程 viewer 仍可 `list/get` 并打开详情只读查看。 |
| 刷新与错误 | 变更成功先显示通知，再刷新列表/详情；不做乐观状态修改。列表操作失败进入页面级错误条，详情/编辑弹窗内失败显示在弹窗错误区（含 local-only 说明），并重新启用按钮。 |
| 纯函数与测试 | `logic.mjs` 新增 `skillStateLabel`、`skillPermissionSummary`、`skillStepRows`：前者安全映射状态标签；中者支持 permissions 或完整 skill，去重工具并输出“工具数 · 最大风险 · 审批要求”；后者校验步骤、跳过无效项、格式化/裁剪参数并返回是否裁剪。`logic.test.mjs` 覆盖正常、缺失、畸形、重复、超长与空输入。 |
| 不做的事项 | 不新增步骤编辑器、不执行/重放技能、不提供删除、不改 RPC/CLI/迁移，不修改 `docs/plan/IMPLEMENTATION-PLAN.md`。激活只改变审核状态，不是执行授权。 |
| 样式与依赖 | 复用现有 card、tab、modal、badge 与 tool-card 折叠样式，只新增技能列表/步骤/只读编辑区样式和窄屏下抽取表单纵向排列；不引入新依赖。 |

## 后果

- 用户可以在桌面控制台完成“抽取草案 → 查看步骤与权限 → 编辑名称/描述 → 激活或归档”的完整审核闭环，不再需要手工调用 RPC 或 CLI。
- 列表一次最多展示 500 个版本；超过时由服务端截断。筛选在前端进行，不会遗漏已加载数据，但也不会请求第 501 条之后的记录；需要完整历史时应使用 CLI/API 分页或提高后续设计中的分页能力。
- 没有删除入口：错误或过期的技能只能归档，数据库行与事件继续保留。这与 ADR-0059 的“版本内容不可原地改写”一致，但也意味着长期运行后需要额外的清理/导出策略。
- 控制台不能编辑步骤，只能改名和描述；需要替换步骤时必须使用 `skills.update` API 并传入完整 `steps`。只读步骤数量和详情展示确保用户不会误以为步骤已被控制台修改。
- 远程配对客户端只能只读浏览技能；移动端可以审核内容但修改必须回到本地主机。这是 ADR-0059 的 local-only 约束在 UI 上的直接体现。
- 技能详情中的参数是抽取器脱敏并裁剪后的副本，不能作为原始审计证据；需要追踪原始调用时通过来源任务链接跳转到任务时间线，并受既有访问控制约束。
- 每次变更后都重新加载列表和详情，能正确反映同 lineage 的激活/归档联动，但会产生额外的 `skills.list`/`skills.get` 请求；对审核频率而言可接受，且避免客户端维护复杂的 lineage 状态机。
- 本次为纯 UI 变更：回滚只需移除路由、导航项与相关前端代码，RPC、CLI、数据库与既有技能数据不受影响。
