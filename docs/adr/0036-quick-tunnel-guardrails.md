# ADR-0036：Quick Tunnel 仅演示定位与 WebSocket 传输验收

| 项目 | 内容 |
|---|---|
| 状态 | Accepted |
| 日期 | 2026-12-04 |
| 关联 | M1-K4、ADR-0020、ADR-0025、ADR-0035 |

## 背景

M1-K4 要求 Quick Tunnel 只能作为演示模式：公网 URL 随机、没有 SLA、没有可用性
承诺，产品内必须明确标注“仅演示”。此前 `TunnelStatus` 只有状态、URL 和消息，
`server.info` 只暴露当前公网端点（`tunnel`），控制台无法区分 Quick 与 Named
Tunnel，也无法在进程启动失败时仍提示所选模式是演示模式。远程事件通道只走
WebSocket，历史上缺少真实传输层的鉴权测试，而 README/计划中容易误以为存在 SSE。

本 ADR 固化 Quick Tunnel 的产品边界、状态字段、`server.info` 暴露方式、控制台
标注，以及用真实 WebSocket 传输验证心跳、`server.info`、坏 token 和“无 SSE”
路由的验收方式。

## 决策

| 决策 | 内容 |
|---|---|
| 演示标记 | `TunnelStatus` 与 `NamedTunnelStatus` 新增 `demo_only: bool` 与 `note: Option<String>`。Quick Tunnel 的所有快照（`status`、`start_quick` 返回值、`stop`）固定 `demo_only = true`，`note` 为 “Quick Tunnel is for demos only: random URL, no SLA, and no uptime guarantee.”；Named Tunnel 固定 `demo_only = false`、`note = None`。 |
| 覆盖全部构造路径 | 快照只在 `TunnelManager` 内构造：`status`、`stop`、`named_status`/`named_snapshot`、`start_named` 成功返回值均显式填写两个字段，避免未来新增分支漏标。 |
| `server.info` 暴露 | `ServerInfoResult` 新增 `tunnel_mode: Option<String>` 与 `tunnel_demo_only: bool`（均带 `#[serde(default)]`，旧客户端可反序列化）。`ServerConfig`/`ServerState` 保存相同字段，`Server::from_config`、`Server::new`/`apply_config` 透传。 |
| 模式来源 | daemon 在启动隧道前计算生效模式（`off`、`quick`、`named`；`--tunnel` 在 `off` 时升级为 `quick`），并在构建 `ServerState` 之前写入 `server_config.tunnel_mode`；`tunnel_demo_only = mode.eq_ignore_ascii_case("quick")`。即使 `cloudflared` 启动失败，控制台仍能看到“所选模式为 quick”。 |
| 控制台标注 | Settings 的 Server 区域在 `tunnel_demo_only` 为真或 `tunnel_mode === "quick"` 时显示醒目警告：“Quick Tunnel is demo-only: random URL, no SLA, no uptime guarantee. Use a Named Tunnel for everyday remote access.”。配对表单保留 “Quick tunnel (demo)” 标签。 |
| 无 SLA 承诺 | 产品文案不承诺 Quick Tunnel 的可用性、带宽、URL 稳定性或启动成功率；启动失败只记录一条 warning 并继续本地运行，不重试、不自动切换 Named Tunnel。 |
| Named Tunnel 推荐 | 日常远程访问使用 Named Tunnel（固定 `https://<hostname>`、token 只经环境变量传递）。Quick Tunnel 仅用于一次性演示与连通性验证。 |
| WebSocket 实测 | 新增 `tokio-tungstenite` 0.29 作为 `sbot-server` 的 dev-dependency（与 axum 0.8 自带的版本一致，仅测试使用）。`tests/full_stack.rs::websocket_roundtrip_and_auth` 在 `127.0.0.1:0` 上启动真实 `axum::serve`，连接 `ws://<addr>/ws?token=<local token>`，验证 heartbeat 返回数字 `latest_seq`、`server.info` 含 `tunnel_mode`/`tunnel_demo_only`、错误 token 在握手阶段得到 HTTP 401。 |
| 无 SSE 路由 | 事件流只通过 WebSocket 推送；服务端不注册 `/events` SSE 路由。测试用普通 GET `/events` 断言 404，把“没有 SSE”固化为可执行契约，而不是文档约定。 |

## 后果

- Quick Tunnel 的演示定位同时体现在库层状态、RPC `server.info` 和控制台 UI 上，
  脚本、CLI 与网页看到的是同一份 `demo_only` 事实。
- `tunnel_mode` 记录的是操作者选择的模式，不代表隧道一定启动成功；`tunnel` 仍是
  实际公网端点，二者语义分离，避免把“演示模式”误判为“隧道已可用”。
- `#[serde(default)]` 保证旧客户端/旧测试载荷继续可解析；服务端始终输出两个字段，
  新客户端无需额外包装。
- 集成测试使用真实 TCP + WebSocket 握手，覆盖 HTTP 升级失败路径（401）和真实
  帧读写；测试绑定临时端口，5 秒超时，不依赖固定端口或外部网络。
- `tokio-tungstenite` 只进入 dev-dependencies，生产依赖不增加；版本与 axum 的
  传输实现对齐，避免协议行为差异。
- 无 SSE 路由是显式契约：若未来新增 `/events`，需要新 ADR 并更新该测试，防止
  在缺少鉴权与断线重连设计的情况下意外暴露事件流。
- Quick Tunnel 仍可能因网络或 cloudflared 不可用而启动失败；产品不提供 SLA，
  只保证本地控制面继续工作，并在 Settings 中持续提示演示性质与 Named Tunnel
  的推荐路径。
