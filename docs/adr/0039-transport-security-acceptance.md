# ADR-0039：传输安全、令牌、限流与重放验收

| 项目 | 内容 |
|---|---|
| 状态 | Accepted |
| 日期 | 2026-12-04 |
| 关联 | M1-K5、M1-K6、ADR-0006、ADR-0025、ADR-0038、`docs/security/THREAT-MODEL.md` T4/T6/T13/T16 |

## 背景

M1 的控制面安全由五层组成：TLS/WSS 传输、短期能力令牌、RPC/WS 与 Webhook 限流、
Webhook 重放防护、重新配对式会话轮换。实现已经存在，但验收证据分散在多个测试文件：
TLS 只有自签名配置单测和明文 WebSocket 用例，限流和重放只有各自的局部测试，缺少一张
把“承诺—实现—测试”对齐的矩阵。本 ADR 固化 M1-K5 的验收标准，并说明哪些重放防护
由通用传输层提供、哪些由业务幂等提供。

E2EE（X25519 + HKDF + ChaCha20-Poly1305）不在 M1 实现，见 `THREAT-MODEL.md` 第 8 节；
本 ADR 只记录 M1 的传输层承诺，不把 TLS 表述为端到端加密。

## 决策

### 1. HTTPS/WSS

| 项目 | 决策 |
|---|---|
| 监听方式 | `Server::run` 在 `ServerConfig.tls = Some(TlsSettings)` 时使用 `axum_server::bind_rustls`；同一 axum Router 同时提供 HTTPS（`/rpc`、`/health`、`/api/session`、控制台静态资源）与 WSS（`/ws`）。未配置 TLS 时保持明文 HTTP/WS，仅用于回环开发。 |
| 证书来源 | `TlsSettings` 支持两种模式：`cert_path` + `key_path`（PEM，生产/受信证书）或 `self_signed = true` 且两者为空（内存生成 `localhost`、`127.0.0.1`、`::1` 自签名证书）。只给其中一个路径直接报配置错误。 |
| 自签名定位 | 自签名只用于开发、回环和自动化测试。客户端必须显式信任测试证书或按指纹校验；M1 不提供“自动信任任意证书”的客户端选项。生产远程访问使用 Named Tunnel 的受信证书或显式 PEM。 |
| 加密提供者 | 启动时安装 ring 作为进程级 rustls `CryptoProvider`，避免 axum-server/reqwest 同时引入 aws-lc-rs 与 ring 时的歧义 panic。 |
| 验收 | `crates/sbot-server/tests/full_stack.rs::tls_https_and_wss_roundtrip`：真实 TLS 监听 + `reqwest` 校验 `/health` 200/JSON ok + `tokio-tungstenite` 自定义 `ServerCertVerifier` 完成 WSS 握手，发送 `heartbeat` 与 `server.info` 并断言 `tls: true`；错误 token 在 WSS 握手阶段返回 HTTP 401。 |

### 2. 能力令牌与会话轮换

| 项目 | 决策 |
|---|---|
| TTL | 配对认领签发的能力令牌固定 `CAPABILITY_TTL_SECS = 900`（15 分钟）。令牌只存 SHA-256 哈希，不落明文。 |
| 过期语义 | 过期是硬失败：认证返回 `ReauthRequired`，HTTP 映射为 401 + `40102 reauth_required`。M1 没有静默刷新或续期接口；客户端必须重新配对/重新认证。 |
| 吊销 | `pairing.revoke(sid)` 立即把会话及其已签发客户端标记为 revoked；后续请求返回 401 + `40101 invalid_token`。吊销与过期使用不同错误码，便于客户端区分“重新配对”和“令牌被撤销”。 |
| 会话轮换 | M1 的轮换就是重新配对：先 `pairing.revoke` 旧 `sid`（旧令牌立即失效），再 `pairing.create` + `pairing.claim` 获得新令牌。设备名、工作区绑定、风险上限与角色由新会话重新确定。未主动吊销时旧令牌最多存活到 15 分钟 TTL 结束；不存在“旧令牌换新令牌”的刷新端点。 |
| 范围与角色 | 令牌继续绑定工作区、`max_risk`、能力列表和 Controller/Viewer 角色（ADR-0025）；轮换不会扩大这些约束，必须在新配对中重新授予。 |
| 验收 | `crates/sbot-server/src/pairing.rs::tests::revoke_invalidates_tokens`；`crates/sbot-server/tests/rpc.rs::expired_paired_token_requires_repairing`（过期 `40102`，重新配对后恢复）；`crates/sbot-server/tests/rpc.rs::paired_token_is_bound_to_workspace`。 |

### 3. 限流

| 项目 | 决策 |
|---|---|
| RPC/WS 预算 | `/rpc` 与 `/ws` 共用每个 token 哈希（无 token 时按来源 IP）120 次/分钟的滑动窗口。计数在认证之前执行，未认证请求同样消耗预算。 |
| RPC/WS 超限 | HTTP 429 + JSON-RPC error `code = 42901`、`message = "rate_limited"`；WS 升级请求同样返回 HTTP 429 + `42901`。 |
| Webhook 预算 | `/webhook/feishu`、`/webhook/generic` 按来源 IP 60 次/分钟，另有 256 KiB body 上限和 JSON content-type 校验；超限 HTTP 429 + `42901 rate_limited`。 |
| 窗口实现 | `RateLimiter` 为内存滑动窗口，按 key 维护时间戳队列；条目数超过 4096 时清理过期 key，避免无界增长。窗口和上限可在构造时注入，测试使用独立 harness 避免相互影响。 |
| 验收 | `crates/sbot-server/tests/rpc.rs::rpc_rate_limit_returns_429`（同一 token 连续 120 次成功，第 121 次 429/`42901`）；`crates/sbot-server/tests/webhooks.rs::webhook_rate_limits_per_source_ip`。 |

### 4. 重放防护

| 入口 | 防护 |
|---|---|
| 签名 Webhook | HMAC-SHA256 覆盖 `timestamp.nonce.body`；时间戳必须是 Unix 秒且与服务器时间相差不超过 300 秒（`DEFAULT_MAX_AGE_SECS`）；nonce 在窗口内只能使用一次，重复即 `42902 replay_detected`；时间戳窗口外返回 `40302`。校验发生在 JSON 归一化之前，未通过验签的请求不进入领域层。 |
| RPC/WS 变更 | 不使用通用 nonce。依赖四层组合：TLS/WSS 传输机密性、15 分钟短期令牌、服务端权威状态机（任务/审批/邮件草稿/撤销只能按合法边转移）、以及显式幂等键（`task.create.idempotency_key`、outbox `(workspace_id, idempotency_key)` 唯一约束、邮件草稿审批以 `email-draft:<draft_id>` 入 outbox）。 |
| 为什么 RPC 不做通用 nonce | 浏览器控制台、CLI 和网络重连会自然重试同一 JSON-RPC 请求；要求客户端先取 nonce 会引入额外往返、破坏离线重试，并在 WS 重连时制造新的失败模式。对读请求重复执行无副作用；对写请求，幂等键和状态机保证重复提交返回同一结果或安全失败，而不是再次执行外部动作。真正的“一次性外部副作用”（发邮件、执行 shell）仍受审批、风险等级和 outbox 幂等约束。 |
| 验收 | `crates/sbot-server/tests/webhooks.rs::generic_webhook_rejects_stale_timestamp`、`generic_webhook_rejects_replayed_nonce`、`generic_webhook_duplicate_is_acknowledged`；`crates/sbot-server/tests/outbox.rs` 的重复幂等键用例；`crates/sbot-server/tests/rpc.rs::email_draft_is_queued_only_after_approval`。 |

### 5. E2EE 边界

| 项目 | 决策 |
|---|---|
| M1 承诺 | 只承诺客户端到服务端/隧道边缘的 TLS 链路；Cloudflare 等中继在 TLS 终止后可见明文，M1 不对外宣称端到端加密。 |
| M2 计划 | 每设备 X25519 身份/临时密钥，HKDF 派生会话密钥，ChaCha20-Poly1305 加密帧；协议、降级显示和重放窗口在 M2 单独评审。详见 `docs/security/THREAT-MODEL.md` 第 8 节（E2EE 预研）。 |

## 验收矩阵

| 验收项 | 测试 |
|---|---|
| HTTPS `/health` 200 + JSON ok | `crates/sbot-server/tests/full_stack.rs::tls_https_and_wss_roundtrip` |
| WSS 握手、`heartbeat`、`server.info.tls = true` | `crates/sbot-server/tests/full_stack.rs::tls_https_and_wss_roundtrip` |
| 错误 token 在 TLS/WSS 握手阶段 401 | `crates/sbot-server/tests/full_stack.rs::tls_https_and_wss_roundtrip`、`websocket_roundtrip_and_auth` |
| 自签名证书可构建 rustls 配置 | `crates/sbot-server/src/server.rs::tls_tests::self_signed_rustls_config_builds_with_explicit_provider` |
| 能力令牌 15 分钟过期 -> `40102 reauth_required` | `crates/sbot-server/tests/rpc.rs::expired_paired_token_requires_repairing` |
| 吊销立即失效 | `crates/sbot-server/src/pairing.rs::tests::revoke_invalidates_tokens` |
| 工作区/风险绑定在轮换后仍需重新授予 | `crates/sbot-server/tests/rpc.rs::paired_token_is_bound_to_workspace`、`paired_token_risk_ceiling_caps_task_and_approvals` |
| RPC 第 121 次请求 429 + `42901` | `crates/sbot-server/tests/rpc.rs::rpc_rate_limit_returns_429` |
| Webhook 每 IP 限流 | `crates/sbot-server/tests/webhooks.rs::webhook_rate_limits_per_source_ip` |
| Webhook 时间戳窗口 | `crates/sbot-server/tests/webhooks.rs::generic_webhook_rejects_stale_timestamp` |
| Webhook nonce 一次性 | `crates/sbot-server/tests/webhooks.rs::generic_webhook_rejects_replayed_nonce` |
| 重复业务事件幂等确认 | `crates/sbot-server/tests/webhooks.rs::generic_webhook_duplicate_is_acknowledged` |

## 后果

- TLS 验收从“配置能构建”升级为“真实 HTTPS + WSS 往返”，WSS 与 HTTPS 共用同一
  Router 和认证逻辑，避免只在明文 WS 上验证控制面。
- 自签名证书在测试中由客户端自定义 verifier 显式接受；生产必须提供 PEM 或使用
  Named Tunnel 的受信证书。客户端信任配置仍是残余风险（见 `THREAT-MODEL.md`）。
- 过期与吊销使用不同错误码，远程客户端可以明确区分“需要重新配对”和“令牌已被
  管理员撤销”，但两者都需要重新配对才能继续。
- RPC 不引入通用 nonce 是有意的取舍：重复读安全，重复写靠幂等键和状态机收敛。
  代价是调用方在重试 `task.create` 等创建型操作时应复用同一 `idempotency_key`；
  省略时服务端生成新 ULID，会被视为新任务。
- 限流是单进程内存窗口；多实例部署需要外部共享限流器，M1 的本地守护进程模型不涉及。
- E2EE 仍是 M2 工作项；本 ADR 不改变 `THREAT-MODEL.md` 关于中继可见明文的结论。
