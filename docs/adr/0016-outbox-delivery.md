# ADR-0016：Outbox 投递、退避与死信

| 项目 | 内容 |
|---|---|
| 状态 | Accepted |
| 日期 | 2026-12-03 |
| 关联 | M1-B3、M1-E3/E4、M1-K7、M1-M6 |

## 背景

`outbox` 表与 `Store::enqueue_outbox` 已存在，但没有任何消费者：`mark_outbox_failed`
把行置为 `failed` 后不再重试，`list_pending_outbox` 只读取 `pending`，失败消息永久
滞留；也没有死信、告警或按信道限流。飞书/邮件回复与通知投递因此无法可靠落地。

## 决策

1. 投递负载统一为 `{"adapter":"<registry name>","message":<OutboundMessage>}`，
   由 `sbot_server::outbox::OutboxPayload` 编解码；适配器名称来自
   `ChannelRegistry`，不在 outbox 表增加传输专用列。
2. 入队与产生它的领域写入使用同一 SQLite 写事务（`enqueue_outbox` 内部追加
   `outbox_queued` 事件），提交后由独立 worker 读取已提交行，保证“事务内排队、
   提交后发送”。
3. worker 先用 `claim_outbox` 原子地把 `pending` 改为 `sending`，再调用适配器；
   投递成功写 `outbox_sent`，失败按指数退避（base × 2^(attempts-1)，封顶
   `max_backoff`，加基于条目 ID 的确定性抖动）回到 `pending` 并写
   `outbox_queued{transition:"retry"}`。
4. 达到 `max_attempts`（默认 5）后进入终态 `dead_lettered`，写
   `outbox_dead_lettered` 事件，并创建 `NotificationCategory::Anomaly` 通知
   （含 outbox id、适配器、尝试次数、错误摘要；不含消息正文）。通知写入失败只
   记日志，不阻塞后续条目。
5. 未知适配器、无法解析的负载、`delivered=false` 回执都视为失败，走同一退避/
   死信路径；未知适配器不会静默丢弃。
6. 每个适配器一个令牌桶（默认 5 条/秒，0 表示不限速）；额度不足的条目保持
   `pending`，下一轮再投，不计失败次数。
7. 崩溃恢复：启动时 `requeue_inflight_outbox` 把所有 `sending` 行改回 `pending`
   并写 `outbox_queued{transition:"requeued"}`；语义为至少一次，重复投递由适配器
   的幂等键/上游去重兜底。
8. daemon 始终注册 CLI 适配器，飞书/邮件仅在现有环境配置构造成功时注册；worker
   使用独立取消令牌，随 daemon 退出停止。日志只记录 id、适配器名与错误文本。
9. 不新增迁移：`outbox.state` 是 TEXT，新增 `dead_lettered` 取值向后兼容。

## 后果

- 失败投递不再永久滞留，用户能在收件箱看到死信告警。
- 至少一次语义允许崩溃窗口内的重复投递；M1 接受，适配器应使用
  `idempotency_key`/消息 ID 去重。
- 令牌桶在内存中，重启后重置；单 worker 假设在 M1 成立，M2 引入多 worker 时需
  改为数据库租约或外部限流。
- 死信保留在 outbox 表中，后续可通过管理接口重放；M1 只提供审计事件与通知。
