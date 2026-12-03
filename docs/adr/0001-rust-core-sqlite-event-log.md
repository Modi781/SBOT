# ADR-0001：Rust Core、SQLite 事件日志与单写者

| 项目 | 内容 |
|---|---|
| 状态 | Accepted |
| 日期 | 2026-12-03 |
| 关联 | ARCHITECTURE §4–§5、IMPLEMENTATION-PLAN M0-A/B |

## 背景

M1 为本地模式：Core、桌面/浏览器控制台与 `sbotd` 同机。需要可回放、可审计的领域事件，
同时保持单机部署简单、冷启动快、无外部数据库依赖。

## 决策

1. Core 使用 Rust workspace，按 `sbot-domain / store / model / tools / policy / memory /
   engine / channels / protocol / client / server / daemon / watchdog` 分层。
2. 本地持久化使用 SQLite（`rusqlite`，bundled），开启 WAL、`busy_timeout` 与外键检查。
   Cloud/Postgres 适配保留在 store 层接口之后，M2 再实现。
3. 每个工作区只有一个写者（进程内 `Mutex<Connection>`）；`seq` 在同一事务内通过
   `MAX(seq)+1` 分配，并写入 `events` 表。所有投影更新与事件追加同事务提交。
4. 领域 ID 使用 ULID；线上格式带类型前缀（`task_...`），事件 ID 为裸 ULID。
5. 时间戳统一为 UTC epoch milliseconds；事件信封另带 RFC3339 `ts` 供客户端使用。
6. 业务查询使用运行时 SQL（非 `sqlx` 编译期宏），避免构建期数据库依赖；迁移文件放在
   `migrations/sqlite`，由 store 内嵌执行。

## 后果

- 单机写入简单可靠，事件回放与 `sync.since` 直接基于 `seq`。
- 单写者在高并发下可能成为瓶颈；M1 的可接受上限为 4 并发 Run、1k triggers/min。
- 切换到 Postgres 时需要重写 store 实现，但领域层与引擎无需变化。
