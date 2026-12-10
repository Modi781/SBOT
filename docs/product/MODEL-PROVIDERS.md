# SBOT 模型 Provider 规划

| 项目 | 内容 |
|---|---|
| 版本 | v0.1 Draft |
| 日期 | 2026-12-02 |
| 状态 | 产品目标定义（不含实现） |
| 关联 | [PRD](../archive/PRD-v0.7.md) · [技术架构](../tech/ARCHITECTURE.md) · [路线图](../archive/ROADMAP-v0.6.md) · [调研报告](../archive/RESEARCH-v0.5.md) |

> 本文只定义**目标、范围与验收标准**，不包含代码实现。模型 Provider 属于 M0/M1 的工程工作项，需在产品评审通过后启动。

---

## 1. 目标与范围

### 1.1 目标

为 SBOT 提供一个**统一的模型接入层**，让 Agent Core 不感知厂商差异：

- 同一套请求/事件模型，覆盖流式输出、工具调用、推理内容、用量统计与嵌入。
- 通过配置接入不同厂商与不同 API 形态，**新增 OpenAI 兼容厂商不需要改代码**。
- 维护模型能力目录（上下文窗口、最大输出、工具、视觉、推理、JSON、嵌入），在发请求前做能力校验。
- 统一鉴权、重试、限流、降级、成本记账与审计。
- 密钥不进入提示词、日志、工具参数与模型上下文。

### 1.2 非目标（首批）

- 自研推理引擎或模型权重托管。
- 所有厂商的全部专有参数（如厂商特有安全设置）的完整抽象；通过受控透传解决。
- 企业级模型网关（多租户配额、计费、审计导出）——P2。
- 图像/视频/语音生成模型的统一接入——P1 后评估。

### 1.3 核心原则

| 原则 | 说明 |
|---|---|
| 协议与厂商分离 | 一个协议适配器服务多个厂商；厂商差异用配置/预设表达 |
| 能力显式声明 | 不猜测模型能力；未知模型默认保守，需显式开启 |
| 失败快速且可解释 | 不支持的能力、鉴权错误、上下文超限在请求前或响应初即可识别 |
| 默认安全 | 密钥只从环境/密钥库读取；日志脱敏；模型输出视为不可信 |
| 可替换 | 同一任务可切换模型/厂商；降级链可配置 |
| 成本可见 | 每次请求记录 token 与费用；按任务/工作区聚合 |

---

## 2. 双层抽象

```mermaid
flowchart LR
  Core["Agent Core<br/>Router / Worker"] --> GW["Model Gateway<br/>路由 / 重试 / 记账 / 能力校验"]
  GW --> Reg["Provider Registry<br/>配置 + 厂商预设"]
  Reg --> C["OpenAI Chat 适配器"]
  Reg --> R["OpenAI Responses 适配器"]
  Reg --> A["Anthropic Messages 适配器"]
  Reg --> G["Gemini 适配器"]
  C --> V1["OpenCode Go / DeepSeek / OpenAI / OpenRouter / Ollama / 通义 / Kimi / GLM / SiliconFlow / 火山方舟"]
  R --> V2["OpenCode Go / OpenAI"]
  A --> V3["OpenCode Go / DeepSeek / Anthropic"]
  G --> V4["OpenCode Go / Gemini"]
```

### 2.1 协议适配器（Protocol Adapter）

负责一种 API 形态的请求构造、流式事件解析、错误映射与用量提取：

| 适配器 | 覆盖的 API |
|---|---|
| OpenAI Chat Completions | `/chat/completions`，SSE，tool_calls，usage |
| OpenAI Responses | `/responses`，事件流，function_call，reasoning |
| Anthropic Messages | `/v1/messages`，content blocks，tool_use/tool_result，SSE |
| Gemini generateContent | `:streamGenerateContent`，contents/parts，functionCall/Response |

适配器只关心协议，不关心厂商品牌。

### 2.2 厂商预设（Vendor Preset）

一个预设 = 协议 + 默认 Base URL + 鉴权方式 + 默认模型目录 + 能力标注。用户可覆盖任意字段。

同一厂商可以有多个预设（不同协议），例如：

- `opencode-go`：OpenAI Chat
- `opencode-go-responses`：OpenAI Responses
- `opencode-go-anthropic`：Anthropic Messages
- `deepseek`：OpenAI Chat
- `deepseek-anthropic`：Anthropic Messages

预设共享同一 API Key，但 `id` 必须唯一。

内置预设（`Preset`）可直接通过 `ProviderConfig::preset("<id>")` 或 `GatewayConfig::presets()` 获取；括号内为 `Preset::parse` 接受的可选别名：

| preset id | Provider | 协议 | Base URL | Key 环境变量 |
|---|---|---|---|---|
| `opencode-go`（`opencode`） | OpenCode Go | OpenAI Chat | `https://opencode.ai/zen/go/v1` | `OPENCODE_API_KEY` |
| `opencode-go-responses`（`opencode-responses`） | OpenCode Go | OpenAI Responses | `https://opencode.ai/zen/go/v1` | `OPENCODE_API_KEY` |
| `deepseek` | DeepSeek 官方 | OpenAI Chat | `https://api.deepseek.com` | `DEEPSEEK_API_KEY` |
| `openai` | OpenAI | OpenAI Chat | `https://api.openai.com/v1` | `OPENAI_API_KEY` |
| `anthropic`（`claude`） | Anthropic | Anthropic Messages | `https://api.anthropic.com` | `ANTHROPIC_API_KEY` |
| `gemini`（`google`） | Google Gemini | Gemini native | `https://generativelanguage.googleapis.com/v1beta` | `GEMINI_API_KEY` |
| `openrouter`（`open-router`） | OpenRouter | OpenAI Chat | `https://openrouter.ai/api/v1` | `OPENROUTER_API_KEY` |
| `ollama` | Ollama（本地） | OpenAI Chat | `http://localhost:11434/v1` | 无需（`auth = "none"`） |
| `qwen`（`dashscope`、`tongyi`） | 通义千问 / DashScope | OpenAI Chat | `https://dashscope.aliyuncs.com/compatible-mode/v1` | `DASHSCOPE_API_KEY` |
| `moonshot`（`kimi`） | Moonshot / Kimi | OpenAI Chat | `https://api.moonshot.cn/v1` | `MOONSHOT_API_KEY` |
| `zhipu`（`glm`） | 智谱 GLM | OpenAI Chat | `https://open.bigmodel.cn/api/paas/v4` | `ZHIPU_API_KEY` |
| `siliconflow`（`silicon-flow`） | SiliconFlow | OpenAI Chat | `https://api.siliconflow.cn/v1` | `SILICONFLOW_API_KEY` |
| `volcengine`（`ark`、`doubao`） | 火山方舟 Ark | OpenAI Chat | `https://ark.cn-beijing.volces.com/api/v3` | `ARK_API_KEY` |

> `GatewayConfig::defaults()` 默认启用 P0 五家（`opencode-go`、`deepseek`、`openai`、`anthropic`、`gemini`）；`opencode-go-responses` 与 P1 预设通过 `GatewayConfig::presets()` 获取，或按 id 单独解析。

---

## 3. 第一批 Provider 范围

### 3.1 优先级定义

| 级别 | 含义 | 交付阶段 |
|---|---|---|
| **P0** | 首批必须可用；覆盖主流 API 形态 | M0 验证 / M1 MVP |
| **P1** | 同一适配器下低成本扩展；建议 M1 一起验证 | M1 Beta |
| **P2** | 企业/长尾；按需求排期 | M2 后 |

### 3.2 P0：首批

| # | Provider | 协议 | 说明 |
|---|---|---|---|
| 1 | **OpenCode Go** | OpenAI Chat（默认） | 一个 Key 接入多家模型；同时提供 Responses / Anthropic / Gemini 端点 |
| 2 | **DeepSeek 官方** | OpenAI Chat | 官方模型 `deepseek-flash`、`deepseek-v4-pro`；另有 Anthropic 兼容端点 |
| 3 | **OpenAI** | OpenAI Chat + Responses + Embeddings | 官方 Chat/Responses 双协议；嵌入用于记忆 |
| 4 | **Anthropic** | Anthropic Messages | 原生 Messages API；不支持嵌入 |
| 5 | **Google Gemini** | Gemini native + Embeddings | 原生 generateContent 与嵌入 |

### 3.3 P1：常见厂商（建议同期验证）

| # | preset id | Provider | 协议 | 默认 Base URL（以官方为准） | Key 环境变量 |
|---|---|---|---|---|---|
| 6 | `openrouter` | OpenRouter | OpenAI Chat | `https://openrouter.ai/api/v1` | `OPENROUTER_API_KEY` |
| 7 | `ollama` | Ollama（本地） | OpenAI Chat | `http://localhost:11434/v1` | 无需（`auth = "none"`） |
| 8 | `qwen` | 通义千问 / DashScope | OpenAI Chat | `https://dashscope.aliyuncs.com/compatible-mode/v1` | `DASHSCOPE_API_KEY` |
| 9 | `moonshot` | Moonshot / Kimi | OpenAI Chat | `https://api.moonshot.cn/v1` | `MOONSHOT_API_KEY` |
| 10 | `zhipu` | 智谱 GLM | OpenAI Chat | `https://open.bigmodel.cn/api/paas/v4` | `ZHIPU_API_KEY` |
| 11 | `siliconflow` | SiliconFlow | OpenAI Chat | `https://api.siliconflow.cn/v1` | `SILICONFLOW_API_KEY` |
| 12 | `volcengine` | 火山方舟 Ark | OpenAI Chat | `https://ark.cn-beijing.volces.com/api/v3` | `ARK_API_KEY` |

### 3.4 P2：企业与长尾

| Provider | 协议 | 备注 |
|---|---|---|
| xAI | OpenAI Chat | `https://api.x.ai/v1` |
| Groq | OpenAI Chat | `https://api.groq.com/openai/v1` |
| Mistral | OpenAI Chat | `https://api.mistral.ai/v1` |
| Azure OpenAI | OpenAI Chat / Responses | 按资源端点；`api-key` 头；需独立鉴权策略 |
| AWS Bedrock | 专有 | SigV4；需要单独适配 |
| Google Vertex AI | 专有 | OAuth；与 Gemini 原生不同 |

> 产品建议：**P0 是首发承诺；P1 在同一适配器下只增加配置预设，应在 M1 一并验证**，否则“常见厂商”会变成实际不可用。P2 不进入 MVP 承诺。

---

## 4. 端点与鉴权（已核实 / 默认值）

### 4.1 OpenCode Go（已核实，2026-12-08）

Go 订阅与按量付费使用不同的 Base URL。SBOT 的 `opencode-go` 预设默认使用 `https://opencode.ai/zen/go/v1`（Chat / Responses / 模型列表已验证）；OpenCode 官方同时提供等价的 `https://opencode.ai/inference/go` 入口。按量付费仍使用 `https://opencode.ai/inference`。

| 能力 | 端点 |
|---|---|
| 模型列表 | `GET https://opencode.ai/zen/go/v1/models` |
| OpenAI Chat | `https://opencode.ai/zen/go/v1/chat/completions` |
| OpenAI Responses | `https://opencode.ai/zen/go/v1/responses` |
| Anthropic Messages | `https://opencode.ai/inference/go/anthropic/v1/messages` |
| Gemini 原生 | `https://opencode.ai/inference/go/google/v1beta/models/{model-id}` |
| Embeddings | `https://opencode.ai/inference/go/openai/v1/embeddings` |

鉴权：`Authorization: Bearer $OPENCODE_API_KEY`。

文本请求还必须携带稳定的会话 ID（`x-opencode-session`），并使用客户端自己的 User-Agent；缺失会话 ID 时 Go 端点直接返回 `400 MissingSessionID`。SBOT 通过通用的 `ProviderConfig.session_header` / `ProviderConfig.user_agent` 字段发送：`opencode-go` 预设预填 `x-opencode-session` 和 `sbot/<version>`。同一个 bot（router）的所有请求共用 `bot-<bot-id>`；任务执行使用 `task-<task-id>`；探活等无会话调用回退到进程内稳定的 Provider ID，不是每次请求随机。未配置这两个字段的 Provider 不会发送额外头。Embedding 与 Decision 请求不需要会话头。

所有出站请求（Chat、Embeddings、模型列表）都会经过 Provider 的 `RequestPipeline`，按顺序执行静态 Headers、鉴权、会话头、User-Agent 以及 Provider 特定阶段。新增渠道如果需要签名、租户头等特殊处理，实现 `RequestProcessor` 并在 `provider_processors` 注册即可，不需要修改协议适配器。

历史配置中的按量付费 URL `https://opencode.ai/inference/openai/v1` 会在 daemon 启动时归一化到 `https://opencode.ai/zen/go/v1`，并持久化迁移结果；`https://opencode.ai/zen/go/v1` 与 `https://opencode.ai/inference/go/openai/v1` 都是有效 Go 入口，不做互相改写。只带 id `opencode-go` 的 provider 配置文件也按 Go 处理。

免费 Chat 模型只允许在 OpenCode 内调用，其他客户端（包括 SBOT）会收到 `403`；预设目录因此只包含付费模型。

产品判断：

- 默认使用 **OpenAI Chat**，兼容性最好、调试成本最低。
- 当模型/任务需要 Responses 的推理或工具语义时，可切换到 `opencode-go-responses`。
- Anthropic / Gemini 端点用于特定客户端兼容与对比验证，不作为默认路径。

### 4.2 DeepSeek 官方（已核实，2026-12-02）

| 能力 | 端点 |
|---|---|
| OpenAI Chat | `https://api.deepseek.com/chat/completions` |
| Anthropic 兼容 | `https://api.deepseek.com/anthropic`（Anthropic SDK 拼接 `/v1/messages`） |
| 模型列表 | 待复核（OpenAI 兼容惯例为 `/models`） |

鉴权：`Authorization: Bearer $DEEPSEEK_API_KEY`。

模型：`deepseek-flash`、`deepseek-v4-pro`；旧别名 `deepseek-v4-flash`、`deepseek-v4-flash-vision-exp` 路由到 Flash。官方文档未表明支持 OpenAI Responses，因此**不纳入首批 Responses 路径**。

### 4.3 其他厂商默认值

| preset id | Provider | Base URL | 鉴权 | 备注 |
|---|---|---|---|---|
| `openai` | OpenAI | `https://api.openai.com/v1` | `Authorization: Bearer` | Chat / Responses / Embeddings |
| `anthropic` | Anthropic | `https://api.anthropic.com` | `x-api-key` + `anthropic-version: 2023-06-01` | Messages |
| `gemini` | Gemini | `https://generativelanguage.googleapis.com/v1beta` | `x-goog-api-key` | 原生 + 嵌入 |
| `openrouter` | OpenRouter | `https://openrouter.ai/api/v1` | Bearer | 可选 `HTTP-Referer`、`X-Title` |
| `ollama` | Ollama | `http://localhost:11434/v1` | 无（`auth = "none"`） | 本地模型 |
| `qwen` | 通义 DashScope | `https://dashscope.aliyuncs.com/compatible-mode/v1` | Bearer | OpenAI 兼容模式 |
| `moonshot` | Moonshot | `https://api.moonshot.cn/v1` | Bearer | OpenAI 兼容 |
| `zhipu` | 智谱 GLM | `https://open.bigmodel.cn/api/paas/v4` | Bearer | OpenAI 兼容 |
| `siliconflow` | SiliconFlow | `https://api.siliconflow.cn/v1` | Bearer | OpenAI 兼容 |
| `volcengine` | 火山方舟 | `https://ark.cn-beijing.volces.com/api/v3` | Bearer | 另有 `/api/coding/v3` 形态 |

> 除 OpenCode Go / DeepSeek 外，其余 Base URL 为行业默认值，落地前需以各厂商当期文档复核；配置必须允许覆盖。

---

## 5. 模型能力目录

### 5.1 能力字段

每个模型至少描述：

| 字段 | 说明 |
|---|---|
| `id` | 厂商模型 ID |
| `display_name` | 展示名 |
| `context_window` | 上下文窗口（token） |
| `max_output_tokens` | 最大输出 |
| `capabilities.streaming` | 是否支持流式 |
| `capabilities.tool_calls` | 是否支持工具调用 |
| `capabilities.parallel_tool_calls` | 是否支持并行工具调用 |
| `capabilities.vision` | 是否支持图像输入 |
| `capabilities.reasoning` | 是否返回推理内容/支持思考参数 |
| `reasoning.levels` | 该模型支持的思考档位（`off/minimal/low/medium/high/xhigh/max`） |
| `reasoning.default_level` | 模型默认档位（可选） |
| `reasoning.supports_toggle` | 是否还能显式关闭思考（可选） |
| `reasoning.source` | 档位来源：`provider` / `catalog` / `manual` / `unknown` |
| `capabilities.json_mode` | 是否支持 JSON/结构化输出 |
| `capabilities.embeddings` | 是否支持嵌入 |
| `pricing` | 输入/输出/缓存/推理 token 单价（可选） |
| `metadata` | 厂商特有信息（区域、模态、弃用时间） |

### 5.2 能力来源与优先级

```text
手动配置 > Provider 动态发现 > 内置目录/预设 > 通用回退
```

- **手动配置**：用户在模型设置里填写，`reasoning.source=manual`，刷新 Provider 时不覆盖。
- **Provider 动态发现**：打开 Provider 详情后从 `/models` 拉取。OpenCode Go 读取 `capabilities.reasoning.effort/toggle/default`；OpenRouter 读取 `reasoning.supported_efforts/default_effort`；其他兼容端点有同样字段时复用。
- **内置目录/预设**：随 SBOT 版本维护的少量已核实模型条目，`reasoning.source=catalog`。
- **通用回退**：支持思考但没有档位元数据的模型，UI 使用 `low/medium/high` 并标记为未验证；完全不支持思考的模型不展示档位。
- **保守未知**：未识别的模型默认 `streaming=true`、其余能力 `false`，必须显式开启。

同一个模型在不同渠道可能暴露不同档位，因此档位属于 `Provider + Model`，不能只按模型 ID 做全局表。

### 5.2.1 思考档位来源与映射

| 来源 | 读取字段 |
|---|---|
| OpenCode Go | `capabilities.reasoning.effort`、`toggle`、`default` |
| OpenRouter | `reasoning.supported_efforts`、`reasoning.default_effort` |
| 内置预设 | `ReasoningSpec.levels/default_level` |
| 手动配置 | Provider 详情页的“思考档位”编辑 |

请求时只发送模型声明的档位；切模型时按档位顺序 clamp 到最近的可用档位。协议映射：

- OpenAI Chat / Responses：`reasoning_effort` 或 `reasoning.effort`，`off` 发送为 `none`。
- Anthropic：`output_config.effort`；不支持该字段的旧模型请保持默认档位。
- Gemini 3+：`thinkingLevel`；Gemini 2.x：`thinkingBudget`。

### 5.3 能力校验（产品规则）

发请求前校验；不满足时**快速失败**并给出可操作错误，而不是让厂商返回模糊错误：

| 场景 | 行为 |
|---|---|
| 请求带工具，但模型 `tool_calls=false` | 拒绝，提示切换模型或关闭工具 |
| 请求带图片，但 `vision=false` | 拒绝，提示上传/切换 |
| 请求要求 JSON Schema，但 `json_mode=false` | 拒绝或降级为提示词约束（按工作区策略） |
| 请求档位不在模型 `reasoning.levels` 中 | Bot 按最近档位降级；直接 API 调用快速失败并列出 supported levels |
| 上下文超过 `context_window` | 拒绝并提示压缩/换模型；网关可提供压缩建议 |
| 请求嵌入，但 Provider 不支持 | 返回明确 `unsupported`，不回退到聊天模型 |

> 是否允许“自动降级/自动换模型”是产品开关，默认关闭，避免静默改变结果质量。

### 5.4 首批模型目录（示例，非穷举）

| Provider | 示例模型 | 能力要点 |
|---|---|---|
| OpenCode Go | `deepseek-v4.1-flash`、`kimi-k3`、`glm-5.3`、`minimax-m3.1-flash`、`gpt-5.6-luna` | 由网关翻译；免费模型仅限 OpenCode，外部客户端请用付费模型 |
| DeepSeek | `deepseek-flash`、`deepseek-v4-pro` | 流式、工具、推理；视觉按模型 |
| OpenAI | `gpt-6.1-sol`、`gpt-6-astra`、`gpt-5.5` | Chat/Responses；工具/视觉/推理 |
| Anthropic | `claude-sonnet-4-5`、`claude-opus-4-1` | Messages；工具/视觉/扩展思考 |
| Gemini | `gemini-2.5-pro`、`gemini-2.5-flash` | 原生工具/视觉/长上下文 |
| OpenRouter | `openai/gpt-5.5`、`anthropic/claude-sonnet-4-5`、`deepseek/deepseek-v4-pro` | 模型 ID 含 `/`，按第一个 `/` 切分 Provider |
| Ollama | `qwen3:8b`、`llama3.3:70b` | 本地；能力保守默认，按需显式开启 |
| 通义 DashScope | `qwen3-max`、`qwen-plus` | 工具、JSON；长上下文 |
| Moonshot | `kimi-k3`、`moonshot-v1-128k` | 工具、JSON；Kimi K3 支持推理 |
| 智谱 GLM | `glm-4.6` | 工具、推理、JSON |
| SiliconFlow | `deepseek-ai/DeepSeek-V3` | 工具、JSON |
| 火山方舟 Ark | `doubao-seed-1.6` | 工具、视觉、推理 |

> 模型目录是**可配置的默认值**，不承诺长期准确；发布前用当期厂商文档校准。

---

## 6. 配置与密钥

### 6.1 配置形态

产品目标是“配置驱动接入”，新增 OpenAI 兼容厂商不需要改代码：

```toml
default_model = "opencode-go/deepseek-v4.1-flash"

[[providers]]
id = "opencode-go"
protocol = "openai_chat"          # openai_chat | openai_responses | anthropic | gemini
base_url = "https://opencode.ai/zen/go/v1"
auth = "bearer"
api_key_env = "OPENCODE_API_KEY"
timeout_secs = 120
session_header = "x-opencode-session"   # 可选：文本请求携带会话 ID 的头名
user_agent = "sbot/0.1.0"               # 可选：网关要求客户端标识时设置

[[providers.models]]
id = "deepseek-v4.1-flash"
display_name = "DeepSeek V4.1 Flash"
context_window = 1000000
max_output_tokens = 128000
capabilities = { streaming = true, tool_calls = true, reasoning = true, vision = true, json_mode = true }

# 可选：该模型支持的思考档位；缺省时 UI 回退到 low/medium/high。
[providers.models.reasoning]
levels = ["low", "high", "max"]
source = "catalog"

[[providers]]
id = "deepseek"
protocol = "openai_chat"
base_url = "https://api.deepseek.com"
auth = "bearer"
api_key_env = "DEEPSEEK_API_KEY"

[[providers]]
id = "gemini"
protocol = "gemini"
base_url = "https://generativelanguage.googleapis.com/v1beta"
auth = "x_api_key"
api_key_env = "GEMINI_API_KEY"

# P1：OpenAI Chat 兼容预设（OpenRouter / Ollama / 通义 / Kimi / GLM / SiliconFlow / 火山方舟）
[[providers]]
id = "openrouter"
protocol = "openai_chat"
base_url = "https://openrouter.ai/api/v1"
auth = "bearer"
api_key_env = "OPENROUTER_API_KEY"
headers = { "X-Title" = "SBOT" }   # 可选：OpenRouter 归因头

[[providers]]
id = "ollama"
protocol = "openai_chat"
base_url = "http://localhost:11434/v1"
auth = "none"                      # 本地无鉴权，不设置 api_key_env

[[providers]]
id = "qwen"
protocol = "openai_chat"
base_url = "https://dashscope.aliyuncs.com/compatible-mode/v1"
auth = "bearer"
api_key_env = "DASHSCOPE_API_KEY"

[[providers]]
id = "moonshot"
protocol = "openai_chat"
base_url = "https://api.moonshot.cn/v1"
auth = "bearer"
api_key_env = "MOONSHOT_API_KEY"

[[providers]]
id = "zhipu"
protocol = "openai_chat"
base_url = "https://open.bigmodel.cn/api/paas/v4"
auth = "bearer"
api_key_env = "ZHIPU_API_KEY"

[[providers]]
id = "siliconflow"
protocol = "openai_chat"
base_url = "https://api.siliconflow.cn/v1"
auth = "bearer"
api_key_env = "SILICONFLOW_API_KEY"

[[providers]]
id = "volcengine"
protocol = "openai_chat"
base_url = "https://ark.cn-beijing.volces.com/api/v3"
auth = "bearer"
api_key_env = "ARK_API_KEY"
```

> 上述 P1 条目也可以省略 Base URL/协议/模型，直接使用内置预设：`ProviderConfig::preset("openrouter")`、`Preset::parse("kimi")` 等。别名见 2.2 节。

### 6.2 重试、降级与熔断配置

```toml
# 每个 Provider 同时最多 4 个已打开的流；0 = 不限制
per_provider_concurrency = 4

[retry]
max_attempts = 3          # 总尝试次数（含首次），必须 >= 1
base_backoff_ms = 200     # 指数退避基数
max_backoff_ms = 2000     # 单次退避上限，同时限制 retry_after
jitter_ms = 100           # 确定性抖动上限，取值 0..=jitter_ms

[circuit_breaker]
failure_threshold = 3     # 连续可重试失败达到后熔断；0 = 关闭
cooldown_secs = 30        # 熔断时长，之后放行一个半开探测

[fallbacks]
# 键可以是角色名，也可以是 provider/model 引用
worker = ["deepseek/deepseek-v4-pro", "openai/gpt-6.1-sol"]
"opencode-go/deepseek-v4.1-flash" = ["deepseek/deepseek-v4-pro"]
```

- 键为角色名时，网关会合并该角色解析后的 `provider/model` 键，最终候选链按解析结果去重。
- 配置加载时只校验 `max_attempts >= 1`、降级条目非空且不得自降级；Provider/模型是否存在在首次使用时校验，因此允许先加载部分预设后再注册其余 Provider。
- 省略以上字段时行为与旧配置兼容：3 次尝试、200/2000ms 退避、100ms 抖动、每 Provider 4 并发、连续 3 次失败后熔断 30s。

### 6.3 配置规则

- `protocol` 决定适配器；`id` 是用户可见的 Provider 标识，必须唯一。
- 同一厂商多协议：配置多个 `providers` 条目，共享同一 `api_key_env`。
- `api_key` 与 `api_key_env` 二选一；**推荐只写 `api_key_env`**。
- 支持 `headers` 覆盖（代理、区域、OpenRouter 的 Referer/Title）。
- 支持 `timeout_secs`、重试次数、每 Provider 并发上限、熔断、代理、自定义 CA（企业网络）。
- 模型引用格式：`provider/model`；按**第一个 `/`** 切分，保留模型内部的 `/`（OpenRouter 常见）。
- 未指定 Provider 时使用 `default_model` 或唯一匹配的模型；多义时报错。
- 降级链 `[fallbacks]` 的键与条目都可以是角色名或 `provider/model`；条目按顺序尝试并按解析结果去重，不允许指向自身。

### 6.4 密钥管理

| 阶段 | 方案 |
|---|---|
| M0/M1 | 环境变量 / 本地配置文件（文件权限 0600，不入库） |
| M1 后 | OS Keychain（macOS）/ Credential Manager（Windows）/ Secret Service（Linux） |
| 云端 | KMS/Vault；按工作区隔离；短期凭证优先 |
| 企业 | BYOK、代理网关、区域路由、出网白名单 |

硬性要求：

- 密钥不得出现在提示词、模型上下文、工具参数、日志、追踪、诊断包中。
- 日志只记录 `provider_id`、`model_id`、`key_ref`（如 `env:OPENCODE_API_KEY`），不记录密钥值。
- 配置校验失败时，错误信息不得回显密钥。

---

## 7. 模型角色与路由

### 7.1 角色

| 角色 | 用途 | 建议模型档位 |
|---|---|---|
| `router` | 编排器：事件判断、任务分派、全局交互 | 快、便宜、稳定 |
| `worker` | 执行器：复杂任务、工具调用、长上下文 | 最强 |
| `utility` | 摘要、分类、标题、嵌入 | 便宜、低延迟 |
| `judge` | 评估/自检（可选） | 中等，独立于 worker |

### 7.2 单任务模型覆盖

用户可在创建任务时覆盖该任务的模型：CLI 使用 `sbot run --model`，RPC 使用 `task.create` 的 `model` 字段。取值可以是角色名（`router`/`worker`/`utility`/`judge`）或 `provider/model` 引用。

选择优先级：

1. 显式 `task.model`。
2. `roles.worker`（未显式指定时）。
3. `default_model`。

创建任务前会通过模型网关解析该值：未知 provider/model、未配置的角色或歧义模型直接返回参数错误，不创建任务。能力校验（流式、工具、JSON、上下文长度）在发出请求前完成。解析后的规范 `provider/model` 写入 Run，重试与恢复沿用同一模型。

### 7.3 路由策略

按以下顺序决策：

1. 任务/工作区显式指定模型。
2. 能力约束（工具、视觉、JSON、上下文长度）。
3. 预算与延迟约束。
4. 数据区域/合规白名单。
5. 可用性（熔断、限流）。
6. 降级链（配置顺序）。

### 7.4 降级与重试

**重试**（仅流式首 token 之前）

- 可重试：429、5xx、连接/网络错误。每个候选最多 `retry.max_attempts` 次（含首次）。
- 退避：`base_backoff_ms * 2^(attempt-1)` 加确定性抖动（由候选引用与尝试序号导出，不使用随机数），单次不超过 `max_backoff_ms`；Provider 返回的 `Retry-After` 优先，但同样被 `max_backoff_ms` 截断。
- 不可重试：鉴权（401/403）、参数/内容策略（4xx）、不支持的能力、响应解析失败。主候选出现这些错误时立即返回，不重试也不降级，避免掩盖用户/配置错误。

**降级**

- 候选链 = 主目标 + `[fallbacks]` 中该目标的条目（角色键与解析后的 `provider/model` 键合并），按解析后的 provider/model 去重。
- 降级条目可以是角色或 `provider/model`；每个条目按同一请求重新做能力校验，不兼容的条目跳过，不影响后续条目。
- 主目标因可用性失败（可重试错误耗尽或熔断跳过）或能力校验失败（`unsupported`）时进入降级；主目标解析失败（未知角色/Provider/模型引用）直接报错，不降级。
- 全部候选失败时返回主目标错误；例外是主目标因可用性失败、且某个降级条目给出了非可重试错误（如降级 Provider 鉴权失败、降级键无效），此时返回该更具体错误。降级条目的可重试错误不会覆盖主错误。

**熔断**（按 Provider）

- 每个 Provider 独立统计连续可重试失败；达到 `failure_threshold` 后跳过该 Provider 的所有候选（包括作为降级候选），持续 `cooldown_secs`。
- 冷却结束后放行一个半开探测；成功则清零并闭合，失败则重新计时。鉴权/参数错误不计数、不触发熔断。
- 熔断跳过表现为可重试的 503 `model_server_error`，便于上层按可用性处理。

**并发**

- `per_provider_concurrency` 限制每个 Provider 同时打开的流数量；许可在流打开前获取，并持有到流结束或丢弃。
- 重试/降级按候选顺序串行进行，失败候选的许可立即释放，因此同一 Provider 既做主候选又做降级候选不会死锁。
- 嵌入（`embed`）暂不应用重试、降级、熔断或并发限制，保持原有行为。

### 7.5 成本

- 记录：输入、输出、缓存命中、推理 token；按请求/任务/工作区聚合。
- 价格表可配置；未配置价格的模型只记 token，不估算费用。
- 预算：任务级/日级上限；超限暂停并请示，不静默降级。
- 缓存：稳定前缀（系统提示、工具 schema）优先命中；暴露缓存 token 用量。

---

## 8. 安全与合规

| 风险 | 控制 |
|---|---|
| 密钥泄露 | 环境/Keychain；日志脱敏；诊断包过滤；最小权限 Key |
| 数据外发 | 工作区级 Provider 白名单；出网域名白名单；敏感内容检查 |
| 供应商留存/训练 | 按 Provider 记录数据策略；企业可禁用；区域路由 |
| 提示词注入 | 模型输出与工具结果视为不可信；不因模型输出自动提升权限 |
| 供应链 | 锁定依赖；出网只到配置的 Base URL；代理可审计 |
| 审计 | 记录谁在何时用哪个 Provider/模型/Key 引用、token 与费用；默认不记录提示词正文 |

---

## 9. MVP 验收标准

1. **P0 五家可用**：OpenCode Go、DeepSeek、OpenAI、Anthropic、Gemini 均可通过配置接入并完成一次流式对话。
2. **四协议归一**：OpenAI Chat、OpenAI Responses、Anthropic Messages、Gemini 的文本流、工具调用、推理内容、用量事件被统一为同一事件模型。
3. **能力目录**：可列出每个模型的上下文、最大输出与能力；不支持的能力在请求前快速失败。
4. **工具调用**：至少验证单工具、并行工具、工具结果回传三种路径；流式增量可正确拼接。
5. **配置扩展**：新增一个 OpenAI 兼容厂商只需改配置，不改代码。
6. **可靠性**：429/5xx 有重试与降级；鉴权/参数错误不重试；流式首 token 前可重试。
7. **成本**：每次请求有 token 与费用记录；任务/工作区可聚合。
8. **安全**：密钥不出现在日志/追踪/错误信息中；配置校验不回显密钥。
9. **测试**：四协议均有 mock 契约测试；P0 厂商提供可选的在线冒烟测试（需显式开启）。
10. **文档**：配置示例、环境变量、错误码、能力矩阵齐全。

---

## 10. 开放问题

| # | 问题 | 倾向 |
|---|---|---|
| Q1 | OpenCode Go 默认走 Chat 还是 Responses | Chat 默认，Responses 按模型/任务切换 |
| Q2 | DeepSeek Anthropic 兼容端点的鉴权方式 | 落地前实测 `x-api-key` / Bearer，配置化 |
| Q3 | 动态模型发现 vs 静态目录 | 两者结合；显式配置优先 |
| Q4 | 未知模型能力推断 | 不推断；保守默认 + 显式开启 |
| Q5 | 价格数据来源 | 配置为主；后续接入厂商价格 API |
| Q6 | 本地模型（Ollama）优先级 | P1；与云端同协议，低成本 |
| Q7 | Keychain 支持时点 | M1 后；M0 先环境变量 |
| Q8 | Azure/Bedrock/Vertex 优先级 | P2；企业需求驱动 |
| Q9 | 厂商特有参数（thinking budget、safety、cache control） | 归一化常用字段 + 受控透传 |
| Q10 | 能力不满足时是否自动换模型 | 默认关闭；工作区可开启“允许降级” |

---

## 11. 参考

1. OpenCode Console / Go 文档：<https://opencode.ai/docs/console/go> · <https://opencode.ai/docs/zen>
2. DeepSeek API 文档：<https://api-docs.deepseek.com/>
3. OpenAI API：<https://platform.openai.com/docs/api-reference>
4. Anthropic Messages API：<https://platform.claude.com/docs/en/api/messages>
5. Gemini API：<https://ai.google.dev/api/generate-content>
6. 各厂商 OpenAI 兼容说明（OpenRouter、DashScope、Moonshot、智谱、SiliconFlow、火山方舟）

> 端点与鉴权以 2026-12-02 调研为准；上线前需复核。
