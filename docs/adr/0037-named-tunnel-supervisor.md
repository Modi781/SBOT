# ADR-0037：Named Tunnel 守护进程（健康检查、退避重启与状态字段）

| 项目 | 内容 |
|---|---|
| 状态 | Accepted |
| 日期 | 2026-12-04 |
| 关联 | M1-K3、ADR-0036、ADR-0035 |

## 背景

M1-K3 要求 Cloudflare Named Tunnel 成为日常远程访问路径：固定域名、可长期
运行，并在 `cloudflared` 退出或上游异常时自愈。此前 `start_named` 只负责启动
一次子进程：进程退出后 `named_status` 仅把状态改为 `Failed`，没有健康检查、
没有自动重启，也没有可观测的重启次数与最近错误。操作者无法判断隧道是否只是
“进程还在”还是“服务真的可用”，更无法区分一次偶发退出与持续崩溃。

Phase 1 聚焦隧道进程的可靠性与可观测性：健康探测、指数退避重启、重启上限、
更丰富的状态字段，以及在 `stop` 时可靠取消守护任务。Token 的 Keychain 存储、
轮换与吊销属于 Phase 2，本 ADR 不涉及；运行时 token 仍只来自
`config.token_env`，经子进程环境变量传递，绝不进入 argv、日志或状态。

## 决策

| 决策 | 内容 |
|---|---|
| `auto_restart` | `NamedTunnelConfig` 新增 `auto_restart: bool`，默认 `true`。为 `false` 时既不探测健康端点也不自动重启；子进程退出后仅由 `reap_locked` 标记 `Failed`，守护任务在下一次检查时退出。 |
| 健康 URL 推导 | `health_url: Option<String>` 为显式覆盖值；为 `None` 时使用 `https://{hostname}{health_path}` 推导。`health_path` 默认 `/health`。显式 URL 必须是可解析的 `http`/`https` URL 且带 host；非空 `health_path` 必须以 `/` 开头且不含空白或控制字符。 |
| 关闭健康探测 | `health_url` 为 `None` 且 `health_path` 为空字符串时，健康探测关闭（不视为配置错误），仅依靠进程退出触发重启。设置非空 `health_path` 但格式非法则校验失败。 |
| 探测节奏与阈值 | `health_interval: Duration` 默认 30 秒且必须大于零；`health_failures_before_restart: u32` 默认 3 且至少为 1。只有连续失败达到阈值才重启；任一次 2xx 探测成功都会清零连续失败计数并把 `healthy` 置为 `true`。 |
| 探测实现 | 每个守护任务构建一次 `reqwest::Client`（5 秒超时），每次探测只发送 GET 并检查状态码是否 2xx，不读取响应体。错误文本使用 `Error::without_url()` 去除 URL，避免把查询参数等写入状态。 |
| 退避策略 | `restart_backoff: Duration` 默认 1 秒。第 `n` 次重启（从 0 开始）等待 `base * 2^n`，上限 60 秒；使用 `Duration::saturating_mul` 与移位上限防止溢出。退避在锁外执行，期间可被取消。 |
| 重启上限 | `max_restarts: u32` 默认 5。每次重启尝试（无论子进程是否成功拉起）都会增加 `restarts`；当 `restarts >= max_restarts` 时把状态置为 `Failed`、`last_error` 写入 `restart limit reached: <原因>`、`healthy = false`，守护任务结束，不再重试。 |
| 启动语义 | 只在操作者显式调用 `start_named` 时重置 `restarts`、`last_restart_at`、`last_error` 与 `healthy`；`begin_start` 不重置计数，守护任务内部的重启也绝不调用 `begin_start`，因此计数在一次运行内持续累计。 |
| 状态字段 | `NamedTunnelStatus` 新增 `restarts: u32`、`last_restart_at: Option<DateTime<Utc>>`、`last_error: Option<String>`、`healthy: bool`。`named_snapshot` 统一填充；`reap_locked` 在子进程退出时置 `healthy = false` 并记录退出原因。健康探测关闭（或 `auto_restart = false`）时，进程存活即视为 `healthy = true`，因为此时没有主动探测信号。 |
| 锁与取消 | `Inner` 使用标准库 `Mutex`；守护任务只在短临界区内读取快照、执行 reaping、递增计数与拉起子进程，任何 `.await`（睡眠、退避、健康探测）都在锁外。`stop` 先取出并取消 `CancellationToken`，再终止子进程并清空 token；守护任务在睡眠、退避和探测三处 `select!` 取消分支，保证停止后不再产生新重启。 |
| 子进程拉起 | 命令构造、`TUNNEL_TOKEN` 环境变量、stdout/stderr 排空、`Running` 状态与 `https://{hostname}` URL 统一收敛到 `spawn_named_child_locked`，由调用方持锁调用，避免 `stop` 与重启互相穿插导致“停止后又复活”。 |
| 日志红线 | 所有 warning 仅包含 hostname、重试次数、上限、退避时长和错误原因；token 不出现在日志、状态、错误文本或 `Debug` 输出中（`RedactedToken` 保持 redacted `Debug`/`Display`）。 |

## 后果

- Named Tunnel 从“一次性启动”变为受监督的长运行组件：进程退出与连续健康失败
  都会触发带退避的重启，崩溃循环最终以 `Failed` + `last_error` 收敛，而不是
  无限重试。
- 健康检查默认启用（30 秒一次，连续 3 次失败重启）。默认推导 URL
  `https://{hostname}/health` 假设控制面在隧道域名下暴露 `/health`；若部署
  不同，操作者需显式设置 `health_url` 或 `health_path`，或将 `health_path` 置空
  仅保留进程级守护。
- `healthy` 的语义是“进程存活且最近一次探测成功”；健康探测关闭时退化为
  “进程存活”。因此 `healthy = false` 且 `state = Running` 表示等待首次探测或
  探测暂时失败但尚未达到重启阈值，控制台可以据此显示降级状态。
- `stop` 后 `restarts` 保留为本次运行的历史值，便于诊断；token 立即清空，
  `healthy` 置为 `false`，不会在停止后继续递增计数或拉起新进程。
- `reqwest` 从 `sbot-server` 的 dev-dependency 提升为正式依赖（复用 workspace
  的 rustls 配置），用于健康探测；不引入额外 TLS 栈。守护任务与 axum TLS
  共用进程级 rustls provider 安装逻辑。
- 新增集成测试使用伪 `cloudflared` 脚本与本地 axum 健康端点，覆盖退出重启、
  指数退避上限、`stop` 取消和健康失败触发重启及恢复；测试不依赖真实
  `cloudflared` 或外网。
- Phase 2（token Keychain 存储、轮换、吊销）仍需在 `Inner` 之外增加持久化与
  权限边界；本 ADR 的 supervisor 只消费运行时 token，不改变 token 的来源与
  生命周期。
