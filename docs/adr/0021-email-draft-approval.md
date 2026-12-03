# ADR-0021：邮件草稿审批与 Outbox 投递

| 项目 | 内容 |
|---|---|
| 状态 | Accepted |
| 日期 | 2026-12-03 |
| 关联 | M1-E4、M1-B3 |

## 背景

邮件信道已能通过 SMTP 发送并支持 `In-Reply-To`/`References`，但缺少“先起草、人工审批、
再发送”的本地工作流。若在 RPC 中直接调用 SMTP，审批路径、重试和死信都会绕开现有
Outbox 与审计。

## 决策

1. 新增 `email_drafts`（迁移 0008）保存收件人、主题、正文、回复头、状态、创建人与时间。
2. 状态机：`draft → pending_approval → approved → queued`，或
   `pending_approval → rejected`；只允许前向迁移，非法迁移返回冲突错误。
3. `email.draft.create/list` 用于起草与查看；`submit` 进入审批并创建
   `needs_decision` 通知；`approve`/`reject` 仅本地或 Controller 可调用。
4. `approve` 不直接连接 SMTP：它把草稿转换为 `OutboundMessage`
   （`to/subject/in_reply_to/references`），以 `email-draft:<id>` 幂等键写入 Outbox，
   然后把草稿置为 `queued`。实际发送、重试与死信由 Outbox worker 负责。
5. 主题/收件人/引用头拒绝空值、超长与 CR/LF 注入；正文上限 64 KiB，引用最多 50 条。
6. 审批与拒绝写审计（`email_draft_approved/rejected`）；审批通知进入现有收件箱与简报。

## 后果

- SMTP 不在 RPC 线程内阻塞，审批过的邮件获得与其它外发消息一致的退避/死信语义。
- `queued` 表示已交给 Outbox，不保证 SMTP 已成功；最终状态以 Outbox 事件/死信告警为准。
- M1 不实现 IMAP IDLE；轮询已满足“IDLE/轮询”二选一，IDLE 可在 M2 作为延迟优化补充。
