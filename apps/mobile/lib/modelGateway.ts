// Model gateway wire types and UI helpers.
//
// The daemon owns provider presets and validation; this module only mirrors the
// protocol shape, keeps the add-provider catalog and infers sensible defaults
// for manually added model IDs.

import type { RpcClient } from "./rpc";

export interface ModelCapabilities {
  streaming: boolean;
  tool_calls: boolean;
  parallel_tool_calls: boolean;
  vision: boolean;
  reasoning: boolean;
  json_mode: boolean;
  embeddings: boolean;
}

export interface ModelPricing {
  input_per_mtok: number;
  output_per_mtok: number;
  cached_input_per_mtok?: number | null;
  reasoning_per_mtok?: number | null;
}

export interface ModelSpec {
  id: string;
  display_name: string;
  enabled: boolean;
  context_window: number;
  max_output_tokens: number;
  capabilities: ModelCapabilities;
  pricing?: ModelPricing | null;
}

export interface ModelProvider {
  id: string;
  display_name: string;
  template_id?: string | null;
  protocol: string;
  base_url: string;
  auth: string;
  enabled: boolean;
  has_key: boolean;
  key_source: string;
  api_key_env?: string | null;
  timeout_secs: number;
  session_header?: string | null;
  user_agent?: string | null;
  models: ModelSpec[];
}

export interface ModelGatewayPolicy {
  max_attempts: number;
  base_backoff_ms: number;
  max_backoff_ms: number;
  per_provider_concurrency: number;
}

export interface ModelGatewayView {
  providers: ModelProvider[];
  roles: Record<string, string>;
  default_model?: string | null;
  source: string;
  policy: ModelGatewayPolicy;
}

export interface ModelProviderInput {
  id: string;
  display_name: string;
  template_id?: string | null;
  protocol: string;
  base_url: string;
  auth: string;
  api_key_env?: string | null;
  enabled: boolean;
  timeout_secs?: number;
  headers: Record<string, string>;
  session_header?: string | null;
  user_agent?: string | null;
  models: ModelSpec[];
}

export interface ModelTestResult {
  ok: boolean;
  provider_id: string;
  model_id?: string | null;
  latency_ms: number;
  category: string;
  detail: string;
}

export interface RemoteModel {
  id: string;
  display_name?: string | null;
}

export interface ProviderPreset {
  id: string;
  name: string;
  description: string;
  protocol: string;
  base_url: string;
  auth: string;
  api_key_env?: string;
  session_header?: string;
  user_agent?: string;
  models: string[];
}

export const PROTOCOL_OPTIONS: Array<{ id: string; label: string; short: string }> = [
  { id: "openai_chat", label: "OpenAI Chat Completions", short: "Chat" },
  { id: "openai_responses", label: "OpenAI Responses", short: "Responses" },
  { id: "anthropic", label: "Anthropic Messages", short: "Anthropic" },
  { id: "gemini", label: "Gemini generateContent", short: "Gemini" },
];

export const AUTH_OPTIONS: Array<{ id: string; label: string }> = [
  { id: "bearer", label: "Bearer" },
  { id: "x_api_key", label: "x-api-key" },
  { id: "none", label: "无需鉴权" },
];

/** User agent sent by providers that require a client identity. */
const SBOT_USER_AGENT = "sbot/0.1.0";

export const PROVIDER_PRESETS: ProviderPreset[] = [
  {
    id: "opencode-go",
    name: "OpenCode Go",
    description: "Chat Completions · 多模型统一入口",
    protocol: "openai_chat",
    base_url: "https://opencode.ai/inference/go/openai/v1",
    auth: "bearer",
    api_key_env: "OPENCODE_API_KEY",
    session_header: "x-opencode-session",
    user_agent: SBOT_USER_AGENT,
    models: ["deepseek-v4.1-flash", "kimi-k3", "minimax-m3.1-flash"],
  },
  {
    id: "deepseek",
    name: "DeepSeek",
    description: "Chat Completions · 官方 API",
    protocol: "openai_chat",
    base_url: "https://api.deepseek.com",
    auth: "bearer",
    api_key_env: "DEEPSEEK_API_KEY",
    models: ["deepseek-flash", "deepseek-v4-pro"],
  },
  {
    id: "openai",
    name: "OpenAI",
    description: "Chat Completions · 官方 API",
    protocol: "openai_chat",
    base_url: "https://api.openai.com/v1",
    auth: "bearer",
    api_key_env: "OPENAI_API_KEY",
    models: ["gpt-6.1-sol", "gpt-5.5"],
  },
  {
    id: "anthropic",
    name: "Anthropic",
    description: "Anthropic Messages · 官方 API",
    protocol: "anthropic",
    base_url: "https://api.anthropic.com",
    auth: "x_api_key",
    api_key_env: "ANTHROPIC_API_KEY",
    models: ["claude-sonnet-4-5", "claude-opus-4-1"],
  },
  {
    id: "gemini",
    name: "Google Gemini",
    description: "Gemini native · 官方 API",
    protocol: "gemini",
    base_url: "https://generativelanguage.googleapis.com/v1beta",
    auth: "x_api_key",
    api_key_env: "GEMINI_API_KEY",
    models: ["gemini-2.5-pro"],
  },
  {
    id: "openrouter",
    name: "OpenRouter",
    description: "Chat Completions · 多厂商聚合",
    protocol: "openai_chat",
    base_url: "https://openrouter.ai/api/v1",
    auth: "bearer",
    api_key_env: "OPENROUTER_API_KEY",
    models: [],
  },
  {
    id: "ollama",
    name: "Ollama",
    description: "本地推理 · 无需鉴权",
    protocol: "openai_chat",
    base_url: "http://localhost:11434/v1",
    auth: "none",
    models: ["llama3.2"],
  },
  {
    id: "qwen",
    name: "通义千问",
    description: "DashScope 兼容模式",
    protocol: "openai_chat",
    base_url: "https://dashscope.aliyuncs.com/compatible-mode/v1",
    auth: "bearer",
    api_key_env: "DASHSCOPE_API_KEY",
    models: ["qwen-max"],
  },
  {
    id: "moonshot",
    name: "Moonshot / Kimi",
    description: "Chat Completions · 官方 API",
    protocol: "openai_chat",
    base_url: "https://api.moonshot.cn/v1",
    auth: "bearer",
    api_key_env: "MOONSHOT_API_KEY",
    models: ["kimi-k2"],
  },
  {
    id: "zhipu",
    name: "智谱 GLM",
    description: "Chat Completions · BigModel",
    protocol: "openai_chat",
    base_url: "https://open.bigmodel.cn/api/paas/v4",
    auth: "bearer",
    api_key_env: "ZHIPU_API_KEY",
    models: ["glm-5.3"],
  },
  {
    id: "siliconflow",
    name: "SiliconFlow",
    description: "Chat Completions · 模型托管",
    protocol: "openai_chat",
    base_url: "https://api.siliconflow.cn/v1",
    auth: "bearer",
    api_key_env: "SILICONFLOW_API_KEY",
    models: [],
  },
  {
    id: "volcengine",
    name: "火山方舟",
    description: "Chat Completions · Ark",
    protocol: "openai_chat",
    base_url: "https://ark.cn-beijing.volces.com/api/v3",
    auth: "bearer",
    api_key_env: "ARK_API_KEY",
    models: [],
  },
  {
    id: "opencode-go-responses",
    name: "OpenCode Go (Responses)",
    description: "OpenAI Responses · 同一 Key",
    protocol: "openai_responses",
    base_url: "https://opencode.ai/inference/go/openai/v1",
    auth: "bearer",
    api_key_env: "OPENCODE_API_KEY",
    session_header: "x-opencode-session",
    user_agent: SBOT_USER_AGENT,
    models: ["deepseek-v4.1-flash", "kimi-k3"],
  },
];

const EMPTY_CAPABILITIES: ModelCapabilities = {
  streaming: true,
  tool_calls: true,
  parallel_tool_calls: true,
  vision: false,
  reasoning: false,
  json_mode: true,
  embeddings: false,
};

/** Conservative per-model defaults used when an ID is added manually. */
export function inferModelSpec(id: string): ModelSpec {
  const value = id.trim().toLowerCase();
  const base = {
    id: id.trim(),
    display_name: id.trim(),
    enabled: true,
    capabilities: { ...EMPTY_CAPABILITIES },
    pricing: null,
  };
  if (value.includes("embed") || value.includes("bge") || value.includes("e5")) {
    return {
      ...base,
      context_window: 8_192,
      max_output_tokens: 0,
      capabilities: {
        streaming: false,
        tool_calls: false,
        parallel_tool_calls: false,
        vision: false,
        reasoning: false,
        json_mode: false,
        embeddings: true,
      },
    };
  }
  if (value.includes("gemini")) {
    return { ...base, context_window: 1_000_000, max_output_tokens: 64_000 };
  }
  if (value.includes("claude")) {
    return { ...base, context_window: 200_000, max_output_tokens: 64_000 };
  }
  if (value.includes("deepseek")) {
    return { ...base, context_window: 1_000_000, max_output_tokens: 128_000 };
  }
  if (value.includes("gpt")) {
    return { ...base, context_window: 400_000, max_output_tokens: 128_000 };
  }
  if (value.includes("glm")) {
    return { ...base, context_window: 200_000, max_output_tokens: 32_000 };
  }
  if (value.includes("qwen")) {
    return { ...base, context_window: 256_000, max_output_tokens: 32_000 };
  }
  if (value.includes("kimi") || value.includes("moonshot")) {
    return { ...base, context_window: 256_000, max_output_tokens: 32_000 };
  }
  return { ...base, context_window: 128_000, max_output_tokens: 8_192 };
}

export function providerLabel(provider: Pick<ModelProvider, "display_name" | "id">): string {
  return provider.display_name || provider.id;
}

export function protocolLabel(protocol: string): string {
  return PROTOCOL_OPTIONS.find((option) => option.id === protocol)?.short ?? protocol;
}

export function protocolLongLabel(protocol: string): string {
  return PROTOCOL_OPTIONS.find((option) => option.id === protocol)?.label ?? protocol;
}

export function authLabel(auth: string): string {
  return AUTH_OPTIONS.find((option) => option.id === auth)?.label ?? auth;
}

export function modelRef(providerId: string, modelId: string): string {
  return `${providerId}/${modelId}`;
}

/** Split `provider/model` on the first slash. */
export function splitModelRef(reference: string): { providerId: string; modelId: string } {
  const value = reference.trim();
  const slash = value.indexOf("/");
  return slash > 0
    ? { providerId: value.slice(0, slash), modelId: value.slice(slash + 1) }
    : { providerId: "", modelId: value };
}

export function modelById(provider: ModelProvider, modelId: string): ModelSpec | null {
  return provider.models.find((model) => model.id === modelId) ?? null;
}

/** All enabled provider/model references in display order. */
export function availableModels(view: ModelGatewayView): Array<{
  provider: ModelProvider;
  model: ModelSpec;
  reference: string;
}> {
  const rows: Array<{ provider: ModelProvider; model: ModelSpec; reference: string }> = [];
  for (const provider of view.providers) {
    if (!provider.enabled) continue;
    for (const model of provider.models) {
      if (!model.enabled) continue;
      rows.push({ provider, model, reference: modelRef(provider.id, model.id) });
    }
  }
  return rows;
}

export function providerStatus(provider: ModelProvider): {
  label: string;
  tone: "ready" | "muted" | "warning";
} {
  if (!provider.enabled) return { label: "已停用", tone: "muted" };
  if (!provider.has_key) return { label: "未配置密钥", tone: "warning" };
  return { label: "就绪", tone: "ready" };
}

export function keySourceLabel(source: string): string {
  if (source === "local") return "本机保存";
  if (source === "config") return "配置文件";
  if (source.startsWith("env:")) return source.slice(4);
  return "未配置";
}

export function formatTokens(value: number): string {
  if (value <= 0) return "—";
  if (value >= 1_000_000) return `${Math.round(value / 100_000) / 10}M`;
  if (value >= 1_000) return `${Math.round(value / 1_000)}k`;
  return String(value);
}

export function toProviderInput(provider: ModelProvider): ModelProviderInput {
  return {
    id: provider.id,
    display_name: provider.display_name,
    template_id: provider.template_id ?? null,
    protocol: provider.protocol,
    base_url: provider.base_url,
    auth: provider.auth,
    api_key_env: provider.api_key_env ?? null,
    enabled: provider.enabled,
    timeout_secs: provider.timeout_secs,
    headers: {},
    session_header: provider.session_header ?? null,
    user_agent: provider.user_agent ?? null,
    models: provider.models.map((model) => ({
      ...model,
      capabilities: { ...model.capabilities },
      pricing: model.pricing ?? null,
    })),
  };
}

/** `ProviderGroup` shaped for the bot model picker. */
export function providerGroups(view: ModelGatewayView): Array<{
  id: string;
  name: string;
  models: Array<{ id: string; name: string; vision?: boolean; reasoning?: boolean }>;
}> {
  return view.providers
    .filter((provider) => provider.enabled)
    .map((provider) => ({
      id: provider.id,
      name: providerLabel(provider),
      models: provider.models
        .filter((model) => model.enabled)
        .map((model) => ({
          id: model.id,
          name: model.display_name || model.id,
          vision: model.capabilities.vision,
          reasoning: model.capabilities.reasoning,
        })),
    }))
    .filter((group) => group.models.length > 0);
}

export async function fetchGateway(rpc: RpcClient): Promise<ModelGatewayView> {
  return rpc.call<ModelGatewayView>("model.gateway.get", {});
}
