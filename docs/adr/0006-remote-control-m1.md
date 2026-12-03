# ADR-0006：M1 远程控制令牌与本地信任边界

| 项目 | 内容 |
|---|---|
| 状态 | Accepted |
| 日期 | 2026-12-03 |
| 关联 | PRD §8、ARCHITECTURE §8、M0-F/M1-K |

## 背景

M1 要求手机浏览器通过 Cloudflare Tunnel 远程控制，未配对设备不得访问任何工作区；
E2EE 在 M2。需要明确本地 CLI/浏览器与远程浏览器的认证差别。

## 决策

1. `sbotd` 启动时生成 32 字节本地令牌（base64url），写入数据目录（0600），CLI 从
   `SBOT_TOKEN` 或令牌文件读取。本地 Web 通过 `GET /api/session` 获取令牌；该端点只对
   回环地址返回令牌，经隧道访问时返回 401。
2. 远程必须走配对：Core 生成 `sid`、6 位确认码、5 分钟 TTL；浏览器提交码后获得 15 分钟
   能力令牌（内存中只存 SHA-256 哈希）。令牌过期后需重新配对；M1 不做刷新令牌。
3. 请求认证优先级：本地令牌 → 配对令牌 → （可选）回环匿名信任。远程请求不享受回环信任，
   也不能获得本地令牌。
4. 能力令牌默认包含 `task.read/write/stop`、`approval.respond`、`receipt.read/undo`、
   `memory.read`、`settings.read`、`device.read`；不包含 `admin`。策略/设备/信道/凭据修改
   仅本地（`require_local`）。
5. 远程控制仅通过 WebSocket + JSON-RPC；心跳 20–30 秒；断线后 `sync.since(last_seq)`
   拉齐；所有命令带幂等键。不使用 SSE。
6. 隧道 token 只从环境/Keychain 读取，不写入日志或诊断包；M1 明确 Cloudflare 边缘可见
   内容，E2EE 在 M2。

## 单一控制者与只读观察者（M1-K8）

同一工作区同时只有一个 Controller。首次成功完成 `pairing.claim` 的客户端成为
Controller，之后配对成功的客户端为 Viewer；本地令牌始终视为 Controller。

- `control.status` 返回当前角色、控制者（`client_id`/`name`/`since`）、Viewer 数量与
  控制者是否过期，任何已认证调用方均可读取。
- `control.take_over` 对本地始终成功；对 Viewer 仅在没有控制者或控制者空闲超过
  `CONTROL_STALE_AFTER`（5 分钟）时成功，否则返回 `not_controller`（40350）。成功后
  调用方成为 Controller，原控制者降级为 Viewer，并在事件日志记录一次
  `device_status_changed` 事件。
- 该操作不参与 R3 二次确认，也不能绕过审批校验。
- Viewer 只允许只读方法；任何修改状态的方法都要求 Controller 或本地调用，否则返回
  `not_controller`（40350）。每次已认证 RPC 都刷新配对客户端的 `last_seen_at`，用于
  判定控制者是否过期。

## 后果

- 未配对远程请求在认证层被拒绝，不进入 RPC 处理。
- 本地令牌泄露等同本地管理员权限，因此令牌文件权限必须为 0600，且不得经隧道返回。
- 15 分钟令牌 + 重新配对是 M1 的可用性取舍；M2 引入设备密钥与刷新机制。
