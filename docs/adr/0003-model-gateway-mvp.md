# ADR-0003：模型网关 MVP 的协议与失败策略

| 项目 | 内容 |
|---|---|
| 状态 | Accepted |
| 日期 | 2026-12-03 |
| 关联 | MODEL-PROVIDERS、ARCHITECTURE §4.8、M0-C/M1-C |

## 背景

首批 Provider 包含 OpenAI 兼容、Anthropic、Gemini 与 OpenAI Responses 四种协议。
M1 需要先跑通“流式文本 + 工具调用 + 用量 + 错误映射”，同时允许离线测试与演示。

## 决策

1. 统一 `ModelProvider` trait：`stream(CompletionRequest) -> BoxStream<CompletionEvent>`
   与 `embed(EmbeddingRequest)`。事件包含文本增量、推理增量、完整工具调用、用量与结束。
2. M1 完整实现 OpenAI Chat Completions（SSE）与 Anthropic Messages；Gemini native 与
   OpenAI Responses 先以配置拒绝或后续适配器补充，不做能力猜测。
3. 提供 `MockProvider`（脚本化/回显）作为离线演示与契约测试的默认后端；未配置模型 Key
   时 Core 仍可启动并执行不依赖真实模型的演示任务。
4. 配置使用 TOML `providers`，密钥只从环境变量或 0600 配置文件读取；日志只记录
   `provider_id / model_id / key_ref`，错误信息不回显密钥。
5. 工具/视觉/JSON/上下文能力在请求前校验并快速失败；429/5xx/网络错误可重试一次，
   鉴权/参数/内容策略错误不重试；流式仅在首 token 前允许重试。
6. 成本以 micro-USD 记账；未配置价格时只记录 token，不估算金额。

## 后果

- 离线环境可用 Mock 完成端到端演示与测试。
- Gemini/Responses 在 M1 为显式不支持，避免“配置成功但运行失败”的静默问题。
- `BoxStream` 及 SSE 解析需要谨慎处理分片与多字节 UTF-8，由契约测试覆盖。
