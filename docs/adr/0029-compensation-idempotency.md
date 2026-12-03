# ADR-0029：补偿幂等、撤销重试与邮件投递取消

| 项目 | 内容 |
|---|---|
| 状态 | Accepted |
| 日期 | 2026-12-03 |
| 关联 | M1-G3、ADR-0016、ADR-0021、ADR-0027 |

## 背景

文件写入、文档写入与日历写入通过 `fs.restore` 补偿；撤销会写入 `receipt_undo` 审计，
失败时还会发出 Anomaly 通知。但 `undo_receipt_inner` 只接受 `Available` 状态，部分失败
后 receipt 进入 `Failed`，用户修复备份或工具故障后无法再次撤销，只能手工处理剩余副作用。
重复撤销已完成的 receipt 也会报错，调用方难以安全重试。

邮件草稿批准后通过 outbox 投递，幂等键为 `email-draft:<draft id>`，状态从
`Approved` 变为 `Queued`，但没有任何取消入口。用户在宽限期内改变主意时，只能等待投递，
或者直接面对已发送的事实。

## 决策

1. `receipt.undo` 接受 `Available` 与 `Failed` 两种状态。`Failed` 的重试只处理仍未补偿的
   动作：循环继续跳过 `reversible == false` 或 `compensated == true` 的动作，已成功的动作
   保持 `compensated`，剩余动作重新执行补偿工具。
2. 重试成功后，只要所有动作都已补偿，receipt 置为 `Undone`；仍有失败则保持 `Failed`，
   并再次发出 `Undo failed for <task title>` 的 Anomaly 通知。每次都通知，避免用户误以为
   重试静默成功；`receipt_undo` 审计记录本次的 `undone`、`failures` 与 `state`。
3. 对已 `Undone` 的 receipt 再次撤销是幂等成功：返回当前 receipt、`undone = 0` 与空
   `failures`，不再执行补偿、不改变状态、不发通知。`NotReversible` 与 `Expired` 仍然
   返回错误。
4. 撤销窗口对 `Available` 与 `Failed` 保持一致：仍以 `undo_expires_at` 为准，默认
   24 小时。过期后的重试返回到期错误；`Undone` 的幂等返回不受窗口影响。
5. Store 新增 `cancel_outbox_by_key(workspace_id, idempotency_key)`，返回
   `OutboxCancelOutcome`：
   - `NotFound`：不存在该幂等键；
   - `AlreadySent`：已投递，拒绝取消；
   - `InFlight`：投递 worker 已把状态置为 `sending`，拒绝取消；
   - `Cancelled(entry)`：`pending`/`failed`/`dead_lettered` 统一改为
     `dead_lettered`、清空 `next_attempt_at`，不增加 `attempts`（取消不是投递失败）。
   取消写入 `outbox_dead_lettered` 事件，payload 为
   `{"transition":"cancelled","reason":"cancelled before delivery"}`。重复取消会再次执行
   同一 dead-letter 更新并返回 `Cancelled`，保持幂等。
6. Store 新增 `cancel_email_draft(id, reason)`：已 `Rejected` 直接返回；`Draft`、
   `PendingApproval`、`Approved`、`Queued` 都可直接转为 `Rejected`，写入
   `rejected_at`/`updated_at`/`error`（缺省 `cancelled`），并发出
   `email_draft_updated` 事件。该转换不走通用 `can_transition_to`，因为取消是用户意图，
   不是审批拒绝。
7. 新增 RPC `email.draft.cancel`（`task.write`、controller）与 CLI
   `sbot email cancel <draft_id> [--reason]`（沿用现有 `sbot email <action>` 结构，
   不新增 `draft` 子层）。Handler 按草稿状态处理：
   - `Draft`/`PendingApproval`：直接取消草稿；
   - `Approved`/`Queued`：以 `email-draft:<id>` 调用 outbox 取消。
     `Cancelled` 后取消草稿；`Approved` 且 outbox `NotFound` 时仍可取消草稿；
     `Queued` 且 outbox `NotFound` 视为可能已投递，返回 40901 `already_sent`；
     `AlreadySent` 返回 40901 `already_sent`；`InFlight` 返回 40901 `in_flight`；
   - `Rejected`：幂等成功，返回草稿。
   成功路径追加 `email_draft_cancelled` 审计，记录 `draft_id`、`reason` 与
   `outbox_outcome`。
8. 客户端新增 `cancel_email_draft` 类型化封装。Web 控制台当前没有邮件草稿视图，本次不
   新增前端入口。

## 后果

- 部分失败的撤销可以安全重试：用户只需修复导致失败的备份或工具问题，无需重新执行整个
  任务，也不会重复补偿已经成功的动作。
- 重复调用 `receipt.undo` 不再因 `Undone` 报错，自动化与用户重试都能得到稳定结果；代价
  是重复调用仍会写一条 `receipt_undo` 审计（`undone = 0`）。
- 失败重试会重复发出 Anomaly 通知，可能产生多条告警；这是刻意选择的“失败不静默”，
  用户确认修复后通知才会停止。
- 邮件取消依赖 outbox 幂等键，草稿与投递行始终一一对应；已进入 `sending` 或已 `sent`
  的投递明确拒绝取消，避免“界面显示已取消但邮件已发出”的不一致。
- 取消写入 dead-letter 而不是删除 outbox 行，保留了投递轨迹与审计；`attempts` 不变，
  统计不会把用户取消计为投递失败。
- 24 小时撤销窗口保持不变；本次只改变失败后的可重试性与已完成后的幂等语义。
- 取消草稿会同时更新草稿状态与 outbox 状态，但两步不在同一事务内：outbox 取消成功后
  草稿更新失败时，outbox 已 dead-letter，用户可重试取消草稿；反向顺序不采用，以避免
  “草稿已取消但邮件仍会投递”。
