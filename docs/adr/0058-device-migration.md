# ADR-0058：多设备任务迁移（M2-B2）

| 项目 | 内容 |
|---|---|
| 状态 | Accepted |
| 日期 | 2026-12-04 |
| 关联 | M2-B2、M1-D1/D8、ADR-0040（离线命令队列）、`crates/sbot-store/src/tasks.rs`、`crates/sbot-engine/src/engine.rs`、`crates/sbot-engine/src/api.rs`、`crates/sbot-protocol`、`crates/sbot-server/src/rpc.rs`、`crates/sbot-client`、`apps/cli`、`crates/sbot-server/web/app.js`、`crates/sbot-server/web/logic.mjs`、`docs/plan/IMPLEMENTATION-PLAN.md`（不修改） |
| 范围 | 已绑定设备任务的显式迁移：目标设备校验、旧 Run 取消、任务重新绑定、新 Run 启动、审计与 RPC/CLI/Web 入口；不新增表或迁移，不实现设备间执行状态复制，不实现 B3 配额/并发上限。 |

## 背景

M1-D1/D8 已实现按能力与在线状态选择设备、任务→设备绑定、离线建任务直接 `Blocked`、watchdog 按 90s 心跳阈值标记离线并阻断任务，以及心跳恢复时新建 Run 续跑。缺失的是用户主动把已有任务从一台设备迁到另一台设备：设备 A 故障或能力不足时，用户只能停止任务并重新创建，丢失任务 id、线程绑定、项目归属、审批历史与审计链。

迁移不能简单修改 `tasks.device_id`：旧 Run 可能仍持有 worker 控制令牌或处于非终态，直接启动新 Run 会造成同一任务在两个设备上并发执行。本 ADR 定义迁移的前置条件、旧 Run 处理、事件与审计，以及“路径”维度的表达方式。

## 决策

| 决策 | 内容 |
|---|---|
| 迁移入口 | 新增 `task.migrate { task_id, device_id }`，响应复用 `TaskCreateResult { task, run }`：`task` 是迁移后的任务，`run` 是本次新建的 Run（同设备幂等路径返回该任务最新 Run）。 |
| 允许迁移的任务状态 | 仅 `Proposed`、`Paused`、`WaitingInput`、`Blocked`。`Running` 要求先暂停或停止，避免取消正在执行的工具调用；`WaitingApproval` 的审批绑定在原 Run 上，需先处理；终态任务不能迁移（需要新工作请用 `task.retry`）。 |
| 目标设备校验 | 目标设备必须存在（否则 `NotFound`），属于任务同一 workspace（否则 `Validation`），状态为 `Online`（`Offline`/`Revoked` 均拒绝）。若 `last_seen_at` 存在，则必须在 90s 内（与 watchdog 的离线阈值一致）；缺少心跳时间戳但被显式置为 `Online` 的设备仍可作为目标。过期心跳被拒绝，防止任务被派到已失联设备。 |
| 同设备幂等 | `task.device_id == target` 且任务 `Running` 时直接返回任务，不取消 Run、不新建 Run、不写审计，重复调用安全。同设备但处于可迁移状态时按正常迁移处理（取消旧 Run 并重跑），用于显式重启。 |
| 旧 Run 处理 | 对任务的全部非终态 Run 调用 `update_run_state(Cancelled, "device migrated")`；并发已终态的 Run 不视为失败。若存在 worker 控制令牌，先置 `watchdog_handled` 再 `cancel()` 并移除，确保旧 worker 退出时不会把新任务状态改写为 `Cancelled`/`Blocked`。旧 worker 的外层失败路径因旧 Run 已终态而成为 no-op。 |
| 新 Run 与任务状态 | 先 `set_task_device` 保留原状态地改绑，再按领域状态机把任务转为 `Running`（`Proposed/Paused/WaitingInput/Blocked → Running` 均合法），创建 `Starting` Run，随后置 `Running`，reason 为 `device migrated`。Run 的 model 继承上一条 Run 的 model，缺失时回退引擎默认 worker model。 |
| 无重复并发执行 | 迁移只在无活跃 worker 的状态下被允许；取消令牌 + 旧 Run 终态化 + `watchdog_handled` 三重保证旧 worker 不会写任务状态。新 Run 只在旧 Run 全部终态后创建，因此任一时刻最多一个 worker 持有该任务的执行权。 |
| 事件与审计 | Store 的 `set_task_device` 在状态不变的情况下改绑 `tasks.device_id`，追加 `TaskStateChanged`，payload 为 `{"transition":"device_updated","from_device_id":...,"device_id":...,"state":...}`，保留既有状态事件语义。引擎写入 `task_migrated` 审计，detail 含 `task_id`、`from_device_id`、`to_device_id`、`previous_run_id`、`run_id`。RPC 层不重复写审计。 |
| 鉴权与作用域 | `task.migrate` 要求 `task.write` 且必须是 controller；远程 controller 允许，viewer/只读令牌拒绝。`task_id` 与 `device_id` 都进入既有 `enforce_id_scope`，能力令牌只能迁移本 workspace 的任务且只能迁到本 workspace 的设备；handler 不信任客户端传入的 workspace。 |
| 路径即能力 | 不新增“路径”路由维度。设备通过 `capabilities` 声明 `path:local` 或 `path:remote`（也可组合其他能力标签），任务创建时用 `required_capabilities` 表达路径需求；迁移目标由用户显式指定，本次不在迁移 RPC 上增加能力重校验。这样保持单一能力路由器，避免能力与路径两个维度产生互相矛盾的筛选规则。若未来需要“按路径自动选设备”，应扩展 `required_capabilities` 的文档和创建路径，而不是给迁移增加第二个选择器。 |
| Store API | 新增 `Store::set_task_device(task_id, device_id) -> Task`：任务不存在返回 `NotFound`；状态、`ended_at`、项目/线程归属均不变；同设备重复调用不追加事件。`list_tasks_for_device` 保持不变，继续供离线阻断/心跳恢复使用。 |
| 引擎 API | `Engine::migrate_task(task_id, target_device_id) -> Result<Task, EngineError>` 为真实实现；`EngineApi` 提供默认“不支持”实现，保持测试 fake engine 兼容。错误映射沿用现有引擎错误：未知任务/设备 `NotFound`，目标离线/跨 workspace/心跳过期 `Validation`，状态不允许 `InvalidState`。 |
| CLI 与 Web | CLI 新增 `sbot task migrate <task_id> --device <device_id>`，`--json` 返回完整 `TaskCreateResult`，文本模式打印新 Run 与任务状态。任务详情页在任务状态允许且存在其他 `Online` 设备时显示设备下拉与 “Migrate to device” 按钮；确认后调用 `task.migrate` 并刷新任务。`canMigrateTask` 在 `logic.mjs` 中作为纯函数并覆盖单测。 |
| B3 配额延后 | 本项不引入设备并发槽位、每设备任务配额、迁移频率限制或优先级调度。当前约束是“用户显式迁移 + 目标在线 + 无活跃 worker”，足以避免重复执行；配额与公平调度留给 B3（多设备执行配额）统一设计。 |

## 后果

- 设备故障时用户不再需要“停止 + 重建任务”：任务 id、线程绑定、项目归属、审批/事件历史与审计链保持连续，只有执行设备与 Run 变化。
- 迁移会产生一条被取消的旧 Run 和一条新 Run；时间线会同时显示两者，用户能从 `RunStateChanged` 的 `device migrated` reason 与 `task_migrated` 审计中还原迁移过程。
- `WaitingApproval` 任务不能直接迁移，用户必须先批准/拒绝或停止任务。这是刻意取舍：审批对象（命令、参数摘要、风险）属于原 Run，跨 Run 复用会绕过审批上下文。
- 目标设备必须在线，且已记录的心跳时间不能在 90s 之外；设备刚上线但尚未发送心跳时，用户需要等待下一次 `device.heartbeat` 或先用 `device.register`（注册时会记录 `last_seen_at`）。这避免把任务派给已掉线但状态尚未被 watchdog 更新的设备。
- 旧 worker 的取消是协作式的：迁移立即把旧 Run 标记为 `Cancelled`，worker 在下一个取消检查点退出；期间它可能已发出的模型/工具请求不会回滚。工具副作用仍由既有 receipt/undo 与策略控制，不由迁移补偿。
- 迁移不复制内存上下文、临时文件或设备本地状态。新设备的 Run 从任务 mandate 与持久化记忆/上下文包重建提示词；依赖设备本地工作目录的任务需要用户在目标设备上准备好相应环境。
- `path:local`/`path:remote` 只是能力标签的约定，不做强制校验；设备是否真的具备路径语义由注册方声明。需要强约束时应在设备注册或任务创建层校验标签集合，而不是在迁移层特殊处理。
- 本次不新增数据库迁移，旧数据可直接使用；回滚只需移除 RPC/CLI/Web 入口与引擎方法，`tasks.device_id` 列与既有事件格式保持兼容。
