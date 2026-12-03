# 隐私与合规基线（M1-O5）

本文说明 SBOT 在 M1 中如何处理用户数据：什么只留在本机、什么会离开本机、如何导出、
如何删除，以及面向数据主体请求（DSR）的操作清单。威胁模型与授权矩阵见
[`THREAT-MODEL.md`](THREAT-MODEL.md)。

## 1. 基本原则

- **本地优先（local-first）**：工作区、任务、运行、审批、记忆、审计、回执和事件日志
  都保存在本机数据目录与工作区的 SQLite/文件中。默认没有云端账号，也没有后台同步。
- **默认不上传文件内容**：SBOT 不会在后台扫描、索引或上传工作区文件。只有一次运行
  明确需要的输入、被选中的上下文/记忆和工具结果才会发给配置的模型 Provider。
- **无遥测代码**：M1 不包含任何遥测上报实现。`privacy.status` 返回
  `telemetry: "disabled"`，未来若引入遥测必须显式选择加入（`telemetry_opt_in_required: true`）。
- **导出可控**：所有导出都写入用户指定的本地路径，由用户决定是否交给他人。
- **删除与审计分离**：业务数据可按数据主体请求删除。单任务删除（`task.purge`）保留
  审计链；工作区彻底清除（`workspace.purge`）会连同该工作区的审计条目与锚点一起
  删除，并在幸存工作区写一条仅含计数的 `workspace_purged` 审计。审计链也可用保留期
  裁剪（`audit.prune`），但不会被任务删除操作静默改写。

Web 控制台的 **Settings → Privacy** 展示同一份状态：本地优先、遥测关闭、保留期、
模型数据策略，以及导出/删除入口；**Settings → Workspace data** 提供工作区 JSON
清单导出与工作区彻底清除。对应的 RPC 为 `privacy.status`（需要 `task.read`）。

## 2. 本机数据清单

| 位置 | 内容 | 说明 |
|---|---|---|
| `<data_dir>/sbot.db` | SQLite 主库：工作区、任务、运行、审批、记忆、回执、通知、事件、审计 | WAL/SHM 为运行时附带文件 |
| `events` 表 | 追加式事件日志（任务/运行/工具/审批/通知/审计事件） | 正常运行时只追加；`task.purge` 删除目标任务的事件，`workspace.purge` 删除整个工作区的事件 |
| `audit_log` 表 | 防篡改审计链（含 `prev_hash`/`hash`） | 任务删除时保留；`workspace.purge` 按隐私语义删除该工作区审计链 |
| 工作区文件 | 任务产物、用户文件、`.sbot/context/*.txt` 溢出的上下文、`.sbot/undo/*` 撤销备份 | 清理只处理白名单中的受管文件 |
| `<data_dir>/logs/*.log*` | 守护进程日志 | 默认不记录任务正文、令牌或 Provider 密钥 |
| `<data_dir>/*.bak`、`*.pre-restore-*`、`*.pre-migrate-*` | 数据库备份/恢复前副本/迁移前副本 | `--backup-to` 生成的备份由用户保管 |
| `<data_dir>/local.token`、配置、隧道令牌文件 | 本地认证与通道配置 | 不进入诊断包、导出或审计详情 |
| `.sbotmem` 归档 | 用户主动执行 `memory.export` 生成的记忆归档 | 是否加密/分享由用户决定 |

模型 Provider 的密钥、通道凭据和本地令牌不会写入任务/事件/审计/回执内容；诊断导出
还会在序列化后整体扫描本地令牌，命中即失败关闭。

## 3. 离开本机的数据

| 路径 | 离开内容 | 触发方式 |
|---|---|---|
| 模型 Provider | 当前任务的输入、选中的上下文包/记忆、必要的工具结果与对话历史 | 每次运行，由配置的 Provider 处理 |
| 通道适配器（飞书/邮件等） | 任务报告、通知、审批提醒、邮件草稿正文 | 用户配置通道并批准发送后经 outbox 投递 |
| 隧道（Named/Quick Tunnel） | 控制面 HTTP/WebSocket 流量（RPC、Web 控制台静态资源） | 用户启用隧道时；M1 中继可见明文，E2EE 在 M2 |
| 用户主动导出 | 导出文件本身 | `task.export`、`workspace.export`、`memory.export`、`audit.export`、`diagnostics.export`、`sbotd --backup-to` |

除此之外没有后台文件上传、远程索引、崩溃上报或使用统计。模型请求只包含完成该次
运行所需的最小内容；不会上传整个工作区。

## 4. 遥测

- M1 不发送任何遥测、使用统计、崩溃报告或设备指纹。
- `privacy.status` 固定返回 `telemetry: "disabled"` 与
  `telemetry_opt_in_required: true`。
- 若未来版本加入遥测，必须满足：默认关闭、显式选择加入、可随时关闭、文档列明字段
  与目的、不包含任务正文/文件内容/凭据。

## 5. 诊断包

`diagnostics.export` 是本地专用方法：

1. **只写本地**：写入用户指定的路径，不自动上传；父目录必须存在，文件以原子方式
   写入（Unix 下权限 0600）。
2. **脱敏**：只包含白名单聚合（版本、状态计数、事件种类直方图、存储健康等），
   明确排除任务标题/输入、通知标题/正文、记忆内容、请求头和环境变量；令牌/密钥
   键值会被移除。序列化后若仍出现本地令牌，导出失败关闭。
3. **确认**：Web 控制台在导出前弹出确认对话框，要求勾选
   “I understand the bundle may contain local metadata and will review it before sharing.”
   取消则不导出。CLI 仍为显式的本地命令。
4. **仍需人工复核**：即使已脱敏，诊断包仍可能包含任务数量、状态分布、路径和事件
   计数等本地元数据。分享前请打开文件检查。

## 6. 保留期与清理

- 计划清理由 `SBOT_CLEANUP_DAYS` 控制，默认 30 天；设为 `0` 关闭启动清理与每日
  周期任务。`privacy.status.data_retention_days` 返回该值。
- 清理只处理白名单位置：`.sbot/context/*.txt`、`.sbot/undo/*`、`.sbot/*.tmp`、
  数据库目录下的 `*.bak`/`*.pre-restore-*`/`*.pre-migrate-*`/`*.tmp`、`logs/*.log*`。
  临时文件超过 1 天即可删除；不递归、不跟随符号链接、不删除目录。
- 清理不触碰 SQLite 主库、WAL/SHM、配置、令牌、记忆、任务文件或工作区用户文件。
- `sbotd --clean --clean-dry-run` 可预览将被删除的文件；`--clean-days N` 覆盖本次
  保留期。
- 审计链不随普通清理删除；需要缩短审计保留时使用 `audit.prune --before <RFC3339>`，
  它会写入保留锚点，链仍可从锚点验证。
- 任务事件在任务生命周期内保留；`task.purge` 按任务删除事件，`workspace.purge`
  按工作区删除事件。二者都在写事务内临时移除并重建 `events_immutable_delete`
  触发器，失败则整体回滚。

## 7. 导出矩阵

| 入口 | 范围 | 默认位置/形态 | 上传行为 |
|---|---|---|---|
| `task.export` | 单个任务的详情、运行、审批、产物、回执、事件 | 用户指定 `.md` 或 `.json` | 无 |
| `workspace.export` | 工作区记录与设置、通道元数据（不含配置/密钥）、最多 5000 个任务及其运行/审批/产物/回执、记忆（不含向量）、上下文包、线程、触发器 | 用户指定 JSON 清单；不包含事件、审计、通知、outbox、设备公钥 | 无 |
| `memory.export` | 工作区记忆归档 | 用户指定 `.sbotmem` | 无 |
| `audit.export` | 保留的审计链（脱敏详情） | 用户指定 JSON Lines | 无 |
| `diagnostics.export` | 脱敏聚合诊断包 | 用户指定 JSON | 无；需 web 确认 |
| `sbotd --backup-to <path>` | 完整 SQLite 数据库在线备份 | 用户指定路径，恢复前做完整性检查 | 无 |

所有导出都需要本地上下文（`task.export`、`workspace.export`、`memory.export`、
`audit.export`、`diagnostics.export` 和 `--backup-to` 仅限本机）；paired 远程客户端
只能读取 `privacy.status` 等只读状态，不能把数据导出到服务器主机。
`workspace.export` 是检查/部分迁移清单，不是可恢复备份；完整迁移仍应使用
`sbotd --backup-to` / `sbotd --restore-from`。

## 8. 删除矩阵

| 入口 | 删除内容 | 保留内容 | 前置条件 |
|---|---|---|---|
| `memory.delete {hard: true}` | 指定记忆行及其版本/向量 | 审计条目 | 本地 + controller；工作区匹配 |
| `task.purge` / `sbot task purge <id> --yes` | 任务行、运行、审批、产物、回执、任务相关通知与事件 | 审计条目及 `audit_recorded` 事件；工作区级上下文包记录；备份文件 | 本地 + controller；任务须为终态；`confirm: true` 或 `--yes` |
| `workspace.purge` / `sbot workspace purge <id> --name <name> --yes` | 工作区行及其全部业务数据：任务、运行、审批、产物、回执、通知、记忆、上下文包、通道、线程、触发器、设备、成员、outbox、事件、审计条目与锚点 | 其他工作区；`events_immutable_delete` 触发器；备份文件与外部已投递副本 | 本地 + controller；工作区名逐字匹配；无任何非终态任务 |
| `audit.prune --before <ts>` | 指定时间之前的审计链前缀 | 保留锚点（`head_hash`、`entries_pruned`）与之后条目 | 本地 + controller |
| `sbotd --restore-from <db> --force` | 用备份替换当前数据库 | 原库副本 `<db>.pre-restore-<ulid>`；备份文件本身 | 备份完整性检查通过；`--force` |

`task.purge` 的细则：

- 运行中的任务返回 `40901 conflict`（`task_not_terminal`），提示先停止任务；
  不会中断正在执行的运行。
- 任务子表（`runs`、`approvals`、`artifacts`、`receipts`、`subscriptions`）依靠
  `ON DELETE CASCADE` 删除；通知按 `payload_json.task_id` 删除；事件按任务/运行/
  审批/通知聚合 id 以及 `payload_json.task_id` 删除。
- `context_packs` 是工作区级记录，即使曾附加到任务也保留；迁移注释明确任务删除
  不应擦除上下文包。若数据主体要求删除上下文包内容，应单独删除对应 pack。
- 审计条目保留任务 id 与删除计数（不含任务正文），以满足问责与删除可证明性。
- `task.purge` 不删除工作区 `.sbot/undo/*` 中的撤销备份（备份文件名不携带可靠的任务
  归属）；这些文件按第 6 节保留期清理，或在确认不再需要撤销时手动删除。
- 备份、外部通道已投递消息、Provider 侧日志和用户导出的副本不由 `task.purge`
  回收，见第 10 节清单。

`workspace.purge` 的细则：

- 参数为 `{workspace_id, confirm_name}`；`confirm_name` 必须与工作区名称逐字节、
  区分大小写完全一致，否则返回 `bad_params`（`confirmation_mismatch`）。
- 工作区中只要存在非终态任务就返回 `conflict`（`workspace_has_non_terminal_tasks`），
  不删除任何行；必须先 `task stop-all` 或逐个停止任务。
- `workspaces` 的子表依靠 `ON DELETE CASCADE` 删除；`context_packs`、`audit_log`、
  `audit_anchors` 和 `events` 没有工作区外键，按 `workspace_id` 显式删除。
- 该工作区的审计条目与保留锚点会随工作区删除，这是工作区级“彻底清除”的隐私语义；
  删除动作本身以仅含计数的 `workspace_purged` 记录写入幸存工作区（若没有幸存工作区，
  则写入新建的空默认工作区）。需要长期留存的审计必须在清除前 `audit.export`。
- 删除最后一个工作区时，daemon 在同一事务内新建 `Default` 空工作区并追加
  `workspace_created` 事件；旧设置、成员、通道和策略覆盖不会继承。
- `workspace.purge` 不删除备份文件、`.sbot/undo/*`、外部通道已投递消息、Provider
  侧日志或用户导出的副本。

## 9. 审计保留注意事项

- 审计链是防篡改的问责记录，不是业务数据副本；任务删除不会删除审计行，工作区
  彻底清除会删除该工作区的审计链。
- 审计详情可能包含任务/审批/通知标识、工具名、策略规则、结果摘要等元数据；这些
  字段不足以还原任务正文，但仍属于个人数据。
- 若 DSR 要求彻底清除审计中的标识，只能在保留策略允许时使用 `audit.prune` 裁剪
  对应时间窗；这会留下锚点，且裁剪后的前缀不可恢复。若整个工作区的审计都需要
  删除，应使用 `workspace.purge`，并理解它同时删除该工作区的全部业务数据。
- `audit.prune`、`task.purge` 与 `workspace.purge` 都不会删除备份文件；备份需按
  第 10 节单独处理。

## 10. 数据主体请求（DSR）检查清单

按以下顺序处理“导出/删除我的数据”请求：

1. **确认范围**：记录请求人、工作区、任务 id、时间范围和法定期限；区分业务数据、
   审计数据和备份。
2. **定位**：用 `sbot task list` / `task get` / `task trace` 找到任务；用
   `sbot memory list`/`memory.search` 找到记忆；用 `sbot audit list` 找到审计条目。
3. **先导出（可选）**：需要交付副本时执行 `task.export`、`memory.export`，必要时
   `audit.export`；导出文件交给请求人后按组织策略保管或销毁。
4. **停止运行**：`sbot task stop <id>`（或 `task stop-all`），确认任务进入
   `done`/`failed`/`cancelled`/`rejected` 终态。
5. **删除任务**：`sbot task purge <id> --yes`。检查返回的 runs/approvals/artifacts/
   receipts/events/notifications 计数。
6. **整工作区清除（仅当请求覆盖整个工作区）**：先停止该工作区全部任务，再执行
   `sbot workspace purge <id> --name <name> --yes`。检查返回计数；该工作区审计条目
   也会被删除，只剩幸存工作区中的一条计数记录。若清除了最后一个工作区，记录返回的
   `new_default_workspace` 并重新配置。
7. **删除记忆**：对相关记忆执行 `memory.delete` 并在请求中指定 `hard: true`
   （Web/CLI 的硬删除入口）；软删除只改变状态。
8. **审计裁剪（仅在政策要求时）**：`sbot audit prune --before <ts>` 后执行
   `sbot audit verify`，记录锚点哈希。
9. **处理备份**：`sbotd --backup-to` 生成的文件、`*.pre-restore-*`、`*.pre-migrate-*`
   可能仍含已删除数据；按保留政策删除或轮换，并记录操作。
10. **处理外部副本**：检查通道已投递消息、邮件草稿/outbox、Provider 侧日志和用户
    保存的导出文件；这些不在本地 SQLite 中，需按各自渠道流程处理。
11. **验证与记录**：确认 `task.get` 返回 `not_found`、`privacy.status` 与保留期符合
    预期、审计链可验证；把操作、时间、执行人、计数与残余副本写入合规记录。

## 11. 不后台上传

SBOT 没有后台文件上传、工作区扫描上传、遥测上报或崩溃转储上传。任何离开本机的
内容都必须由一次明确的运行、用户配置的通道投递、用户启用的隧道，或用户主动执行
的导出/备份命令触发。发现未记录的出站流量应按安全事件处理，见
[`THREAT-MODEL.md`](THREAT-MODEL.md) 与 [`README.md`](README.md)。
