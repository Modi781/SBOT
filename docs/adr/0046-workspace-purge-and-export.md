# ADR-0046：工作区彻底清除与数据导出

| 项目 | 内容 |
|---|---|
| 状态 | Accepted |
| 日期 | 2026-12-04 |
| 关联 | M2-M3、ADR-0018（审计保留与导出）、`crates/sbot-store/src/purge.rs`、`crates/sbot-server/src/rpc.rs`、`crates/sbot-server/web/app.js`、`migrations/sqlite/0001_init.sql`、`migrations/sqlite/0003_context_packs.sql`、`migrations/sqlite/0005_audit_anchors.sql` |

## 背景

M1 只有两种删除路径：`task.purge` 删除单个终态任务（保留审计），以及
`sbotd --restore-from` 用整库备份覆盖当前数据库。用户切换工作区、退出试用或
需要“彻底删除某个工作区的全部本地数据”时，既没有工作区级清除，也没有可读的
导出清单；手工执行 SQL 既容易漏表，也会被 `events_immutable_delete` 触发器和
无外键的 `context_packs` / `audit_log` / `audit_anchors` 卡住。

同时，整库备份仍是唯一可恢复的迁移方式，但它是 SQLite 二进制文件，无法在
不启动 daemon 的情况下检查内容，也不适合作为“把数据带走”的审查材料。因此
本期同时提供两种能力：

- `workspace.purge`：工作区级、不可恢复的彻底清除；
- `workspace.export`：可读的 JSON 清单，用于检查或部分迁移。

## 决策

| 决策 | 内容 |
|---|---|
| 清除范围 | `Store::purge_workspace` 删除一个工作区的全部业务数据：任务、run、审批、审批委托、artifact、receipt、notification、memory、context pack、channel、thread、trigger、device、成员、outbox、订阅和事件。除下列无外键表外，全部依赖 `workspaces` 的 `ON DELETE CASCADE`。 |
| 无外键表 | `context_packs.workspace_id`、`audit_log.workspace_id`、`audit_anchors.workspace_id` 没有外键，必须在删除 `workspaces` 行之前按 `workspace_id` 显式删除。`events.workspace_id` 同样无外键，且受只追加触发器保护。 |
| 非终态任务守卫 | 工作区内存在任何非终态任务（`proposed`、`running`、`paused`、`waiting_approval`、`waiting_input`、`blocked`）时返回 `StoreError::Conflict("workspace has non-terminal tasks")`，不修改任何行。调用者必须先停止任务；该检查在写事务内完成，避免检查与删除之间的竞态。 |
| 事务与触发器 | 计数、删除事件、重建触发器和删除工作区在同一个 `BEGIN IMMEDIATE` 事务中完成。先 `DROP TRIGGER IF EXISTS events_immutable_delete`，删除该工作区事件，再重建完全相同的触发器；SQLite DDL 是事务性的，后续任何失败都会把触发器恢复为原状。与 `task.purge` 使用相同模式。 |
| 审计删除（隐私） | 与 `task.purge` 不同，工作区清除会删除该工作区的 `audit_log` 及其 `audit_anchors`。工作区级删除的语义是“数据主体要求删除全部业务痕迹”，保留审计条目会泄露任务标题、目标路径等元数据。清除完成后，审计删除动作本身记录到仍存在的工作区，详见下一行。 |
| 迁移路径与审计 | 清除成功后，服务端选择新创建的空默认工作区（如果清除了最后一个工作区）或现存最早的工作区，追加一条 `workspace_purged` 审计：`actor=local`、`target=<旧工作区 id>`、`detail` 仅包含各类行数。若因异常没有任何工作区可写，使用 `tracing::warn` 记录，而不是让已经完成的删除失败。 |
| 最后一个工作区 | 如果删除后 `workspaces` 为空，在同一事务内插入一个新的 `Workspace`：`name="Default"`、`settings={}`、新 ULID、当前时间，并追加 `workspace_created` 事件；报告中的 `new_default_workspace` 返回新 id。daemon、Web 控制台和 CLI 因此始终至少有一个工作区。重建的工作区不继承旧设置、成员或通道。 |
| RPC 确认 | `workspace.purge` 参数 `{workspace_id, confirm_name}`。服务端先读取工作区，`confirm_name` 必须与工作区名称逐字节、区分大小写完全一致，否则返回 `bad_params` / `confirmation_mismatch`；不 trim，避免空白差异掩盖误操作。不存在的工作区返回 `not_found`。 |
| 授权 | `workspace.purge` 与 `workspace.export` 都是 local-only + controller：绑定工作区的远端 token 即使具备 controller 角色也不能调用，避免远程客户端删除主机数据或写主机任意路径。本地调用不受 capability 限制，与 `task.purge`、`task.export` 一致。 |
| 导出清单 | `workspace.export` 参数 `{workspace_id, path}`，写出一个 JSON 清单：`format_version=1`、`exported_at`、完整 `workspace`（含 settings）、顶层 `settings`（与 workspace.settings 相同）、`channels`、`tasks`、`runs`、`approvals`、`artifacts`、`receipts`、`memories`、`context_packs`、`threads`、`triggers`、`counts`、`migration_note`。 |
| 通道与秘密 | 清单中的 channel 只含 `id/kind/enabled/read_position/created_at`，绝不读取或序列化 `config_json`；因此 webhook secret、SMTP 密码、API token 不会进入导出文件。memory 使用 domain 对象，不含独立向量表中的向量。 |
| 排除内容 | 不包含原始事件、审计条目、审计锚点、通知、outbox、设备公钥和向量。`migration_note` 字段明确写出：本清单是检查/部分迁移材料，完整可恢复快照应使用 `sbotd --backup-to` / `sbotd --restore-from`。 |
| 有界导出 | 每个工作区最多导出 5000 个任务（按 store 现有的创建时间倒序），run、artifact、receipt 只为这些任务导出；审批、memory、context pack、thread、trigger、channel 按工作区全量导出。`counts` 反映实际写入清单的行数，便于用户判断是否被截断。 |
| 原子写入 | 复用 `validate_export_path` 与 `write_export_atomic`：父目录必须已存在，目标不能是目录；同目录临时文件（`.sbot-export-<ulid>.tmp`）以 Unix `0600` 创建、`fsync` 后 rename，失败时删除临时文件。目标已存在时会被原子替换。 |
| 导出审计 | 写入成功后向源工作区追加 `workspace_exported` 审计，`target` 为路径，`detail={path, bytes}`；审计失败只记录 `tracing::warn`，不回滚已写出的文件。清除的审计写入见“迁移路径与审计”。 |
| 隐私状态 | `privacy.status` 的 `export_targets` 增加 `workspace.export`，`delete_targets` 增加 `workspace.purge`，与实现保持一致。 |
| CLI | 新增 `sbot workspace export <id> <path>` 与 `sbot workspace purge <id> --name <name> --yes`。`--name` 必填，`--yes` 必填；缺少 `--yes` 时客户端直接拒绝。两个命令都支持 `--json`。 |
| Web 控制台 | Settings 增加 “Workspace data” 区块：导出路径表单与结果；Danger zone 要求输入与工作区名完全一致并勾选第二个确认框后才启用 Purge 按钮，成功后展示各类行数。清除最后一个工作区后自动刷新 `workspace.list` 并切换到重建的默认工作区。 |
| 纯逻辑测试 | `logic.mjs` 增加 `workspacePurgeReady`（名称精确匹配 + 勾选）、`workspacePurgeSummary` 与 `workspaceExportSummary`，由 `node --test` 覆盖；UI 只负责 DOM 事件与 RPC 调用。 |

## 后果

- 用户获得真正的“删除这个工作区”能力，且不会因遗漏无外键表或事件触发器而留下
  残留数据；其他工作区、其事件、投影和审计链不受影响。
- 工作区审计链会随工作区一起消失，这是有意的隐私取舍；跨工作区的问责信息只剩
  一条 counts-only 的 `workspace_purged` 记录。需要长期保留的审计必须在清除前用
  `audit.export` 导出。
- 非终态任务必须先停止，清除不能替代取消/停止流程；这避免运行中的引擎写回已删除
  的任务或设备。
- 最后一个工作区会被替换为空默认工作区，旧工作区的设置、成员、通道和策略覆盖不会
  保留；用户需要重新配置。报告与 UI 明确返回新工作区 id。
- 导出清单不是备份：它无法恢复事件溯源链、审批决定、通知状态、outbox 或向量；
  完整迁移仍必须使用整库备份/恢复。清单的价值在于可读、可审计、可部分导入。
- 导出上限 5000 个任务意味着超大工作区的历史任务会被截断；`counts` 和 ADR 都说明
  这一点，后续可通过分页导出或专用归档格式扩展。
- 导出路径写入是 local-only，远程配对客户端无法借服务端写主机文件；但也意味着
  纯远程用户无法直接导出，需要在本机操作。
- 无 schema 迁移：清除和导出只使用现有表和 SQL，升级不需要数据库变更。
- 本 ADR 不修改 `docs/plan/IMPLEMENTATION-PLAN.md`；计划状态由维护者统一更新。
