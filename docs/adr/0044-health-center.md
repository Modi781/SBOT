# ADR-0044：健康中心、连接测试与错误诊断

| 项目 | 内容 |
|---|---|
| 状态 | Accepted |
| 日期 | 2026-12-04 |
| 关联 | M2-M1、ADR-0014、ADR-0019、ADR-0033、ADR-0039、`crates/sbot-server/src/health.rs`、`crates/sbot-server/web/app.js` |

## 背景

M1 已有 `/health`（进程存活）、`/metrics`（聚合计数器）、`server.info`、
`watchdog.status`、`device.list` 等分散入口，但排障时需要逐个调用并自行拼接。
通道适配器、Provider、设备心跳、SQLite 完整性、隧道与配对角色缺少一个只读的
统一视图，也缺少“点一下验证配置/连通性”的有界探针。

## 决策

| 决策 | 内容 |
|---|---|
| 新增 RPC | `health.status` 返回聚合快照；`health.test` 一次只跑一个目标探针。均为新增方法，不改变既有方法语义。 |
| 聚合来源 | `server` 取 `ServerState`（uptime、版本、TLS、隧道模式、demo 标记、`model_name`）；`providers` 取新增的 `EngineApi::model_roles()`，默认空实现，真实 Engine 读取网关的 default/router/worker/utility/judge；`channels` 取 `Store::list_channels`；`devices` 取 `Store::list_devices` 并计算 total/online/offline/stale/revoked；`watchdog` 复用 `EngineApi::watchdog_status`；`metrics` 复用 `EngineApi::metrics_snapshot`；`storage` 运行 `PRAGMA quick_check` + `PRAGMA foreign_key_check` 并 stat daemon 注入的 `database_path`；`pairing` 复用 `pairing.control_snapshot()`。 |
| 设备陈旧阈值 | 仍标记 online 但最后心跳超过 90 秒记为 stale，与 Engine watchdog 的设备健康检查窗口一致；探针的 `ok` 要求 online 且心跳新鲜。 |
| 状态短列表 | 设备列表最多返回 50 条，计数覆盖全部设备；`health.status` 不返回设备公钥。 |
| 令牌/秘密 | `HealthChannelView` 只序列化 id、kind、显示名（仅 `config.name`/`config.label`）和 enabled/status，绝不序列化 `Channel.config`；不返回令牌、配对 token 哈希、SMTP/IMAP/Feishu 密钥、提示词、文件内容或完整错误体。`health.status` 的子模块失败只产生固定 `warnings` 字符串。 |
| 错误脱敏 | 模型探针错误先经 Engine 的 `redact_secrets`（含 `sk-`、`ghp_`、`AKIA`、`token=`/`password=` 等模式）再截断到 200 字符；存储探针失败只报告“integrity check failed/timed out”，不回显 SQLite 行数据；通道/设备查询失败只返回固定短句。 |
| 探针语义 | `model`：用 worker/默认模型发起一次真实 completion（“Reply with the single word OK.”，`max_tokens=8`）并记录延迟；未配置模型时返回 `ok=false` 的“no model configured”可操作提示。`channel:<id>`：只检查该通道是否存在、是否启用以及对应适配器配置是否存在（webhook token、Feishu long-connection env、SMTP/IMAP env），**不发送任何消息**。`device:<id>`：检查状态、最后心跳年龄与能力列表。`tunnel`：报告模式、demo-only、公开端点是否可用。`storage`：运行完整性检查并报告外键违规。 |
| 有界与非阻塞 | 所有探针通过 `tokio::time::timeout` 限制在 5 秒内；通道/设备/隧道/存储探针不做外部网络请求，模型探针是唯一的计费/外部调用。探针失败是正常的 `ok=false` 结果，只有非法 `target` 返回 `invalid_target` 协议错误。 |
| 授权与成本 | `health.status` 与 `health.test` 均要求 `task.read`。`model` 探针会消耗 token，额外要求 `task.write` 且调用者必须是 controller（本地调用天然满足）；通道/设备/隧道/存储探针只读，viewer 可用。 |
| 控制台 | 新增独立路由 `#/health`（不复用已很长的 Settings），导航新增 Health。卡片展示 Server/Provider/Channels/Devices/Watchdog/Storage/Tunnel/Pairing；提供 “Test model”“Test tunnel”“Check storage” 与每通道/每设备 “Probe”，结果内联显示 ok/失败、延迟与脱敏 detail。最近 watchdog 告警复用既有 `openDiagnosis(task_id)` 诊断弹窗。加载/错误/空态复用现有 helper，移动端沿用响应式 `kv-grid`/card 布局。 |
| 协议边界 | `sbot-protocol` 只拥有线类型：`HealthMetricsView`/`HealthLatencyView`、`HealthModelRole`、`HealthModelProbe` 等；engine 的 `EngineMetricsSnapshot`/`ModelRoleView`/`ModelProbe` 留在 engine，由 server 的 `health.rs` 做单向映射。protocol 不依赖 engine，符合 ARCHITECTURE §4.1。 |
| 客户端 | `sbot-client` 增加 `health_status` 与 `health_test` 包装，复用协议类型。 |

## 后果

- 排障从“逐个 RPC + 人工拼接”变为一次只读快照；控制台可直接验证模型、隧道、
  存储和通道配置，减少误判为“系统挂了”的配置问题。
- `health.status` 会执行 SQLite `quick_check` 与一次引擎指标/看门狗读取；数据量大时
  完整性检查有成本，因此 UI 只在进入 Health 路由或手动刷新时调用，并设置 5 秒超时。
- 通道探针是配置探针而不是端到端发送测试；它不会发现“配置正确但远端拒收”的问题，
  这是为了避免健康检查触发真实外发消息和副作用。
- 模型探针会真实消耗少量 token，因此收紧为 `task.write` + controller；viewer 仍可
  查看状态并运行免费探针。
- 协议与 engine 的边界保持单向：protocol 不依赖 engine 或任何其他业务 crate，
  server 负责把 engine 快照映射为协议线类型；代价是 server 多一层机械转换，但协议
  可被所有层安全依赖。
- 设备短列表上限 50 与状态聚合解耦：大部署可在 UI 看到一个准确的计数，同时避免
  一次响应过大；需要完整设备列表时仍使用 `device.list`。
- daemon 同时注入 `data_dir` 与实际的 `database_path`（来自其单一
  `database_path()` 配置入口）；`db_bytes` 直接 stat 该路径，不假设固定文件名。
  测试或嵌入式使用方不提供时 `db_bytes` 为 `null`，不影响其余字段。
- 本 ADR 不修改 `docs/plan/IMPLEMENTATION-PLAN.md`；计划状态由维护者统一更新。
