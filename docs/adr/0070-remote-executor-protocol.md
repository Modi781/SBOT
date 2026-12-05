# ADR-0070：远程执行器协议与设备会话

| 项目 | 内容 |
|---|---|
| 状态 | Accepted |
| 日期 | 2026-12-05 |
| 关联 | ARCHITECTURE §4.11、§8、README |

## 背景

`devices` 表和任务 `device_id` 已存在，但设备绑定只影响排队与配额：工具仍在 Core 本机执行，
设备注册、心跳与“离线阻塞”没有真实的远程执行语义。原文要求计算、状态与环境分离：
端侧只执行，Core 持有任务与策略。

## 决策

1. **独立监听器**：新增 `sbot-executor` crate 与同名二进制。Core 在独立端口（默认
   `127.0.0.1:8788`）提供 TLS WebSocket，不复用 Web/移动端端口；协议帧定义在
   `sbot-protocol::executor`。执行器出站连接，不要求公网入站。
2. **PKI 与身份**：启用时在 `<data_dir>/executor` 生成 Core CA、服务端证书与设备证书；
   `device.enroll_ticket` 签发一次性 ticket，执行器提交 CSR，Core 签发的客户端证书 SAN 绑定
   device_id/workspace_id，证书 SHA-256 写入 `devices.public_key`。TLS 允许无客户端证书的
   连接，但只能 `enroll`；`hello` 必须提供与设备行匹配的指纹。`device.revoke` 立即断开会话。
3. **会话与完成语义**：`ExecutorHub` 维护 `device_id -> DeviceSession`；`invoke` 立即返回
   `Started`，完成/失败通过 `ToolReporter` 回投，复用 P2 的异步工具 drain、回执、撤销、
   `tool.status`/`tool.stop`。Core 侧超时兜底；重连替换旧会话并失败旧调用。
4. **路由**：`ToolRegistry` 增加 `RemoteToolDispatcher` 端口。任务带 `device_id` 且配置了
   hub 时，所有工具调用必须走执行器；未连接或能力不匹配直接失败，不回落本地执行。策略、
   审批、凭据注入仍在 Core。
5. **恢复**：断线将设备标记 `Offline` 并把运行中任务转 `Blocked`（通过 `watchdog_handled`
   阻止 worker 抢先写 `Cancelled`）；重连触发 `resume_device_tasks`，按并发/日配额启动新 Run。
6. **端侧边界**：执行器只持有 `ToolRegistry` 与 `--workspace-root`，所有 fs/shell 工具沿用
   既有路径沙箱；不持有 Engine/Store/Server。`hello` 后 Core 发送 `prepare_workspace`，执行器
   创建/校验自己的根目录并返回规范路径，不可写则拒绝会话。

## 后果

- 设备绑定成为强约束：配置了执行器后，设备任务不会在 Core 本地产生副作用。
- 设备证书与 CA 需要随部署备份；私钥仅以 0600 落盘。
- 当前吊销在握手时检查，尚未实现 CRL/OCSP；证书轮换与双向文件流是后续项。
- `device.enroll_ticket` 只允许本地控制器，ticket 不进入审计链；`device.executors` 只读。
- 独立 Watchdog 可通过会话表与设备状态观察执行器，但跨进程的 `sbot-watchdogd` 仍未实现。
