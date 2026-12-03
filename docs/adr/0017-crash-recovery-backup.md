# ADR-0017：崩溃恢复、投影重建与备份语义

| 项目 | 内容 |
|---|---|
| 状态 | Accepted |
| 日期 | 2026-12-03 |
| 关联 | M0-B4、M1-B2、M1-B5、M1-N |

## 背景

进程在任务执行中崩溃时，SQLite 中会留下非终态的 `tasks` / `runs` 行。重启后
没有 worker 认领这些行，任务会永久停在 `running` / `waiting_input`，Watchdog
也只观察内存中的控制表。与此同时，任务/运行投影表没有校验或重建手段，数据库
没有完整性检查、在线备份与恢复命令，无法完成“备份/恢复演练”和“10 万事件回放”
的验收。

## 决策

1. **启动恢复**：`Engine::start()` 在解析默认工作区之后、spawn 事件轮询与
   Watchdog 之前执行一次恢复。扫描全部工作区的非终态 run 与 task，先把 run
   迁移到 `Cancelled`，再把 task 迁移到 `Cancelled`，reason 统一为
   `daemon restarted before completion`。每个被中断的 task 写一条
   `NotificationCategory::Anomaly` 通知（`payload.task_id` 与 `why` 均含 task id）
   和一条 actor=`watchdog`、action=`recovery.interrupt` 的审计记录。迁移被状态机
   拒绝或存储报错时只记日志并继续，绝不让启动失败。
2. **只恢复一次**：`Engine` 用 `AtomicBool` 标记恢复已执行；后续 `start()` 调用
   直接返回，不触碰本进程已创建的 run。恢复必须在任何 worker 之前运行，测试中
   只通过 `start()` 或显式 `recover_interrupted_runs()` 触发。
3. **可重试**：恢复后的 task 处于 `Cancelled`，`retry_task` 接受该状态并创建新的
   task/run，因此用户不会因崩溃丢失工作目标。
4. **完整性检查**：`Store::integrity_check()` 返回
   `IntegrityReport { quick_check, foreign_key_violations, schema_version, ok }`，
   分别来自 `PRAGMA quick_check`、`PRAGMA foreign_key_check` 与
   `schema_migrations` 的最大版本；`ok` 仅在 `quick_check = "ok"` 且无外键违规时
   为真。`Store::check_database(path)` 以只读方式检查任意数据库文件，用于备份
   验证，不会创建或迁移文件。
5. **在线备份**：`Store::backup_to(path, allow_overwrite)` 使用参数绑定的
   `VACUUM INTO`，自动创建父目录，默认拒绝覆盖已有文件；返回写入字节数。返回前
   以只读方式打开备份并执行快速检查，失败则删除半成品并报错。备份是某一提交
   时刻的一致快照，包含 WAL 中已提交的数据。
6. **恢复**：`sbotd --restore-from <path> --force` 在构造引擎之前执行。缺少
   `--force` 直接失败；源文件必须存在、可打开且通过完整性检查。随后把当前数据库
   复制到 `<db>.pre-restore-<ulid>`（若存在），把备份复制到同目录临时文件、
   `sync_all` 后 `rename` 原子替换目标（Windows 不允许覆盖式 rename，会先删除旧
   库，因此必须先停 daemon），再删除残留的 `-wal` / `-shm`，最后再次校验安装后的
   数据库并输出 JSON 摘要。恢复完成即退出，不启动 daemon。
7. **投影重建**：`Store::rebuild_task_projections(workspace_id)` 在一个写事务内按
   `seq` 顺序折叠 `task_created`、`run_started`、`task_state_changed`、
   `run_state_changed`、`task_reported` 事件，得到期望的 task/run 行；缺失行插入，
   不一致行更新，返回 `{scanned_events, repaired_tasks, repaired_runs}`。重建只读
   事件、绝不修改或删除事件；没有对应事件的行保持原样。终态 `ended_at` 已存在时
   保留原值，避免每次重建都因毫秒级时间差重复“修复”。
8. **无事件裁剪假设**：M1 不裁剪事件日志，因此每个工作区都保留完整的
   `task_created` / `run_started` 基线事件。若未来引入裁剪，需要先补充快照或
   基线事件，重建不能直接用于被裁剪的日志。
9. **回放基准**：`xtask replay-bench [--events N] [--batch B]` 在临时 SQLite 文件
   中追加合成生命周期事件，统计每次 append 的 p50/p95/max，随后用
   `Store::replay_workspace` 回放并计时，再执行一次投影重建，输出 JSON 与一行
   人类可读摘要。默认 10 万事件，目标总耗时低于 60 秒。
10. **迁移边界**：只做前向迁移与启动时补迁移；本 ADR 不承诺降级/回滚迁移。
    恢复旧备份时由下一次 `Store::open` 执行必要的前向迁移。

## 后果

- 崩溃后不会留下永远运行中的幽灵任务；用户会收到异常通知并可一键重试。
- 恢复会取消崩溃瞬间的在途工作，无法续跑该 run；这是 M1 有意的安全取舍。
- 备份是单文件快照，未加密；仍需依赖数据目录权限与磁盘加密保护。
- 恢复要求 daemon 已停止（或至少没有并发写者），不提供在线恢复。
- 事件日志在 M1 无裁剪，长期运行会增长；快照/归档留待后续里程碑。
- 投影重建只覆盖 task/run 两表；审批、回执、记忆等投影仍由各自事务维护。
