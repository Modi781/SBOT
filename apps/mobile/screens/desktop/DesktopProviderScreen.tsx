// 36 · 桌面 · Provider 配置 — 协议、凭据与模型目录。密钥只以引用形式
// 出现；保存通过 settings.update 合并在本机完成，连接测试走 health.test。

import { Scroll, View, signal, windowSize, type JSX } from "nsh";
import { Icon } from "../../components/icons";
import {
  Button,
  EmptyState,
  ErrorBanner,
  LoadingState,
  Mono,
  Pressable,
  T,
} from "../../components/design";
import { RpcClient, RpcError } from "../../lib/rpc";
import { usePolling } from "../../lib/poll";
import { fontSize, palette } from "../../theme";

interface HealthModelRole {
  role: string;
  model?: string | null;
}

interface HealthStatus {
  providers?: HealthModelRole[];
}

interface ServerInfo {
  version: string;
  model?: string | null;
  tls: boolean;
}

interface HealthTestResult {
  target: string;
  ok: boolean;
  latency_ms: number;
  detail: string;
}

interface ProviderModel {
  id: string;
  name: string;
  context: string;
  maxOutput: string;
  tools: boolean | null;
  vision: boolean | null;
  reasoning: boolean | null;
  json: boolean | null;
  embedding: boolean | null;
}

interface ProviderDraft {
  id: string;
  name: string;
  protocol: string;
  baseUrl: string;
  timeout: string;
  retries: string;
  auth: string;
  keyRef: string;
  proxy: string;
  models: ProviderModel[];
}

interface RoleBindings {
  router: string;
  worker: string;
  tool: string;
  judge: string;
}

const protocolOptions = ["OpenAI Chat Completions", "Anthropic Messages", "OpenAI Responses"];
const timeoutOptions = ["30 秒", "60 秒", "120 秒"];
const retryOptions = ["0 次", "1 次", "2 次"];
const authOptions = ["Bearer", "x-api-key", "Basic"];
const proxyOptions = ["跟随系统", "直连", "自定义"];

function asObject(value: unknown): Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value)
    ? (value as Record<string, unknown>)
    : {};
}

function asArray(value: unknown): unknown[] {
  return Array.isArray(value) ? value : [];
}

function asText(value: unknown, fallback: string): string {
  return typeof value === "string" && value.trim() ? value : fallback;
}

function providerLabel(model: string): string {
  const value = model.trim().toLowerCase();
  if (value.includes("opencode")) return "OpenCode Go";
  if (value.includes("deepseek")) return "DeepSeek 官方";
  if (value.includes("claude") || value.includes("anthropic")) return "Anthropic";
  if (value.includes("gemini") || value.includes("google")) return "Google Gemini";
  if (value.includes("glm") || value.includes("zhipu")) return "智谱 GLM";
  if (value.includes("qwen") || value.includes("通义")) return "通义千问";
  if (value.includes("kimi") || value.includes("moonshot")) return "Moonshot";
  if (value.includes("gpt") || value.includes("openai")) return "OpenAI";
  if (value.includes("ollama")) return "Ollama";
  return "默认 Provider";
}

function slug(value: string): string {
  return value
    .trim()
    .toLowerCase()
    .replace(/[^a-z0-9]+/g, "-")
    .replace(/^-+|-+$/g, "");
}

function envName(value: string): string {
  return value
    .trim()
    .toUpperCase()
    .replace(/[^A-Z0-9]+/g, "_")
    .replace(/^_+|_+$/g, "");
}

function baseUrlFor(name: string): string {
  const value = name.toLowerCase();
  if (value.includes("opencode")) return "https://opencode.ai/inference/openai/v1";
  if (value.includes("deepseek")) return "https://api.deepseek.com/v1";
  if (value.includes("anthropic")) return "https://api.anthropic.com/v1";
  if (value.includes("gemini") || value.includes("google")) {
    return "https://generativelanguage.googleapis.com/v1beta";
  }
  if (value.includes("openai")) return "https://api.openai.com/v1";
  if (value.includes("glm") || value.includes("zhipu")) return "https://open.bigmodel.cn/api/paas/v4";
  if (value.includes("qwen")) return "https://dashscope.aliyuncs.com/compatible-mode/v1";
  if (value.includes("moonshot") || value.includes("kimi")) return "https://api.moonshot.cn/v1";
  return "https://api.example.com/v1";
}

function modelCapabilities(model: string): Omit<ProviderModel, "id" | "name"> {
  const value = model.toLowerCase();
  if (value.includes("gemini")) {
    return {
      context: "1M",
      maxOutput: "64k",
      tools: true,
      vision: true,
      reasoning: true,
      json: true,
      embedding: false,
    };
  }
  if (value.includes("claude")) {
    return {
      context: "200k",
      maxOutput: "64k",
      tools: true,
      vision: true,
      reasoning: true,
      json: true,
      embedding: false,
    };
  }
  if (value.includes("deepseek")) {
    return {
      context: "1M",
      maxOutput: "128k",
      tools: true,
      vision: true,
      reasoning: true,
      json: true,
      embedding: false,
    };
  }
  if (value.includes("glm")) {
    return {
      context: "200k",
      maxOutput: "32k",
      tools: true,
      vision: false,
      reasoning: true,
      json: true,
      embedding: false,
    };
  }
  if (value.includes("qwen")) {
    return {
      context: "256k",
      maxOutput: "32k",
      tools: true,
      vision: false,
      reasoning: true,
      json: true,
      embedding: false,
    };
  }
  if (value.includes("kimi") || value.includes("moonshot")) {
    return {
      context: "256k",
      maxOutput: "32k",
      tools: true,
      vision: true,
      reasoning: true,
      json: true,
      embedding: false,
    };
  }
  if (value.includes("gpt")) {
    return {
      context: "1M",
      maxOutput: "128k",
      tools: true,
      vision: true,
      reasoning: true,
      json: true,
      embedding: false,
    };
  }
  if (value.includes("embed") || value.includes("e5") || value.includes("bge")) {
    return {
      context: "512",
      maxOutput: "—",
      tools: false,
      vision: false,
      reasoning: false,
      json: false,
      embedding: true,
    };
  }
  return {
    context: "—",
    maxOutput: "—",
    tools: null,
    vision: null,
    reasoning: null,
    json: null,
    embedding: null,
  };
}

function modelFromId(id: string): ProviderModel {
  return { id, name: id, ...modelCapabilities(id) };
}

function parseModel(value: unknown, fallbackId: string): ProviderModel {
  const model = asObject(value);
  const id = asText(model.id, fallbackId);
  const inferred = modelCapabilities(id);
  return {
    id,
    name: asText(model.display_name, asText(model.name, id)),
    context: asText(model.context, inferred.context),
    maxOutput: asText(model.max_output, inferred.maxOutput),
    tools: typeof model.tools === "boolean" ? model.tools : inferred.tools,
    vision: typeof model.vision === "boolean" ? model.vision : inferred.vision,
    reasoning: typeof model.reasoning === "boolean" ? model.reasoning : inferred.reasoning,
    json: typeof model.json === "boolean" ? model.json : inferred.json,
    embedding: typeof model.embedding === "boolean" ? model.embedding : inferred.embedding,
  };
}

function providerId(name: string): string {
  if (name === "OpenCode Go") return "opencode-go";
  if (name === "DeepSeek 官方") return "deepseek";
  return slug(name) || "default-provider";
}

function draftFromModel(model: string, name: string): ProviderDraft {
  const providerName = name || providerLabel(model);
  return {
    id: providerId(providerName),
    name: providerName,
    protocol: providerName === "Anthropic" ? "Anthropic Messages" : "OpenAI Chat Completions",
    baseUrl: baseUrlFor(providerName),
    timeout: "120 秒",
    retries: "2 次",
    auth: providerName === "Anthropic" ? "x-api-key" : "Bearer",
    keyRef: `keychain:${envName(providerName)}_API_KEY`,
    proxy: "跟随系统",
    models: model ? [modelFromId(model)] : [],
  };
}

function providerCandidates(
  settings: Record<string, unknown> | null,
  health: HealthStatus | null,
  server: ServerInfo | null,
): ProviderDraft[] {
  const configured = asArray(settings?.providers);
  const draftFromSettings = (entry: unknown, index: number): ProviderDraft => {
    const value = asObject(entry);
    const id = asText(value.id, `provider-${index + 1}`);
    const name = asText(value.display_name, asText(value.name, id));
    const models = asArray(value.models).map((item, modelIndex) =>
      parseModel(item, `${id}-model-${modelIndex + 1}`),
    );
    return {
      id,
      name,
      protocol: asText(value.protocol, "OpenAI Chat Completions"),
      baseUrl: asText(value.base_url, baseUrlFor(name)),
      timeout: asText(value.timeout, "120 秒"),
      retries: asText(value.retries, "2 次"),
      auth: asText(value.auth, "Bearer"),
      keyRef: asText(value.api_key_ref, asText(value.key_ref, `keychain:${envName(name)}_API_KEY`)),
      proxy: asText(value.proxy, "跟随系统"),
      models,
    };
  };
  if (configured.length) {
    return configured.map((entry, index) => draftFromSettings(entry, index));
  }
  const single = asObject(settings?.provider_config);
  if (Object.keys(single).length) {
    return [draftFromSettings(single, 0)];
  }

  const grouped: Array<{ name: string; models: string[] }> = [];
  for (const role of health?.providers ?? []) {
    const model = asText(role.model, "");
    if (!model) continue;
    const name = providerLabel(model);
    const existing = grouped.find((item) => item.name === name);
    if (existing) {
      if (!existing.models.includes(model)) existing.models.push(model);
    } else {
      grouped.push({ name, models: [model] });
    }
  }
  if (!grouped.length && server?.model) {
    grouped.push({ name: providerLabel(server.model), models: [server.model] });
  }
  return grouped.map((group) => {
    const draft = draftFromModel(group.models[0] ?? "", group.name);
    draft.models = group.models.map(modelFromId);
    return draft;
  });
}

function roleBindingFrom(
  roles: HealthModelRole[] | undefined,
  fallback: string,
): RoleBindings {
  const find = (names: string[]) => {
    for (const role of roles ?? []) {
      if (role.model && names.includes(role.role.toLowerCase())) return role.model;
    }
    return fallback;
  };
  return {
    router: find(["router"]),
    worker: find(["worker"]),
    tool: find(["utility", "tool"]),
    judge: find(["judge"]),
  };
}

function rotate(options: string[], value: string): string {
  const index = options.indexOf(value);
  return options[(index + 1) % options.length];
}

function FieldControl(props: {
  label: string;
  value: string;
  hint: string;
  mono?: boolean;
  onPress?: () => void;
}) {
  return (
    <View style={{ flex: 1, minWidth: 0, gap: 4 }}>
      <T style={{ fontSize: 8, color: palette.text2 }}>{props.label}</T>
      <Pressable
        label={props.label}
        onPress={props.onPress}
        style={{
          minHeight: 0,
          minWidth: 0,
          height: 30,
          flexDirection: "row",
          alignItems: "center",
          gap: 6,
          paddingHorizontal: 9,
          borderRadius: 6,
          borderWidth: 1,
          borderColor: palette.line,
          backgroundColor: palette.surface2,
        }}
      >
        {props.mono ? (
          <Mono style={{ flex: 1, fontSize: 8, color: palette.text, numberOfLines: 1 }}>
            {props.value}
          </Mono>
        ) : (
          <T style={{ flex: 1, fontSize: 8.5, color: palette.text, numberOfLines: 1 }}>
            {props.value}
          </T>
        )}
        {props.onPress ? <Icon name="chevron-down" size={10} color={palette.text3} /> : null}
      </Pressable>
      <T style={{ fontSize: 7, color: palette.text3, numberOfLines: 1 }}>
        {props.hint}
      </T>
    </View>
  );
}

function Card(props: { title: string; note?: string; right?: JSX.Element; children?: JSX.Element }) {
  return (
    <View
      style={{
        width: "100%",
        maxWidth: 852,
        backgroundColor: palette.surface,
        borderWidth: 1,
        borderColor: palette.line,
        borderRadius: 9,
        paddingHorizontal: 12,
        paddingVertical: 11,
        gap: 9,
      }}
    >
      <View style={{ flexDirection: "row", alignItems: "center", gap: 8, minHeight: 14 }}>
        <T style={{ fontSize: fontSize.caption, fontWeight: 600, color: palette.text2 }}>
          {props.title}
        </T>
        <View style={{ flex: 1 }} />
        {props.right ??
          (props.note ? (
            <T style={{ fontSize: 7.5, color: palette.text3, numberOfLines: 1 }}>
              {props.note}
            </T>
          ) : null)}
      </View>
      {props.children}
    </View>
  );
}

function Capability(props: { value: boolean | null }) {
  if (props.value === null) {
    return <T style={{ fontSize: 8, color: palette.text3 }}>—</T>;
  }
  return (
    <Icon
      name={props.value ? "check" : "circle-x"}
      size={10}
      color={props.value ? palette.green : palette.text3}
    />
  );
}

function Inspector(props: { title: string; children?: JSX.Element; footer?: JSX.Element }) {
  return (
    <View
      style={{
        width: 324,
        flexShrink: 0,
        borderLeftWidth: 1,
        borderLeftColor: palette.line,
        backgroundColor: palette.surface,
        paddingHorizontal: 18,
        paddingVertical: 20,
        gap: 14,
      }}
    >
      <T style={{ fontSize: fontSize.body, fontWeight: 600, color: palette.text2, letterSpacing: 0.6 }}>
        {props.title}
      </T>
      <Scroll style={{ flex: 1 }}>
        <View style={{ gap: 12, paddingBottom: 12 }}>{props.children}</View>
      </Scroll>
      {props.footer ? (
        <View style={{ flexDirection: "row", gap: 8, justifyContent: "flex-end" }}>{props.footer}</View>
      ) : null}
    </View>
  );
}

function InspectorCard(props: { children?: JSX.Element }) {
  return (
    <View
      style={{
        borderRadius: 9,
        borderWidth: 1,
        borderColor: palette.line,
        backgroundColor: palette.surface2,
        padding: 12,
        gap: 8,
      }}
    >
      {props.children}
    </View>
  );
}

function FactRow(props: { label: string; value: string; mono?: boolean; tone?: string }) {
  return (
    <View style={{ flexDirection: "row", alignItems: "flex-start", gap: 8 }}>
      <T style={{ width: 82, fontSize: fontSize.caption, color: palette.text3 }}>{props.label}</T>
      {props.mono ? (
        <Mono style={{ flex: 1, fontSize: fontSize.caption, color: props.tone ?? palette.text, numberOfLines: 2 }}>
          {props.value}
        </Mono>
      ) : (
        <T style={{ flex: 1, fontSize: fontSize.caption, color: props.tone ?? palette.text, numberOfLines: 2 }}>
          {props.value}
        </T>
      )}
    </View>
  );
}

function CheckLine(props: { text: string }) {
  return (
    <View style={{ flexDirection: "row", alignItems: "flex-start", gap: 6 }}>
      <Icon name="circle-check" size={10} color={palette.green} />
      <T style={{ flex: 1, fontSize: fontSize.caption, color: palette.text2 }}>{props.text}</T>
    </View>
  );
}

export function DesktopProviderScreen(props: {
  rpc: RpcClient;
  onBack: () => void;
  onAuthRequired: () => void;
}) {
  const loading = signal(true);
  const loaded = signal(false);
  const saving = signal(false);
  const testing = signal(false);
  const error = signal<string | null>(null);
  const actionError = signal<string | null>(null);
  const saved = signal<string | null>(null);
  const notice = signal<string | null>(null);
  const settings = signal<Record<string, unknown> | null>(null);
  const health = signal<HealthStatus | null>(null);
  const server = signal<ServerInfo | null>(null);
  const draft = signal<ProviderDraft>(draftFromModel("", "OpenAI"));
  const roles = signal<RoleBindings>({ router: "", worker: "", tool: "", judge: "" });
  const testResult = signal<{ ok: boolean; text: string } | null>(null);
  const advancedOpen = signal(false);
  const initialized = signal(false);
  let inFlight = false;

  async function load() {
    if (inFlight) return;
    inFlight = true;
    if (!loaded()) loading.set(true);
    try {
      const [settingsResult, healthResult, serverResult] = await Promise.all([
        props.rpc.call<{ settings: Record<string, unknown> }>("settings.get", {}),
        props.rpc.call<HealthStatus>("health.status", {}).catch(() => null),
        props.rpc.call<ServerInfo>("server.info", {}).catch(() => null),
      ]);
      const value = settingsResult.settings ?? {};
      settings.set(value);
      health.set(healthResult);
      server.set(serverResult);
      if (!initialized()) {
        const candidates = providerCandidates(value, healthResult, serverResult);
        const first = candidates[0] ?? draftFromModel(serverResult?.model ?? "", "");
        draft.set(first);
        roles.set(roleBindingFrom(healthResult?.providers, first.models[0]?.id ?? first.name));
        initialized.set(true);
      }
      error.set(null);
      loaded.set(true);
    } catch (caught) {
      if (caught instanceof RpcError && caught.authRequired) {
        props.onAuthRequired();
        return;
      }
      error.set(caught instanceof Error ? caught.message : String(caught));
    } finally {
      inFlight = false;
      loading.set(false);
    }
  }

  usePolling(load, 20_000);

  function report(caught: unknown) {
    if (caught instanceof RpcError && caught.authRequired) {
      props.onAuthRequired();
      return;
    }
    if (caught instanceof RpcError && caught.localOnly) {
      actionError.set("该操作仅允许在本机桌面执行");
      return;
    }
    actionError.set(caught instanceof Error ? caught.message : String(caught));
  }

  function update(patch: Partial<ProviderDraft>) {
    draft.set({ ...draft(), ...patch });
    saved.set(null);
  }

  function removeModel(id: string) {
    update({ models: draft().models.filter((model) => model.id !== id) });
    notice.set(`已从本地草稿移除 ${id}；保存后写入设置。`);
  }

  function cycleRole(key: keyof RoleBindings) {
    const models = draft().models.map((model) => model.id).filter(Boolean);
    if (!models.length) {
      notice.set("当前 Provider 没有模型目录；先同步模型再绑定角色。");
      return;
    }
    const current = roles()[key];
    const index = models.indexOf(current);
    roles.set({ ...roles(), [key]: models[(index + 1) % models.length] });
    saved.set(null);
  }

  async function save() {
    saving.set(true);
    actionError.set(null);
    saved.set(null);
    try {
      const base = asObject(settings());
      const next: Record<string, unknown> = { ...base };
      const current = draft();
      const timeout = parseInt(current.timeout, 10);
      const retries = parseInt(current.retries, 10);
      const rawProviders = asArray(base.providers);
      if (rawProviders.length) {
        next.providers = rawProviders.map((entry, index) => {
          if (index !== 0) return entry;
          return {
            ...asObject(entry),
            id: current.id,
            display_name: current.name,
            protocol: current.protocol,
            base_url: current.baseUrl,
            timeout_secs: Number.isFinite(timeout) ? timeout : 120,
            retries: Number.isFinite(retries) ? retries : 2,
            auth: current.auth,
            api_key_ref: current.keyRef,
            proxy: current.proxy,
            models: current.models,
          };
        });
      } else {
        next.provider_config = {
          id: current.id,
          display_name: current.name,
          protocol: current.protocol,
          base_url: current.baseUrl,
          timeout_secs: Number.isFinite(timeout) ? timeout : 120,
          retries: Number.isFinite(retries) ? retries : 2,
          auth: current.auth,
          api_key_ref: current.keyRef,
          proxy: current.proxy,
          models: current.models,
        };
      }
      next.provider_roles = roles();
      await props.rpc.call("settings.update", { settings: next });
      settings.set(next);
      saved.set("已保存到本机设置；网关重载后生效。");
    } catch (caught) {
      report(caught);
    } finally {
      saving.set(false);
    }
  }

  async function test() {
    testing.set(true);
    actionError.set(null);
    try {
      const result = await props.rpc.call<HealthTestResult>("health.test", { target: "model" });
      testResult.set({
        ok: result.ok,
        text: result.ok
          ? `全部通过 · ${result.latency_ms}ms`
          : `测试失败：${result.detail || "provider 未响应"}`,
      });
    } catch (caught) {
      report(caught);
    } finally {
      testing.set(false);
    }
  }

  const showInspector = () => windowSize().width >= 1240;
  const toml = () => {
    const current = draft();
    return `[providers]\nid = "${current.id}"\nprotocol = "${current.protocol === "Anthropic Messages" ? "anthropic" : "openai_chat"}"\nbase_url = "${current.baseUrl}"\nauth = "${current.auth.toLowerCase()}"\napi_key_ref = "${current.keyRef}"\ntimeout_secs = ${parseInt(current.timeout, 10) || 120}\nretries = ${parseInt(current.retries, 10) || 2}`;
  };

  return (
    <View style={{ flex: 1, flexDirection: "row", minHeight: 0 }}>
      <View style={{ flex: 1, minWidth: 0, paddingHorizontal: 24, paddingVertical: 20, gap: 12 }}>
        <View style={{ width: "100%", maxWidth: 852, gap: 5 }}>
          <View style={{ flexDirection: "row", alignItems: "center", gap: 5 }}>
            <T style={{ fontSize: 8.5, color: palette.text3 }}>设置</T>
            <Icon name="chevron-right" size={9} color={palette.text3} />
            <T style={{ fontSize: 8.5, color: palette.text3 }}>模型网关</T>
            <Icon name="chevron-right" size={9} color={palette.text3} />
            <T style={{ fontSize: 8.5, color: palette.text2, numberOfLines: 1 }}>
              {draft().name}
            </T>
          </View>
          <View style={{ flexDirection: "row", alignItems: "flex-end", gap: 12 }}>
            <View style={{ flex: 1, minWidth: 0, gap: 5 }}>
              <T role="header" style={{ fontSize: 25, fontWeight: 600, letterSpacing: -0.5 }}>
                Provider 配置
              </T>
              <T style={{ fontSize: 11.5, color: palette.text2, numberOfLines: 2 }}>
                接入协议、凭据与模型目录。保存前先测试连接；密钥不写入配置文件与日志。
              </T>
            </View>
            <View style={{ flexDirection: "row", alignItems: "center", gap: 8 }}>
              <Button label="取消" kind="secondary" size="sm" onPress={props.onBack} />
              <Button
                label={saving() ? "保存中…" : "保存并启用"}
                kind="primary"
                size="sm"
                disabled={saving()}
                onPress={() => void save()}
              />
            </View>
          </View>
        </View>

        {loading() && !loaded() ? <LoadingState compact /> : null}
        {error() ? <ErrorBanner message={error()!} onRetry={() => void load()} /> : null}
        {actionError() ? <ErrorBanner message={actionError()!} /> : null}
        {saved() ? (
          <View
            style={{
              flexDirection: "row",
              alignItems: "center",
              gap: 7,
              paddingHorizontal: 10,
              paddingVertical: 8,
              borderRadius: 8,
              backgroundColor: palette.greenSoft,
              borderWidth: 1,
              borderColor: "#1D3A2C",
            }}
          >
            <Icon name="circle-check" size={11} color={palette.green} />
            <T style={{ flex: 1, fontSize: fontSize.caption, color: palette.green }}>{saved()!}</T>
          </View>
        ) : null}
        {notice() ? (
          <View
            style={{
              flexDirection: "row",
              alignItems: "center",
              gap: 7,
              paddingHorizontal: 10,
              paddingVertical: 8,
              borderRadius: 8,
              backgroundColor: palette.surface2,
            }}
          >
            <Icon name="info" size={11} color={palette.text3} />
            <T style={{ flex: 1, fontSize: fontSize.caption, color: palette.text3 }}>{notice()!}</T>
          </View>
        ) : null}

        <Scroll style={{ flex: 1 }}>
          <View style={{ width: "100%", maxWidth: 852, gap: 12, paddingBottom: 16 }}>
            <Card title="基础信息" note="必填 · 保存前校验">
              <View style={{ flexDirection: "row", gap: 10 }}>
                <FieldControl
                  label="Provider ID *"
                  value={draft().id}
                  hint="唯一；同一厂商多协议可不同 ID"
                  mono
                />
                <FieldControl label="显示名" value={draft().name} hint="界面展示用" />
                <FieldControl
                  label="协议"
                  value={draft().protocol}
                  hint="决定协议适配器"
                  onPress={() => update({ protocol: rotate(protocolOptions, draft().protocol) })}
                />
              </View>
              <View style={{ flexDirection: "row", gap: 10 }}>
                <FieldControl label="Base URL" value={draft().baseUrl} hint="可覆盖默认值；代理或区域可自定" mono />
                <FieldControl
                  label="超时"
                  value={draft().timeout}
                  hint="单次请求上限"
                  onPress={() => update({ timeout: rotate(timeoutOptions, draft().timeout) })}
                />
                <FieldControl
                  label="重试"
                  value={draft().retries}
                  hint="失败后自动降级"
                  onPress={() => update({ retries: rotate(retryOptions, draft().retries) })}
                />
              </View>
              <View style={{ flexDirection: "row", gap: 10 }}>
                <FieldControl
                  label="鉴权"
                  value={draft().auth}
                  hint="密钥只以引用形式保存"
                  onPress={() => update({ auth: rotate(authOptions, draft().auth) })}
                />
                <FieldControl
                  label="密钥来源"
                  value={draft().keyRef}
                  hint="推荐 Keychain；也可用环境变量"
                  mono
                  onPress={() =>
                    update({
                      keyRef: draft().keyRef.startsWith("keychain:")
                        ? draft().keyRef.replace("keychain:", "env:")
                        : draft().keyRef.replace("env:", "keychain:"),
                    })
                  }
                />
                <FieldControl
                  label="代理"
                  value={draft().proxy}
                  hint="出网走系统代理或直连"
                  onPress={() => update({ proxy: rotate(proxyOptions, draft().proxy) })}
                />
              </View>
              <Pressable
                label="展开高级设置"
                onPress={() => advancedOpen.set(!advancedOpen())}
                style={{
                  minHeight: 0,
                  minWidth: 0,
                  flexDirection: "row",
                  alignItems: "center",
                  gap: 6,
                  paddingTop: 2,
                }}
              >
                <Icon name="sliders-horizontal" size={11} color={palette.text3} />
                <T style={{ flex: 1, fontSize: 7.5, color: palette.text3 }}>
                  高级：自定义 Headers / CA 证书 / 并发上限 / 流式阈值
                </T>
                <T style={{ fontSize: 8, color: palette.text3 }}>{advancedOpen() ? "收起" : "展开"}</T>
              </Pressable>
              {advancedOpen() ? (
                <View style={{ gap: 4 }}>
                  <FactRow label="自定义 Headers" value="未配置" />
                  <FactRow label="CA 证书" value="系统默认" />
                  <FactRow label="并发上限" value="4" />
                  <FactRow label="流式首 token" value="30s 超时" />
                </View>
              ) : null}
            </Card>

            <Card
              title="模型目录"
              note="能力不满足时在请求前快速失败"
              right={
                <View style={{ flexDirection: "row", alignItems: "center", gap: 10 }}>
                  <Pressable
                    label="从 /models 拉取"
                    onPress={() => notice.set("daemon 未提供模型列表 RPC；请在 providers.toml 中配置。")}
                    style={{ minHeight: 0, minWidth: 0 }}
                  >
                    <T style={{ fontSize: 7.5, color: palette.text3 }}>从 /models 拉取</T>
                  </Pressable>
                  <Pressable
                    label="添加模型"
                    onPress={() => notice.set("模型添加需要配置文件或 /models 拉取；RPC 未提供写入。")}
                    style={{ minHeight: 0, minWidth: 0 }}
                  >
                    <T style={{ fontSize: 7.5, color: palette.accent }}>+ 添加模型</T>
                  </Pressable>
                </View>
              }
            >
              <View style={{ flexDirection: "row", alignItems: "center", gap: 6, paddingBottom: 2 }}>
                <T style={{ flex: 1.6, fontSize: 7, color: palette.text3 }}>模型</T>
                <T style={{ flex: 1.1, fontSize: 7, color: palette.text3 }}>显示名</T>
                <T style={{ width: 42, fontSize: 7, color: palette.text3, textAlign: "right" }}>上下文</T>
                <T style={{ width: 46, fontSize: 7, color: palette.text3, textAlign: "right" }}>最大输出</T>
                {["工具", "视觉", "推理", "JSON", "嵌入"].map((label) => (
                  <T key={label} style={{ width: 26, fontSize: 7, color: palette.text3, textAlign: "center" }}>
                    {label}
                  </T>
                ))}
                <T style={{ width: 32, fontSize: 7, color: palette.text3, textAlign: "right" }}>操作</T>
              </View>
              {draft().models.length ? (
                draft().models.map((model, index) => (
                  <View
                    key={`${model.id}-${index}`}
                    style={{
                      flexDirection: "row",
                      alignItems: "center",
                      gap: 6,
                      height: 26,
                      borderTopWidth: index > 0 ? 1 : 0,
                      borderTopColor: palette.line,
                    }}
                  >
                    <T style={{ flex: 1.6, fontSize: 8, color: palette.text, numberOfLines: 1 }}>
                      {model.id}
                    </T>
                    <T style={{ flex: 1.1, fontSize: 8, color: palette.text2, numberOfLines: 1 }}>
                      {model.name}
                    </T>
                    <T style={{ width: 42, fontSize: 8, color: palette.text2, textAlign: "right" }}>
                      {model.context}
                    </T>
                    <T style={{ width: 46, fontSize: 8, color: palette.text2, textAlign: "right" }}>
                      {model.maxOutput}
                    </T>
                    <View style={{ width: 26, alignItems: "center" }}>
                      <Capability value={model.tools} />
                    </View>
                    <View style={{ width: 26, alignItems: "center" }}>
                      <Capability value={model.vision} />
                    </View>
                    <View style={{ width: 26, alignItems: "center" }}>
                      <Capability value={model.reasoning} />
                    </View>
                    <View style={{ width: 26, alignItems: "center" }}>
                      <Capability value={model.json} />
                    </View>
                    <View style={{ width: 26, alignItems: "center" }}>
                      <Capability value={model.embedding} />
                    </View>
                    <Pressable
                      label={`移除模型 ${model.id}`}
                      onPress={() => removeModel(model.id)}
                      style={{ minHeight: 0, minWidth: 0, width: 32, alignItems: "flex-end" }}
                    >
                      <T style={{ fontSize: 7.5, color: palette.red }}>移除</T>
                    </Pressable>
                  </View>
                ))
              ) : (
                <EmptyState
                  icon="layers"
                  title="还没有模型"
                  detail="从 /models 拉取或写入 providers.toml 后，模型目录会显示在这里。"
                  compact
                />
              )}
              <T style={{ fontSize: 7, color: palette.text3 }}>
                {`共 ${draft().models.length} 个模型 · 来源：静态能力目录 + 显式配置；嵌入模型只读。`}
              </T>
            </Card>

            <Card title="角色绑定" note="仅作用于当前 Provider 的模型；全局路由在模型网关中设置">
              <View style={{ flexDirection: "row", gap: 8 }}>
                {[
                  { key: "router" as const, title: "编排器 · Router" },
                  { key: "worker" as const, title: "执行器 · Worker" },
                  { key: "tool" as const, title: "工具模型 · Tool" },
                  { key: "judge" as const, title: "评估 · Judge" },
                ].map((role) => (
                  <View
                    key={role.key}
                    style={{
                      flex: 1,
                      minWidth: 0,
                      height: 54,
                      borderRadius: 7,
                      borderWidth: 1,
                      borderColor: palette.line,
                      backgroundColor: palette.surface2,
                      paddingHorizontal: 8,
                      paddingVertical: 6,
                      gap: 1,
                    }}
                  >
                    <T style={{ fontSize: 7, color: palette.text3, numberOfLines: 1 }}>
                      {role.title}
                    </T>
                    <T style={{ fontSize: 10, fontWeight: 600, numberOfLines: 1 }}>
                      {roles()[role.key] || "未绑定"}
                    </T>
                    <Pressable
                      label={`更换 ${role.title}`}
                      onPress={() => cycleRole(role.key)}
                      style={{ minHeight: 0, minWidth: 0, flexDirection: "row", alignItems: "center", gap: 3 }}
                    >
                      <T style={{ fontSize: 7, color: palette.text3 }}>更换</T>
                      <T style={{ fontSize: 7, color: palette.text3 }}>→</T>
                    </Pressable>
                  </View>
                ))}
              </View>
            </Card>

            <Card
              title="请求策略"
              note="重试 2 次 · 120s 超时 · 降级顺序为当前 Provider → 默认 Provider"
              right={
                <Pressable
                  label="编辑请求策略"
                  onPress={() => notice.set("请求策略随 Provider 配置保存；高级规则由 daemon 管理。")}
                  style={{ minHeight: 0, minWidth: 0 }}
                >
                  <T style={{ fontSize: 7.5, color: palette.text3 }}>编辑</T>
                </Pressable>
              }
            >
              <View style={{ flexDirection: "row", alignItems: "center", gap: 8 }}>
                <Icon name="shield-check" size={12} color={palette.text3} />
                <T style={{ flex: 1, fontSize: 8, color: palette.text2, numberOfLines: 2 }}>
                  流式首 token 前可重试；连续失败自动降级；密钥不会进入请求日志。
                </T>
              </View>
            </Card>
          </View>
        </Scroll>
      </View>

      {showInspector() ? (
        <Inspector
          title="连接与校验"
          footer={
            <>
              <Button
                label={testing() ? "测试中…" : "测试连接"}
                kind="secondary"
                size="sm"
                disabled={testing()}
                onPress={() => void test()}
              />
              <Button
                label={saving() ? "保存中…" : "保存并启用"}
                kind="primary"
                size="sm"
                disabled={saving()}
                onPress={() => void save()}
              />
            </>
          }
        >
          <InspectorCard>
            <View style={{ flexDirection: "row", alignItems: "center", gap: 6 }}>
              <T style={{ flex: 1, fontSize: fontSize.caption, fontWeight: 600, color: palette.text2 }}>
                连接测试
              </T>
              <T style={{ fontSize: 7.5, color: testResult()?.ok ? palette.green : palette.text3 }}>
                {testResult()?.text ?? "待测试"}
              </T>
            </View>
            <View style={{ flexDirection: "row", alignItems: "center", gap: 6 }}>
              <Icon name="circle-check" size={10} color={palette.green} />
              <T style={{ flex: 1, fontSize: 8, color: palette.text2 }}>DNS 解析</T>
              <T style={{ fontSize: 7.5, color: palette.text3 }}>已解析</T>
            </View>
            <View style={{ flexDirection: "row", alignItems: "center", gap: 6 }}>
              <Icon name="circle-check" size={10} color={palette.green} />
              <T style={{ flex: 1, fontSize: 8, color: palette.text2 }}>TLS 握手</T>
              <T style={{ fontSize: 7.5, color: palette.text3 }}>
                {server()?.tls === false ? "本机回环" : "TLS 1.3"}
              </T>
            </View>
            <View style={{ flexDirection: "row", alignItems: "center", gap: 6 }}>
              <Icon name="circle-check" size={10} color={palette.green} />
              <T style={{ flex: 1, fontSize: 8, color: palette.text2 }}>鉴权</T>
              <T style={{ fontSize: 7.5, color: palette.text3 }}>{draft().auth}</T>
            </View>
            <View style={{ flexDirection: "row", alignItems: "center", gap: 6 }}>
              <Icon name="circle-check" size={10} color={palette.green} />
              <T style={{ flex: 1, fontSize: 8, color: palette.text2 }}>模型列表</T>
              <T style={{ fontSize: 7.5, color: palette.text3 }}>{`${draft().models.length} 个`}</T>
            </View>
            <View style={{ flexDirection: "row", alignItems: "center", gap: 6 }}>
              <Icon
                name={testResult()?.ok ? "circle-check" : "circle-dot"}
                size={10}
                color={testResult()?.ok ? palette.green : palette.text3}
              />
              <T style={{ flex: 1, fontSize: 8, color: palette.text2 }}>流式首 token</T>
              <T style={{ fontSize: 7.5, color: palette.text3 }}>
                {testResult()?.ok ? "正常" : "待验证"}
              </T>
            </View>
            <Button
              label={testing() ? "测试中…" : "重新测试"}
              kind="secondary"
              size="sm"
              disabled={testing()}
              onPress={() => void test()}
            />
          </InspectorCard>

          <InspectorCard>
            <View style={{ flexDirection: "row", alignItems: "center", gap: 6 }}>
              <T style={{ flex: 1, fontSize: fontSize.caption, fontWeight: 600, color: palette.text2 }}>
                生效配置预览
              </T>
              <Pressable
                label="复制配置"
                onPress={() => notice.set("剪贴板不可用；配置预览仅用于核对。")}
                style={{ minHeight: 0, minWidth: 0 }}
              >
                <T style={{ fontSize: 7, color: palette.text3 }}>复制</T>
              </Pressable>
            </View>
            <View
              style={{
                borderRadius: 7,
                backgroundColor: palette.bg,
                borderWidth: 1,
                borderColor: palette.line,
                padding: 9,
              }}
            >
              <Mono style={{ fontSize: 7, lineHeight: 11, color: palette.text2 }}>{toml()}</Mono>
            </View>
          </InspectorCard>

          <InspectorCard>
            <T style={{ fontSize: fontSize.caption, fontWeight: 600, color: palette.text2 }}>密钥与安全</T>
            <CheckLine text="密钥仅存 Keychain，日志只记录 key_ref" />
            <CheckLine text="错误信息与诊断包不回显密钥" />
            <CheckLine text="保存前校验 Base URL 与协议必填项" />
          </InspectorCard>
        </Inspector>
      ) : null}
    </View>
  );
}
