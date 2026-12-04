# ADR-0062：设备并发与每日配额（M2-B3）

| 项目 | 内容 |
|---|---|
| 状态 | Accepted |
| 日期 | 2026-12-04 |
| 关联 | M2-B3、ADR-0058（设备迁移）、`migrations/sqlite/0016_device_quotas.sql`、`crates/sbot-domain/src/entities.rs`、`crates/sbot-store/src/ops.rs`、`crates/sbot-engine/src/engine.rs`、`crates/sbot-protocol`、`crates/sbot-server/src/rpc.rs`、`crates/sbot-client`、`apps/cli`、`crates/sbot-server/web/app.js`、`docs/plan/IMPLEMENTATION-PLAN.md`（不修改） |
| 范围 | 设备级并发任务上限、每日任务上限、容量感知路由与自动续跑；RPC/CLI/Web 配额管理与审计。带宽配额、抢占、跨设备调度队列不在本次实现。 |

## 背景

设备绑定在 M1/M2 已支持“离线阻塞 + 心跳续跑”和“迁移到另一台在线设备”。但 `devices` 只有在线状态与能力列表：一台设备可以同时接收任意多任务，也可以在一天内被创建任意多任务。对于本地执行设备（PTY、文件、Git、浏览器），这会造成：

- 同一设备上的并发 Run 互相争抢工作目录、终端和浏览器上下文；
- 用户无法给某台设备保留容量，也无法限制单日消耗；
- 能力路由只检查“在线 + 能力”，不会跳过已经满载的设备；
- 任务在设备离线时阻塞，但设备恢复后没有统一的“按容量续跑”规则。

M1/M2 是本地单机执行，带宽不是可调度资源；抢占运行中的任务也会破坏工具副作用与审批语义。因此本次只做并发/每日任务配额与 FIFO 排队，显式延期带宽与抢占。

## 决策

| 决策 | 内容 |
|---|---|
| 数据模型 | `devices` 增加 `max_concurrent_tasks INTEGER NOT NULL DEFAULT 1` 与 `max_daily_tasks INTEGER NOT NULL DEFAULT 0`；迁移 `0016_device_quotas.sql` 为旧设备补默认值（并发 1、每日无限），不需要数据回填脚本。 |
| 并发语义 | `max_concurrent_tasks` 表示同一设备上“占用执行槽”的任务数上限。占槽状态为 `running`、`paused`、`waiting_approval`、`waiting_input`；`blocked` 是排队态，不计入并发；终态不计入。`Store::count_active_tasks_for_device` 提供该计数。 |
| 每日语义 | `max_daily_tasks` 表示每 UTC 日可**创建**到该设备的任务数上限；`0` 表示无限。计数使用 `tasks.created_at >= 当日 00:00 UTC`，由 `Store::count_tasks_created_for_device_since` 提供。无时区配置，所有节点按 UTC 对齐。 |
| 默认与校验 | 创建/注册设备缺省并发 1、每日 0（无限）。并发合法区间 `1..=64`，显式 0 或超过 64 拒绝；每日合法区间 `0..=10_000`。域层 `validate_device_quotas` 统一校验，Store、RPC 都调用；API 返回 `BAD_PARAMS` / `invalid_device_quota`，Stored 层返回验证错误且不落库。 |
| 设备注册 | `device.register` 新增可选 `max_concurrent_tasks` / `max_daily_tasks`；旧客户端不传时按默认值 1/0 处理。`Device` 的 JSON 反序列化同样带 serde 默认，旧事件/旧响应可兼容读取。 |
| 路由跳过 | 无显式设备、带 `required_capabilities` 的路由只考虑“在线 + 声明全部能力 + 并发未满 + 当日未达上限”的设备；按现有设备列表顺序选择第一台可用设备。若所有能力匹配设备都满载/达日限，返回 `Invalid`（与“没有在线设备声明能力”一致），不悄悄创建无绑定任务。未指定能力且未指定设备时仍走本地默认执行路径，不受设备配额影响。 |
| 显式设备 | 显式 `device` 仍校验同 workspace、未撤销、声明所需能力。设备离线或达到配额时任务进入 `Blocked`，不返回失败、不自动改投其他设备：离线原因 `device offline`，并发原因 `device at capacity`，每日原因 `daily task limit`。同时写 `NeedsInput` 通知与审计 `task_blocked_device`（payload 含 `reason`）。 |
| 容量感知续跑 | 新增 `Engine::resume_device_queue(device_id)`：设备在线时按 `created_at ASC, id ASC` 遍历其 `Blocked` 任务，按“并发剩余槽位”和“当日剩余额度”启动，每个任务新建一个 Run 并转 `Running`。`resume_device_tasks`（心跳入口）委托给该实现，行为保持幂等。 |
| 自动触发 | `finish_done`、`fail_run`、`finish_cancelled`、显式 stop 释放槽位后 best-effort 调用队列续跑；失败只记录 warning，不影响完成/失败路径。心跳仍会触发一次队列续跑。 |
| 不自动重试失败任务 | `fail_run` 会把任务留在 `Blocked` 供用户重试。为避免队列续跑把刚失败的任务立即重启成循环，队列跳过“最新 Run 状态为 `failed`”的 Blocked 任务；这类任务需要显式 retry/resume。 |
| FIFO 与无抢占 | 队列按创建时间先进先出；达到并发/每日上限时新任务排队，不会杀死、暂停或迁移任何运行中的任务。迁移仍由用户显式发起。 |
| 每日达限不跨日自动唤醒 | 没有后台日切定时器。达到每日上限的任务在同一天不会续跑；下一次心跳或任一终态释放触发时若已跨入新 UTC 日，才会重新获得额度。这是本地执行的简化。 |
| RPC/客户端/CLI | `Device` 响应暴露两个配额字段；`device.list` 额外返回 `usage`（每设备 `active_tasks`、`tasks_created_today`）。新增 `device.quotas.set {device_id, max_concurrent_tasks, max_daily_tasks}`，要求 controller 与 `device.write`，返回更新后的 `DeviceResult` 并写审计 `device_quotas_updated`。客户端提供 `set_device_quotas`。CLI 新增 `sbot device quota <id> --max-concurrent N --max-daily N`。 |
| Web | 设备卡片显示 `active/max` 并发与 `createdToday/maxDaily`（每日 0 显示 `unlimited`），满载/日限时显示提示；新增 “Edit quotas” 弹窗，前端校验 1..=64 与 0..=10000 后调用 `device.quotas.set`，成功后刷新设备页。 |
| 延期事项 | 带宽配额与网络限速：M1/M2 任务在本地进程执行，没有可度量的带宽资源，延期到远程设备/流式传输阶段。抢占：会破坏工具副作用和审批绑定，延期；当前只做 FIFO 排队与自然释放。 |

## 后果

- 单设备默认串行（并发 1），避免本地工作目录、PTY 与浏览器上下文互相踩踏；需要并行时用户可显式提高到最多 64。
- 每日配额按“创建”计数，排队中的任务也会占用当日额度。因此每日上限 1 的设备上，第二个任务当天会一直排队，直到 UTC 日切后由心跳/终态事件触发续跑；这与“每日任务数”直觉一致，但需要用户理解排队任务也算已创建。
- 配额检查是引擎内的 best-effort 计数，不是数据库约束或事务级预留；同一进程内 `create_task` 若并发执行，理论上可能短暂超发（检查与创建不在同一事务）。M1/M2 本地单用户场景可接受；未来若多控制器高频并发，应将配额预留下沉到 Store 事务。
- 能力路由在设备满载时会返回错误而不是排队到该设备，因为请求没有显式设备绑定，无法确定用户愿意等待哪台设备；用户可显式指定设备以获得排队语义。
- 失败任务不会因自动续跑而无限重试，必须显式 retry/resume；这保留了失败可见性和用户控制权。
- 心跳仍是设备恢复与跨日额度的主要唤醒点；没有日切定时器意味着“第二天自动开始”依赖下一次心跳或完成事件，文档与通知文案都按此表述。
- 远程 controller 可以修改配额（`device.write` 已加入默认配对能力），但 `device.revoke` 仍是 local-only；配额变更写入审计链，能回答“谁在何时把哪台设备改成什么配额”。
- 带宽配额和抢占明确不在本次范围；如果未来引入远程执行或多租户设备池，需要新的 ADR 定义带宽计量、抢占优先级与补偿语义。
