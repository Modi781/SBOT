# ADR-0027：不可逆动作的补偿展示与失败告警

> 后续变更：Worker 不再注册 git 工具，`git.add`/`git.commit` 已删除，
> `ToolRegistry::requires_compensation` 机制随之移除；git 写入统一走 `shell.exec`
> 的 R2 审批。本 ADR 保留当时的历史决策。

| 项目 | 内容 |
|---|---|
| 状态 | Accepted |
| 日期 | 2026-12-03 |
| 关联 | M1-G4 |

## 背景

审批卡此前只展示影响摘要与参数预览，`ActionRequest.reversible`/`compensator` 由引擎按
工具名硬编码：只有 `fs.write` 被视为可撤销，其他已实现撤销的工具（文档写入、日历写入、
截图等）在审批时仍显示为不可逆。反过来，`clipboard.write`、`git.add`、`timer.create`、
`timer.cancel` 这类没有补偿实现的本地变更保持 R1，可在无审批的情况下执行。撤销失败时
receipt 会进入 `failed`，但只写审计、不发通知，用户可能在无提示的情况下留下部分完成的
副作用。

## 决策

1. 工具注册表新增补偿策略查询：`compensator(name)` 对已实现撤销的工具返回
   `fs.restore`，包括 `fs.write`、`docx.write`、`xlsx.write`、`pptx.write`、`pdf.write`、
   `calendar.write`、`calendar.delete`、`browser.screenshot`、`screenshot.capture`；
   其余工具（含未知工具）返回 `None`。`is_compensator(name)` 标识补偿工具本身。
2. 注册表新增 `requires_compensation(name)`，显式列出没有补偿实现的变更型 R1 工具：
   `clipboard.write`、`git.add`、`timer.create`、`timer.cancel`。`browser.navigate`
   故意不在列表内：其效果是瞬时的、不落盘，无需升级。
3. 引擎在策略评估前提升风险：R1 且 `requires_compensation` 为真且没有补偿工具时提升为
   R2，随后仍执行凭据导致的 R3 取最大值。R0/R2/R3 不提升，`fs.restore` 作为补偿动作
   本身不提升。提升后的风险进入策略、审计与审批，默认 L2 下这些工具因此必须审批。
4. 审批动作元数据完全由注册表推导：`reversible = compensator.is_some()`，
   `compensator` 直接取查询结果；`impact` 保留原因与凭据文本，并追加补偿说明。可逆时
   为 `undo available via <compensator> within the undo window`，不可逆时为
   `no automatic compensation, manual repair may be required`。
5. 审批卡在影响行下渲染同一策略：可逆且有补偿工具时显示
   `Undo: <compensator> within the undo window.`，否则显示
   `No automatic undo for this action; manual repair may be required.`。审批前不执行工具，
   因此即使本机后端不可用也不影响审批展示。
6. 撤销失败不静默：`undo_receipt_inner` 在 receipt 置为 `Failed` 后创建
   `Anomaly` 通知，标题为 `Undo failed for <task title>`，正文列出失败步骤数与失败
   明细，payload 携带 `task_id`/`receipt_id`/`failures`/`state`。通知创建为尽力而为，
   失败只记 `warn` 日志，不改变撤销响应；既有 `receipt_undo` 审计继续记录
   `undone`/`failures`/`state`。
7. Web 端沿用既有 receipt 视图的 "One or more compensators failed. Manual repair is
   required..." 提示作为手工修复入口；本次只新增收件箱告警，不新增修复自动化。

## 后果

- 审批时用户能直接看到是否存在自动撤销、由哪个工具执行以及撤销窗口；没有补偿的动作
  会明确提示需要人工修复。
- `clipboard.write`、`git.add`、`timer.create`、`timer.cancel` 在默认 L2 自主度下从
  静默执行变为需要审批，交互次数增加，但避免了无法撤销的本地副作用。
- 补偿映射是显式白名单：新增可撤销工具必须同时实现撤销工件并在注册表登记，否则会按
  不可逆处理；新增无补偿的 R1 变更工具也必须加入 `requires_compensation` 才能获得
  审批升级。
- 撤销失败会同时产生 `failed` receipt、审计记录与 Anomaly 通知；用户即使错过即时
  提示，也能从收件箱回到任务并手工修复。
- 通知创建失败不会回滚撤销状态或隐藏失败，失败仍可通过 receipt 状态与审计发现。
