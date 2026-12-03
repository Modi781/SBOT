# ADR-0040：同步与离线的命令队列（有序重放与幂等边界）

| 项目 | 内容 |
|---|---|
| 状态 | Accepted |
| 日期 | 2026-12-04 |
| 关联 | M1-K7、ADR-0029、ADR-0039、`crates/sbot-server/web/logic.mjs`、`crates/sbot-server/web/app.js` |

## 背景

M1-K7 已有的同步能力包括：服务端 25 秒心跳、Web 端 30 秒心跳超时与指数退避重连、
`sync.since` 断点追平、`task.create` 幂等键、任务/审批状态机，以及“服务端事件为
准”的状态合并。缺口是离线期间的写操作：daemon 或隧道短暂不可达时，用户点击
暂停、停止、重试等按钮只会得到网络错误，重连后需要凭记忆重新操作，容易漏掉或
重复。

本 ADR 增加一个**有界、持久化、按序重放**的离线命令队列，只接纳少量可安全重复
的变更，重连后先重放再 `sync.since`，让服务端事件覆盖本地乐观状态。

## 决策

| 决策 | 内容 |
|---|---|
| 白名单 | `isQueueableRpc(method)` 只接受 `task.stop`、`task.stop_all`、`task.pause`、`task.resume`、`memory.update`、`settings.update`。这些方法要么幂等，要么受服务端状态机约束（重复 pause/stop 返回同一状态或安全失败），失败不会再次触发外部副作用。 |
| 显式排除 | `task.create`、`task.retry`、`approval.respond`、`approval.batch_respond`、`receipt.undo`、`pairing.*`、`email.*`、`task.purge` 以及任何未列入白名单的方法一律不排队。`task.retry` 会创建新任务，超时重放可能重复建任务，因此即使服务端可能已处理也绝不排队。审批、撤销、发信、配对和永久删除是安全敏感或一次性副作用，必须在用户看到当前服务端状态后在线提交；离线时直接报错，不做“稍后自动执行”。 |
| FIFO 与上限 | `OFFLINE_QUEUE_MAX = 50`。`enqueueOfflineCommand` 追加到队尾并保留原始顺序；队列已满时丢弃**最旧**条目并返回 `dropped: true`，保留最近意图。输入队列不被修改；每条命令带 `id`、`method`、`params`、`queued_at`。 |
| 持久化 | 队列写入 `localStorage` 的 `sbot.offline.queue`（`OFFLINE_QUEUE_KEY`）。读取时 `try/catch` 解析、要求 JSON 数组，并逐条校验方法在白名单内且 `params` 是对象；畸形条目直接丢弃。存储不可用或配额失败只影响持久化，内存队列仍工作。 |
| 入队条件 | 仅 `fetch` 的网络失败或超时（`AbortError`）进入入队分支；HTTP 4xx/5xx 响应、401/403、JSON-RPC error 都不入队。重放调用带 `replaying: true`，网络失败时不会再次入队，避免队列自我增殖。 |
| 重放时机 | WebSocket `open` 时状态立即切到 online，随后启动重放；`onSocketOpen` 先 `await flushOfflineQueue()` 再执行既有 `syncSince` 追平。因此队列中的变更先到服务端，`sync.since` 与后续 push 看到的是其结果。`window online` 事件也会主动触发一次重放，不必等待 WS 重连。同一时刻只允许一个重放任务；并发调用共享同一个 Promise。 |
| 401/403 | 停止重放并保留剩余队列。401 会走既有认证失效流程：清除 token（`clearToken`）并同时清空队列，这是“token 被清除”的明确例外；403（策略/权限）不做自动清理，避免把可能在本地 console 或更高权限会话下合法的命令丢掉。 |
| 404/409 | 视为已解决（服务端权威）：对象已不存在或状态已转移，命令不再有意义，移除该条并继续下一条。 |
| 网络错误 | 停止重放，保留剩余条目，等待下一次重连；不记录为永久失败。 |
| 其他错误 | 移除该条并发出 `{ type: "queue-error", entry, error }`，UI 以非阻塞提示告知“队列中的某条命令回放失败”，不阻塞后续条目。 |
| 幂等与状态机 | 队列不是唯一保障，而是第二道防线：服务端仍按状态机拒绝非法转移，`task.create` 等仍依赖幂等键；队列只减少“离线时完全无法表达意图”，不把任何非幂等动作变成可重放。 |
| 服务端权威 | 重放成功后不把本地返回值当作最终状态；`sync.since`、push 事件和随后的路由加载覆盖本地数据。审批结果、任务终态、撤销状态始终以服务端事件为准。 |
| UI | `client.queuedCount` 暴露当前条数；状态栏在 `queuedCount > 0` 时显示 “N command(s) queued while offline; they/… will replay in order after reconnect.”（`role="status"`、`aria-live="polite"`）。队列清空后提示自动消失，不阻塞操作。入队成功的调用点显示“已排队，将在重连后按序回放”，不再显示“已暂停/已停止”这类未发生的成功文案。 |
| 会话边界 | `clearToken()` 清空内存队列与 `localStorage`；认证失效、URL 携带新 token、gate 手动登录等重置/切换身份的路径都会清除旧队列，避免把上一个会话的意图交给新 token 执行。 |

## 后果

- 离线时用户仍能表达“停止/暂停/恢复/重试/记忆变更/设置变更”，重连后按点击
  顺序执行；延迟执行是显式的：状态栏常驻队列条数，用户知道命令尚未生效。
- 队列有界且保留最新意图：连续点击只会挤掉最早的命令，不会无限占用
  `localStorage`；`enqueueOfflineCommand` 通过 `dropped` 标记把“丢弃了最旧一条”
  返回给调用方，当前 UI 至少通过队列条数变化体现容量压力。
- 审批、撤销、发信、配对、永久删除与任务创建不会排队。用户离线时仍会收到明确
  错误，必须回到在线状态重新确认；这避免了“离线批准后自动放行”的安全风险。
- 404/409 自动消解和服务端事件覆盖保持“服务端权威”；用户仍可在线重试，队列
  不会把过期意图强加给新状态。
- 401/403 选择保留而非清空：token 刷新/重新配对后仍可能继续；但 401 走既有
  认证失效路径会清除 token，此时队列一并清空，符合“token 被清除才自动清空”的
  约定。代价是 403 队列头可能阻塞后续条目，需要用户重新登录或换用有权限的
  会话后再重放；UI 通过队列提示暴露该状态。
- 重放在 WS open 后、`sync.since` 前执行；最坏情况受单次 RPC 15 秒超时约束，
  网络失败会在第一条失败处停止，不会用 50 条超时拖住整个追平流程。
- 持久化使用 `localStorage`，关闭标签页后仍保留；这也意味着命令参数（任务 id、
  设置 JSON）会留在浏览器本地，属于用户本机数据。shared device 上用户应退出
  登录（走 `clearToken`）以清除队列。

## 验收

- `node --test crates/sbot-server/web/logic.test.mjs`：白名单排除审批/`task.create`/
  `task.purge`/`receipt.undo`/`pairing.*`/`email.*`；FIFO 顺序；满 50 条丢弃最旧；
  非法方法与非法 `params` 拒绝；`withoutOfflineCommand` 不修改输入。
- `node --check crates/sbot-server/web/app.js`：ClientPort 语法与打包入口保持可用。
- 手工/集成路径：断网后点击 Stop/Pause 出现队列提示；恢复网络并重连后提示消失，
  `sync.since` 返回的事件反映停止/暂停结果；审批按钮在断网时仍直接报错且不排队。
