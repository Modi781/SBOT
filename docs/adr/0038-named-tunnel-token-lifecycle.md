# ADR-0038：Named Tunnel Token 生命周期与接入向导

| 项目 | 内容 |
|---|---|
| 状态 | Accepted |
| 日期 | 2026-12-04 |
| 关联 | M1-K3、ADR-0036、ADR-0037、ADR-0035、N2 |

## 背景

ADR-0037 完成了 Named Tunnel 的进程守护：健康探测、指数退避重启和状态字段。
但 token 仍只从 `config.token_env` 读取。操作者必须自己把 token 写进服务单元
环境或 shell 环境，既不方便，也容易出现在进程列表、日志或截图里。M1-K3
Phase 2 需要补齐 token 的 Keychain/file 存储、轮换与吊销、非交互式接入向导，
以及 DNS/域名路由和开机自启指引。

本 ADR 固化 token 的查找顺序、Keychain 后端与降级路径、文件权限、轮换/吊销
语义、一次性 CLI 命令和接入清单。Token 值仍然绝不进入 argv、日志或状态输出。

## 决策

| 决策 | 内容 |
|---|---|
| 查找顺序 | `TunnelTokenStore::resolve` 固定为：非空环境变量 > 启用的 OS Keychain > token 文件。环境变量为空视为未设置并继续；Keychain 未找到或后端不可用时静默继续；文件不存在返回 `None`。三者都没有时，`start_named` 返回包含环境变量名和文件路径提示的 `Config` 错误，daemon 记录可操作错误并继续本地运行，不崩溃。 |
| Token 上限 | 任何来源的 token 超过 8 KiB（`TOKEN_FILE_MAX_BYTES`）或包含 NUL 都视为 `Config` 错误；空文件、空输入同样拒绝。读取文件前先检查 metadata，避免把超大文件读入内存。 |
| Keychain 后端 | 优先评估 `keyring` 3.x；其 Linux secret-service 后端依赖 `libdbus-1` 开发头文件与 `pkg-config`，在缺少系统依赖的环境无法编译。因此不新增 Rust 依赖，改用平台命令后端：macOS `security add-generic-password -U -s sbot-cloudflared -a sbotd` / `find-generic-password` / `delete-generic-password`；Linux `secret-tool store --label=SBOT-cloudflared service sbot-cloudflared`（token 走 stdin）/ `lookup` / `clear`。服务名固定 `sbot-cloudflared`，账户名固定 `sbotd`。 |
| 命令后端降级 | 命令不存在、非零退出或后端不可用时，`save` 自动回退到文件并返回实际使用的 `TokenSource::File`；`delete` 忽略 Keychain 的未找到/不可用；`resolve` 继续读文件。`status` 只报告当前可解析的来源，不暴露 token。 |
| 文件存储 | `save` 在目标目录创建临时文件，Unix 下以 0600 创建、写入并 `sync_all`，再原子 `rename` 到目标路径；写入后再显式设置 0600。Windows 在 rename 冲突时先移除旧文件再重命名（非原子，文档说明）。路径的父目录按需创建。文件写入失败返回 I/O 错误，绝不回显 token。 |
| 轮换（库层） | `TunnelManager::rotate_named_token(config, new_token)` 先校验配置；若隧道正在运行则 `stop` 取消守护任务并结束子进程；随后通过 `TunnelTokenStore::save` 写入 Keychain 或文件；最后用**显式 token** 启动（`launch_named` 不经过环境变量解析），因此陈旧环境变量不能覆盖新 token。重启计数从零开始，返回 `NamedTunnelStatus`。 |
| 吊销（库层） | `TunnelManager::revoke_named_token(config)` 停止隧道、删除 Keychain 条目和 token 文件，状态保持 `Stopped`、`healthy=false`，重启计数保留用于诊断，返回 named 状态。删除失败以错误返回；缺失条目不算失败。 |
| 一次性命令 | `sbotd --tunnel-rotate-from PATH` 从文件读取新 token（trim，≤8 KiB），保存后打印 `{ok, token_source, token_file}` 并退出，不启动 daemon；`--tunnel-revoke` 删除 token 并打印 `{ok, removed}`；`--tunnel-status` 打印配置的 mode/hostname、检测到的 cloudflared 路径、token 来源与文件存在性（绝不含 token）以及 DNS 指引。`--clean`、`--backup-to`、`--restore-from`、`--tunnel-rotate-from`、`--tunnel-revoke`、`--tunnel-status`、`--tunnel-setup` 互斥，多于一个直接报错。 |
| 接入向导 | `sbotd --tunnel-setup --hostname <HOST> [--tunnel-token-file PATH]` 使用 `validate_named_hostname` 校验主机名；token 可来自文件或 stdin（无 token 时仅输出计划）。若提供 token 则保存并报告来源。输出 JSON 包含 `ok`、`hostname`、可选 `token_source`、可直接粘贴的 `[tunnel]` TOML 片段（`mode=named`、hostname、token_env、token_file、use_keychain、`auto_start=true`）、`dns_hint` 和 `next_steps`，随后退出。 |
| 配置默认值 | `NamedTunnelConfig` 新增 `token_file: Option<PathBuf>` 与 `use_keychain: bool`，库层默认 `None`/`false`，保证测试确定且不触发 OS 调用。daemon 的 `TunnelConfig` 新增 `#[serde(default)] token_file` 与 `#[serde(default = "default_true")] use_keychain`（默认开启 Keychain）。named 模式下 `token_file` 未配置时默认 `<data_dir>/cloudflared-token`；`~` 在 `normalize` 中展开。 |
| 启动日志 | daemon 在启动 Named Tunnel 前解析一次 token，仅记录来源（environment/keychain/file）、hostname 和 token 文件路径；未找到时记录环境变量名、文件路径与 `--tunnel-setup` 提示，并保持本地运行。`start_named` 会再次解析以实际启动。 |
| DNS/域名路由 | Named Tunnel 的公共 URL 固定为 `https://<hostname>`。Cloudflare 侧为 hostname 创建 CNAME，指向 Zero Trust 仪表盘显示的 tunnel target；token 本身携带 tunnel 路由，因此 daemon 不需要本地 ingress 配置。`--tunnel-status` 与 `--tunnel-setup` 都输出同一段指引。 |
| 开机自启 | 不自建新的自启机制，复用 N2 的 systemd user unit（`packaging/systemd/sbotd.service`）和 launchd plist（`packaging/launchd/dev.sbot.sbotd.plist`）。`auto_start` 字段在该向导中写为 `true`，实际随包安装的服务负责开机启动。 |
| Token 卫生 | SBOT 自身命令行不接受 token 值：轮换只读文件，向导读文件或 stdin。日志、状态、JSON、错误和 `Debug` 均不包含 token；`RedactedToken` 的 `Debug`/`Display` 固定输出 `[redacted]`。macOS `security` 后端按该工具接口把 token 放在其子进程参数中，这是唯一例外；SBOT 不记录该命令行。 |

## 后果

- 操作者可以在不把 token 写入 shell 历史或服务环境的情况下完成接入：
  `cloudflared tunnel token <NAME> | sbotd --tunnel-setup --hostname ...` 或
  `--tunnel-token-file`。向导输出的片段可直接落入 `~/.sbot/config.toml`。
- 查找顺序明确：临时覆盖可用环境变量；日常存储优先 Keychain；没有
  Keychain 工具或用户拒绝时自动落到 0600 文件，`token_source` 明确告知实际
  后端，避免“以为存进了 Keychain”。
- 轮换是“停止 → 落盘 → 用显式 token 重启”，不会因为旧环境变量仍然存在而
  继续使用旧 token；一次性 `--tunnel-rotate-from` 只负责落盘，运行中的 daemon
  需要重启（或通过库层 `rotate_named_token`）才能应用新 token。
- 吊销同时删除 Keychain 与文件，并保证隧道停止、状态不再报告健康；计数保留，
  便于事后判断吊销前是否发生过自动重启。
- 缺失 token 不再是启动失败：daemon 记录来源提示并继续提供本地控制面，
  避免因云端配置问题导致整个 agent 不可用。
- Keychain 命令后端不引入新编译依赖，可在没有 D-Bus 开发包的 Linux 环境构建；
  代价是 Linux 需要 `secret-tool`（libsecret）才真正使用 Keychain，否则退化为
  文件。macOS 的 `security` 命令行参数是已知例外，需在安全评审中保留说明。
- 8 KiB 上限、原子写入和 0600 权限把误配置与普通用户读取风险降到最低；Windows
  没有 Unix 权限位，仅依赖用户目录 ACL 与原子 rename 的降级实现。
- 自动化测试覆盖：环境变量优先于文件、文件 roundtrip 与 0600、删除、空/超大
  拒绝、`Debug`/`Display` 不含 token、轮换写入并重启、吊销停止并删除 token、
  一次性命令互斥、token 文件路径解析、setup 计划字段与 DNS 指引。Keychain
  路径在单元/集成测试中通过 `use_keychain=false` 关闭，不触碰真实 OS Keychain。
