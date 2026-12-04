# ADR-0064：引导与自愈诊断（M2-N4）

| 项目 | 内容 |
|---|---|
| 状态 | Accepted |
| 日期 | 2026-12-04 |
| 关联 | M2-N4、ADR-0038（Named Tunnel token 生命周期）、ADR-0044（健康中心）、`crates/sbot-store/src/lib.rs`、`crates/sbot-store/src/maintenance.rs`、`crates/sbot-daemon/src/cli.rs`、`crates/sbot-daemon/src/doctor.rs`、`crates/sbot-daemon/src/maintenance.rs`、`crates/sbot-server/web/app.js`、`docs/plan/IMPLEMENTATION-PLAN.md`（不修改） |
| 范围 | 本地只读自检命令、可执行修复提示、健康页入口提示；不包含自动修复、远程诊断与场景模板更新。 |

## 背景

M1 的首次启动向导已经输出可操作步骤（工作区、模型、信道、远程访问、完成），
Health 中心也能在守护进程运行时检查模型、信道、设备、存储与隧道。但两类场景仍缺少
统一入口：

- 守护进程尚未启动或刚崩溃时，Health RPC 不可用，用户只能逐个尝试
  `--backup-to`、`--tunnel-status`、检查文件权限或直接看日志。
- 常见失败（数据库损坏、schema 落后、token 权限过宽、模型为 mock、Named Tunnel
  缺少 hostname/token/cloudflared、端口被占用、workspace 不可写）分散在不同模块，
  错误提示只出现在启动日志里，用户需要自己判断“先做什么”。

M2-N4 的“模板更新”属于独立的模板内容与版本机制，本轮不实现。本轮只做确定性的本地
诊断与提示，不改变已有协议、RPC 或自动修复行为。

## 决策

| 决策 | 内容 |
|---|---|
| 新增一次性命令 | `sbotd --doctor` 在构造 engine/server 之前运行，输出一行 JSON 报告后退出。它与其他一次性命令（`--clean`、`--backup-to`、`--restore-from`、`--tunnel-*`）互斥；同时给出多个时返回 `ConflictingActions`。不新增 `sbot doctor` 客户端命令：daemon 未启动时本地 CLI 无法连接。 |
| JSON 契约 | `DoctorCheck { id, status, detail, action }`，`status` 取值 `ok` / `warn` / `fail`；`DoctorReport { ok, checks, generated_at }`。`generated_at` 为 UTC 时间。字段全部可 serde 序列化，便于脚本消费。 |
| `ok` 语义 | `ok = true` 当且仅当没有任何 `fail`。`warn` 表示需要关注但不阻断；例如 mock 模型、首次启动尚未生成 token、Quick Tunnel demo-only。 |
| 退出语义 | 先打印完整 JSON，再决定退出码：无 `fail` 返回 0；存在 `fail` 时返回非零，并输出“doctor reported N failed check(s)”的简短错误。这样 JSON 消费者始终拿到结构化结果，shell 也能通过退出码判断。 |
| `config` 检查 | `bind` 必须是可解析的 `SocketAddr`（与 `main` 一致）；`data_dir` / `workspace_root` 不能为空，且 `workspace_root` 必须存在。`data_dir` 的存在性与可写性由 `data_dir` 检查负责，`workspace_root` 的可写性由 `workspace_root` 检查负责。 |
| `data_dir` 检查 | 目录存在时用临时探针文件验证可写并立即删除；不存在时只 `warn`，提示“start sbotd once or create the directory”，**不自动创建**。路径存在但不是目录时 `fail`。 |
| `database` 检查 | 数据库文件存在时调用 `Store::check_database`，内部以 `SQLITE_OPEN_READ_ONLY` 打开，执行 `PRAGMA quick_check`、`PRAGMA foreign_key_check` 并读取 `schema_migrations` 最高版本。doctor 不打开可写连接、不执行迁移、不修改 schema。 |
| 数据库损坏 | `quick_check` 不为 `ok`、存在外键违规或无法读取时 `fail`，提示用 `--restore-from <backup> --force` 恢复并保留损坏文件。 |
| schema 漂移 | `schema_version < LATEST_SCHEMA_VERSION` 时 `warn`，提示先 `--backup-to` 再启动 sbotd 迁移；`schema_version > LATEST_SCHEMA_VERSION` 时 `warn`，提示升级 sbotd。schema 落后不在 doctor 内自动迁移。 |
| schema 常量 | `sbot_store::LATEST_SCHEMA_VERSION = 17` 作为唯一版本头；迁移数组长度引用该常量，新增迁移但忘记更新常量会编译失败。doctor 与未来的 head 检查共用同一常量。 |
| `local_token` 检查 | 文件不存在时 `warn`“first start will create it”；存在时只检查是否为普通文件与 Unix 权限，权限不是 0600 时 `warn` 并给出 `chmod 600`。绝不把 token 内容写入 detail。 |
| `workspace_root` 检查 | 必须存在、是目录且可写（临时探针文件）。不存在或不可写时 `fail`，action 给出 `mkdir -p` / `chmod` / `--workspace-root` 提示。 |
| `model` 检查 | 空字符串 `fail`，action 指向 `SBOT_MODEL` / `--model` / `[model] default_model` / `--mock`；名称包含 `mock` 时 `warn`“offline mock model”；其他为 `ok`。 |
| `bind` 检查 | 先解析 `SocketAddr`，失败 `fail`；解析成功后尝试 `TcpListener::bind` 并立即释放。绑定失败通常是已有 daemon，记为 `warn` 而不是 `fail`。`127.0.0.1:0` 永远可用，便于测试。 |
| `unix_socket` 检查 | 默认路径为 `<data_dir>/sbotd.sock`。只检查父目录可写与 socket 是否已存在；不创建 socket。已存在时 `warn`，提示可能 daemon 正在运行或遗留了 stale socket。 |
| `tunnel` 检查 | `off` → `ok`“local only”。`quick` → 检测 cloudflared，缺失 `fail` 并给出安装/配置路径 action；存在时 `ok`，detail 标注 Quick Tunnel demo-only（随机 URL、无 SLA）。`named` → 同时检查 cloudflared、hostname 合法性与 token 来源；缺任何必需项 `fail`，action 指向 `--tunnel-setup`、环境变量或 token 文件。未知 mode → `warn`。 |
| token 保密 | Named Tunnel 只报告来源（environment / keychain / file）、环境变量名与 token 文件路径，绝不输出 token 值。token 文件存在但权限不是 0600 时 `warn`，提示 `chmod 600` 或 `--tunnel-rotate-from` 轮换。 |
| `cloudflared` 检查 | 通过配置的 `[tunnel] cloudflared_path` 或 `PATH` 做本地可执行文件检测，不做网络请求。tunnel 模式为 off 时即使未安装也记为 `ok`（非必需）。 |
| `tls` 检查 | 同时配置 cert/key 时检查两者存在且可读；只配一个 `fail`；配置了证书但 `tls.enabled=false` 时 `warn`。启用 TLS 且无证书、`self_signed=true` 时 `warn`“self-signed; pair clients explicitly”；`self_signed=false` 时 `fail`。 |
| 只读与最小写入 | 数据库检查严格只读；doctor 不迁移、不修复、不删除、不创建数据目录。唯一的写入是 data_dir/workspace 的可写探针文件，写入后立即删除。 |
| 不自动修复 | 所有修复都由用户执行 action 中的命令。doctor 不在后台改写配置、权限、数据库或隧道状态，避免诊断本身造成副作用。 |
| 引导与 Health 集成 | 首次启动向导继续使用既有 `onboarding.status` 的可操作步骤，不新增协议字段。Health 页在状态区增加一条静态提示：“If a check fails, run `sbotd --doctor` for local remediation hints.”；不做“Run doctor”按钮（doctor 是 daemon 侧一次性命令，浏览器无法直接执行）。 |
| 模板更新 | 场景模板、模板版本、增量更新与回滚属于模板内容机制，本轮**延期**；本 ADR 不定义模板格式，也不修改 `docs/plan/IMPLEMENTATION-PLAN.md`。 |

## 后果

| 项目 | 内容 |
|---|---|
| 正向 | daemon 未启动时也有统一的本地排障入口；JSON 报告可被脚本、安装器和支持人员直接消费；每个 `fail` 都有可执行 action；数据库检查只读，不会让“诊断”变成隐式迁移或修复。 |
| 成本 | doctor 是同步阻塞实现：数据库 `quick_check`、目录探针与端口 bind 都在一次性命令中完成，不进入常驻路径。tunnel 检查可能调用系统 keychain 工具读取 token 来源，但不访问网络；token 值不会被记录。 |
| 兼容性 | 只新增 `--doctor` 标志、`DoctorReport` 类型与 store 常量；不改变已有 one-shot 命令、RPC、协议或数据库 schema。旧版本 sbotd 不会识别 `--doctor`，但数据与配置不受影响。 |
| 安全 | 报告不包含 token、API key、文件内容或完整数据库行；只包含路径、来源、权限模式与固定错误上下文。输出可安全粘贴到 issue（仍建议用户检查路径中的用户名）。 |
| 延期 | 场景模板与模板更新、自动修复/一键修复、`sbot doctor` 客户端命令、远程 doctor RPC、诊断历史趋势、Health 页直接触发 doctor、按平台细分的安装指引均延期。 |
| 计划 | 本 ADR 不修改 `docs/plan/IMPLEMENTATION-PLAN.md`；M2-N4 的勾选与模板更新状态由维护者统一维护。 |
