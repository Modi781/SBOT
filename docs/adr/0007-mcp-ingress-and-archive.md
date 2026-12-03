# ADR-0007：MCP 客户端、入站信道与 `.sbotmem` 归档

| 项目 | 内容 |
|---|---|
| 状态 | Accepted |
| 日期 | 2026-12-03 |
| 关联 | ARCHITECTURE §4.7、PRD §8、M1-D4 / M1-E3 / M1-E4 / M1-H11 |

## 背景

M1 要求接入外部 MCP 工具、飞书/邮件信道与记忆归档。文档给出协议与安全原则，但未固定
传输实现、风险默认值和导入策略；这些决定会影响策略、审计与 UI。

## 决策

### MCP 客户端（M1-D4）

1. stdio 使用 argv 直接 spawn（不经过 shell），JSON-RPC 2.0 按行分帧；HTTP 使用
   JSON 或 SSE 响应，Accept 同时声明两种格式。握手为 `initialize` +
   `notifications/initialized`，随后 `tools/list`（支持 cursor 分页）。
2. 工具统一命名为 `mcp.<server>.<tool>`；schema 原样透传，缺失时回退为空 object schema。
3. 风险：`readOnlyHint=true` → R0，`destructiveHint=true` → R3，其余（含未声明）→ R2；
   不根据工具名猜测更低风险。
4. 工具结果标记 `untrusted=true` 与 `source=mcp:<server>`，正文只保留文本摘要；图片/资源
   以 mime/size/URI 摘要写入 metadata，原始内容留在 `raw`。工具结果永远不提升权限。
5. 自动重启只对传输失败生效且重试一次；超时/JSON-RPC 错误不重试，避免重复副作用。
   进程在关闭/丢弃时被杀；stderr 只记录行数/摘要，不记录环境变量或密钥。
6. HTTP 传输只支持请求/响应；服务端主动请求返回 `Unsupported`，stdio 返回 -32601。

### 入站信道（M1-E3 / M1-E4 / M1-E5）

1. 飞书 M1 先交付 Webhook 入站（URL 校验、verification token、v2 文本消息、自身消息过滤），
   统一调用 `engine.submit_inbound`；长连接订阅在后续版本补充。加密回调明确返回
   `encrypted_callbacks_unsupported`，不做猜测式解密。
2. 通用 Webhook 使用 HMAC-SHA256（timestamp + nonce + body），5 分钟重放窗口、nonce 缓存、
   按来源 IP 限流；未配置密钥时路由返回 404。
3. 邮件使用 SMTP 发送 + IMAP 轮询（默认 INBOX/30s）。按 Message-ID/References/In-Reply-To
   归并线程，Message-ID 去重，UID/消息 ID 双集合防重；自寄件与发件人白名单在归一化前过滤。
   已处理 UID 标记 `\Seen`；标记失败只记录健康状态，不丢弃已解析事件。正文/密码不写日志。
4. 所有入站事件归一化为不可变 Trigger，经 Router 快筛/模型判断后才创建任务；回复仍回原
   Thread。信道不能绕过策略或审批。

### `.sbotmem`（M1-H11）

1. 归档为 ZIP：`manifest.json` + `memories.jsonl` + 可选 `settings.json`；manifest 带
   `format=sbotmem`、schema_version、counts 与逐文件 SHA-256。
2. 默认导出 active+archived，排除 deleted 与 secret；`include_secret` 显式开启。
3. 导入默认 `dry_run`；`merge` 按 content hash + scope 去重并分配新本地 ID，外部内容默认
   `source=import`、`state=candidate` 隔离；`replace_scope` 必须提供 workspace id 确认字符串。
4. 校验 checksum、schema_version、条目大小与 JSONL 行；错误逐条报告且不回显正文。导入
   永不执行任何脚本；settings 只校验不在此版本应用。

## 后果

- MCP/信道/归档的安全边界可被策略与审计统一消费；未声明能力的默认风险为 R2。
- 飞书长连接、真实本地向量模型与 `.sbotmem` 加密/签名仍待后续；当前实现不声称覆盖。
