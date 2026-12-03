# ADR-0034：资源预算与磁盘/日志清理

| 项目 | 内容 |
|---|---|
| 状态 | Accepted |
| 日期 | 2026-12-04 |
| 关联 | M1-N6、ADR-0017、ADR-0024、ADR-0030 |

## 背景

M1 要求 Core 空闲内存 < 80 MB（不含模型）、冷启动 < 2s，并给出磁盘/日志清理策略。
这两类目标都容易在没有测量时被误判：

- 内存和启动时间受调试/发布构建、模型加载、隧道与外部服务影响，必须固定为“release
  构建 + mock 模型 + 不启用隧道”的可重复测量。
- 溢出上下文（`.sbot/context`）、撤销备份（`.sbot/undo`）、数据库备份
  （`*.bak`/`*.pre-restore-*`/`*.pre-migrate-*`）、日志与原子写临时文件会持续增长，
  但清理必须绝不触碰用户文件、SQLite 主库/WAL/SHM、配置、令牌、记忆与任务文件。

## 决策

1. **资源预算门禁**：新增 `scripts/resource-budget.sh`，以 release 构建的 `sbotd`
   （`--mock --no-unix-socket`、独立临时 data/workspace 目录、默认端口 18787）测量：
   - 冷启动：从子进程 `spawn` 到 `/health` 首次返回 2xx 的墙钟毫秒数；
   - 空闲内存：健康后读取 `/proc/<pid>/status` 的 `VmRSS`（KiB）。
   脚本输出 `{"startup_ms":…,"rss_kb":…,"port":…}`；`ENFORCE=1`（默认）下
   `MAX_START_MS=2000`、`MAX_RSS_KB=81920`（80 MiB）未达标即非零退出，二者均可用
   环境变量覆盖。`ENFORCE=0` 只报告；`SBOT_SKIP_BUILD=1` 复用已有构建；
   `SBOT_BIN`/`SBOT_PORT` 可覆盖路径与端口。非 Linux 平台打印 `unsupported` 并以 0
   退出，因为 `/proc` 不可用。
   预算只对 release 构建生效：debug 构建的内存与启动时间不作为验收依据。
2. **清理函数**：`sbot-daemon::cleanup::cleanup(data_dir, workspace_root, policy)` 每次
   只扫描下列精确位置，不递归、不跟随符号链接：
   | 位置 | 模式 | 保留期 |
   |---|---|---|
   | `<workspace>/.sbot/context/` | `*.txt`、`*.tmp` | 30 天 / 临时 1 天 |
   | `<workspace>/.sbot/undo/` | 全部文件、`*.tmp` | 30 天 / 临时 1 天 |
   | `<workspace>/.sbot/` | `*.tmp` | 临时 1 天 |
   | `<data_dir>/` | `*.bak`、`*.pre-restore-*`、`*.pre-migrate-*`、`*.tmp` | 30 天 / 临时 1 天 |
   | `<data_dir>/logs/` | `*.log`、`*.log.*` | 30 天 |
3. **临时文件 1 天规则**：`*.tmp` 可能是崩溃残留的原子写草稿；写入方最多运行一个
   运行周期，超过 1 天即可安全删除。实现取 `min(policy.older_than, 1 天)`，因此清理
   30 天窗口时 1 天前的临时文件仍会被删除，而 30 天窗口不会因为临时文件规则被放宽。
4. **安全边界**：对每个候选先 `symlink_metadata`；符号链接、目录、设备等非普通文件
   计入 `skipped` 且从不跟随。被清理的目录本身若为符号链接也不会进入。删除只使用
   `remove_file`，不删除目录、不递归。SQLite 主库、`-wal`/`-shm`、`local.token`、
   配置文件、`*.sbotmem`、任务/记忆文件以及工作区用户文件都不在目标集合内。
   单个文件失败只写入 `errors`（仅文件名与错误信息，不含完整路径），不中止整轮清理。
5. **清理时机**：`sbotd` 在数据目录创建后、引擎/服务器启动前执行一次启动清理；随后
   以 Tokio 24 小时间隔在 `spawn_blocking` 中重复执行，日志记录
   `scanned/removed/freed_bytes/skipped/errors`。清理失败不影响启动，也不阻塞运行时。
   `SBOT_CLEANUP_DAYS` 控制保留天数，默认 30；设为 `0` 同时关闭启动清理与周期任务。
6. **一次性命令**：`sbotd --clean` 在任何引擎/服务器构造之前执行清理并打印 JSON
   `CleanupSummary` 后退出；`--clean-days N` 覆盖保留期（默认 30），`--clean-dry-run`
   只统计 `removed`/`freed_bytes` 而不删除。`--clean` 与 `--backup-to`/`--restore-from`
   互斥，避免同一次调用同时做维护与数据库操作。
7. **日志轮转分工**：`<data_dir>/logs/*.log*` 由清理策略兜底（默认 30 天）；已安装的
   systemd/launchd 场景仍优先使用 `logrotate` 的每日/14 天/压缩模板，二者不冲突：
   logrotate 负责活跃日志切分，清理只删除超过保留期的文件。

## 后果

- 冷启动与空闲内存有了可执行门禁和固定测量口径；CI/本地可复现，不依赖人工观察。
- 定期清理让 `.sbot` 与 data dir 的增长有上限；30 天保留与 1 天临时文件规则均为保守
  默认值，用户可通过 `SBOT_CLEANUP_DAYS` 调整或在需要排障时用 `--clean-dry-run`
  预览。
- 清理只覆盖白名单目录和文件名模式，因此不会回收用户放在工作区其他位置的大文件，
  也不会压缩/归档日志；磁盘配额与告警仍由 Watchdog/运维层负责。
- 符号链接与非普通文件被跳过，符合“不跟随、不删除目录”的安全前提；但这也意味着
  通过符号链接部署的日志/撤销目录不会被自动清理，需要运维自行处理。
- 24 小时周期与启动清理是尽力而为：删除失败只记录错误，不会重试风暴；下一轮清理会
  再次尝试。清理日志只包含计数与文件名，不输出完整路径或文件内容。
- 内存预算以 `VmRSS` 为准，不包含模型权重（mock 模式）；接真实 Provider 后的常驻内存
  不在本门禁范围内，需在模型管理项中单独评估。
