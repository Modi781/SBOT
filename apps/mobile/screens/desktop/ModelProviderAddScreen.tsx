// 添加 Provider：供应商目录 + 自定义端点。
//
// 预设只负责预填协议、Base URL 与默认模型；真正的 Provider ID、密钥和模型
// 仍由用户确认，保存后由 daemon 校验并热替换网关。

import { Scroll, View, signal, type JSX } from "nsh";
import { Input } from "nsh/base";
import { Icon } from "../../components/icons";
import {
  Badge,
  Button,
  EmptyState,
  ErrorBanner,
  Mono,
  Pressable,
  T,
  Toggle,
} from "../../components/design";
import { RpcClient, RpcError } from "../../lib/rpc";
import {
  AUTH_OPTIONS,
  PROTOCOL_OPTIONS,
  PROVIDER_PRESETS,
  inferModelSpec,
  type ModelGatewayView,
  type ModelSpec,
  type ProviderPreset,
} from "../../lib/modelGateway";
import { fontSize, palette, radius } from "../../theme";
import { Card, FormField, Notice, TextInput } from "./ModelGatewayParts";

const NEW_PROVIDER: ProviderPreset = {
  id: "",
  name: "",
  description: "完全自定义的 API 端点",
  protocol: "openai_chat",
  base_url: "",
  auth: "bearer",
  models: [],
};

export function ModelProviderAddScreen(props: {
  rpc: RpcClient;
  view: ModelGatewayView | null;
  onCancel: () => void;
  onAuthRequired: () => void;
  onSaved: (next: ModelGatewayView, providerId: string) => void;
}) {
  const selected = signal<ProviderPreset | null>(null);
  const search = signal("");
  const providerId = signal("");
  const displayName = signal("");
  const protocol = signal("openai_chat");
  const baseUrl = signal("");
  const auth = signal("bearer");
  const apiKey = signal("");
  const apiKeyEnv = signal("");
  const enabled = signal(true);
  const models = signal<ModelSpec[]>([]);
  const modelInput = signal("");
  const saving = signal(false);
  const error = signal<string | null>(null);
  const notice = signal<string | null>(null);

  function report(caught: unknown) {
    if (caught instanceof RpcError && caught.authRequired) {
      props.onAuthRequired();
      return;
    }
    if (caught instanceof RpcError && caught.localOnly) {
      error.set("该操作只允许在本机桌面执行");
      return;
    }
    error.set(caught instanceof Error ? caught.message : String(caught));
  }

  function uniqueId(base: string): string {
    const existing = new Set((props.view?.providers ?? []).map((provider) => provider.id));
    if (!existing.has(base)) return base;
    for (let index = 2; index < 100; index += 1) {
      const candidate = `${base}-${index}`;
      if (!existing.has(candidate)) return candidate;
    }
    return `${base}-${Date.now()}`;
  }

  function choose(preset: ProviderPreset) {
    selected.set(preset);
    providerId.set(preset.id ? uniqueId(preset.id) : "");
    displayName.set(preset.name);
    protocol.set(preset.protocol);
    baseUrl.set(preset.base_url);
    auth.set(preset.auth);
    apiKeyEnv.set(preset.api_key_env ?? "");
    models.set(preset.models.map((id) => inferModelSpec(id, preset.id)));
    error.set(null);
    notice.set(null);
  }

  function addModel() {
    const id = modelInput().trim();
    if (!id) return;
    if (models().some((model) => model.id === id)) {
      notice.set(`${id} 已在目录中`);
      return;
    }
    models.set([...models(), inferModelSpec(id, selected()?.id)]);
    modelInput.set("");
  }

  function removeModel(id: string) {
    models.set(models().filter((model) => model.id !== id));
  }

  async function save() {
    if (saving()) return;
    const id = providerId().trim();
    const name = displayName().trim();
    const url = baseUrl().trim();
    if (!id) {
      error.set("请填写 Provider ID");
      return;
    }
    if (!name) {
      error.set("请填写显示名");
      return;
    }
    if (!url) {
      error.set("请填写 Base URL");
      return;
    }
    if (enabled() && auth() !== "none" && !apiKey().trim() && !apiKeyEnv().trim()) {
      error.set("启用前请填写 API Key，或关闭启用后再保存");
      return;
    }
    if (enabled() && models().length === 0) {
      error.set("启用前请至少添加一个模型");
      return;
    }
    saving.set(true);
    error.set(null);
    try {
      const next = await props.rpc.call<ModelGatewayView>("model.provider.save", {
        provider: {
          id,
          display_name: name,
          template_id: selected()?.id || null,
          protocol: protocol(),
          base_url: url,
          auth: auth(),
          api_key_env: apiKeyEnv().trim() || null,
          enabled: enabled(),
          timeout_secs: 120,
          headers: {},
          session_header: selected()?.session_header ?? null,
          user_agent: selected()?.user_agent ?? null,
          models: models(),
        },
        api_key: apiKey().trim() || null,
        clear_api_key: false,
      });
      props.onSaved(next, id);
    } catch (caught) {
      report(caught);
    } finally {
      saving.set(false);
    }
  }

  function renderCatalog(): JSX.Element {
    const query = search().trim().toLowerCase();
    const rows = PROVIDER_PRESETS.filter(
      (preset) =>
        !query ||
        preset.name.toLowerCase().includes(query) ||
        preset.id.includes(query) ||
        preset.description.toLowerCase().includes(query),
    );
    return (
      <View style={{ flex: 1, minHeight: 0, flexDirection: "row" }}>
        <View style={{ flex: 1, minWidth: 0, paddingHorizontal: 24, paddingVertical: 20, gap: 12 }}>
          <View style={{ width: "100%", maxWidth: 852, gap: 5 }}>
            <View style={{ flexDirection: "row", alignItems: "center", gap: 5 }}>
              <Pressable label="返回模型网关" onPress={props.onCancel} style={{ minHeight: 0, minWidth: 0 }}>
                <T style={{ fontSize: 8.5, color: palette.text3 }}>模型网关</T>
              </Pressable>
              <Icon name="chevron-right" size={9} color={palette.text3} />
              <T style={{ fontSize: 8.5, color: palette.text3 }}>添加供应商</T>
            </View>
            <View style={{ flexDirection: "row", alignItems: "flex-end", gap: 12 }}>
              <View style={{ flex: 1, minWidth: 0, gap: 4 }}>
                <T role="header" style={{ fontSize: 25, fontWeight: 600, letterSpacing: -0.5 }}>
                  添加供应商
                </T>
                <T style={{ fontSize: 11.5, color: palette.text2, numberOfLines: 2 }}>
                  选择内置目录快速接入，或配置一个完全自定义的 OpenAI 兼容端点。
                </T>
              </View>
              <Button label="取消" kind="secondary" size="sm" onPress={props.onCancel} />
            </View>
            <View
              style={{
                flexDirection: "row",
                alignItems: "center",
                gap: 7,
                height: 32,
                paddingHorizontal: 9,
                borderRadius: radius.sm,
                borderWidth: 1,
                borderColor: palette.line,
                backgroundColor: palette.surface2,
              }}
            >
              <Icon name="search" size={12} color={palette.text3} />
              <Input
                testID="provider-catalog-search"
                value={search()}
                onChange={(event) => search.set(event.value.slice(0, 80))}
                placeholder="搜索供应商"
                maxLength={80}
                accessibilityLabel="搜索供应商"
                style={{
                  flex: 1,
                  minHeight: 0,
                  backgroundColor: "transparent",
                  borderWidth: 0,
                  color: palette.text,
                  fontSize: 9,
                  paddingHorizontal: 0,
                  placeholderColor: palette.text3,
                  caretColor: palette.accent,
                }}
              />
            </View>
          </View>
          <Scroll style={{ flex: 1 }}>
            <View style={{ width: "100%", maxWidth: 852, gap: 12, paddingBottom: 20 }}>
              <View style={{ flexDirection: "row", flexWrap: "wrap", gap: 8 }}>
                <Pressable
                  label="自定义端点"
                  onPress={() => choose(NEW_PROVIDER)}
                  style={{
                    width: 276,
                    minHeight: 0,
                    height: 78,
                    padding: 10,
                    gap: 4,
                    borderRadius: 9,
                    borderWidth: 1,
                    borderColor: palette.lineStrong,
                    backgroundColor: palette.surface,
                  }}
                >
                  <View style={{ flexDirection: "row", alignItems: "center", gap: 6 }}>
                    <Icon name="sliders-horizontal" size={12} color={palette.accent} />
                    <T style={{ flex: 1, fontSize: 10, fontWeight: 600 }}>自定义端点</T>
                    <Badge label="自定义" />
                  </View>
                  <T style={{ fontSize: 8, color: palette.text3 }}>
                    配置协议、Base URL、密钥与模型 ID。
                  </T>
                </Pressable>
                {rows.map((preset) => (
                  <Pressable
                    testID={`model-preset-${preset.id}`}
                    label={`选择 ${preset.name}`}
                    onPress={() => choose(preset)}
                    style={{
                      width: 276,
                      minHeight: 0,
                      height: 78,
                      padding: 10,
                      gap: 4,
                      borderRadius: 9,
                      borderWidth: 1,
                      borderColor: palette.line,
                      backgroundColor: palette.surface,
                    }}
                  >
                    <View style={{ flexDirection: "row", alignItems: "center", gap: 6 }}>
                      <Icon name="server" size={12} color={palette.text2} />
                      <T style={{ flex: 1, fontSize: 10, fontWeight: 600, numberOfLines: 1 }}>
                        {preset.name}
                      </T>
                      <Badge label={protocolShort(preset.protocol)} />
                    </View>
                    <T style={{ fontSize: 8, color: palette.text3, numberOfLines: 2 }}>
                      {preset.description}
                    </T>
                  </Pressable>
                ))}
              </View>
              {rows.length === 0 ? (
                <EmptyState
                  icon="search"
                  title="没有匹配的供应商"
                  detail="换一个关键词，或直接创建一个自定义端点。"
                  compact
                />
              ) : null}
            </View>
          </Scroll>
        </View>
      </View>
    );
  }

  function renderForm(preset: ProviderPreset): JSX.Element {
    return (
      <View style={{ flex: 1, minHeight: 0, flexDirection: "row" }}>
      <View style={{ flex: 1, minWidth: 0, paddingHorizontal: 24, paddingVertical: 20, gap: 12 }}>
        <View style={{ width: "100%", maxWidth: 852, gap: 5 }}>
          <View style={{ flexDirection: "row", alignItems: "center", gap: 5 }}>
            <Pressable
              label="返回供应商目录"
              onPress={() => selected.set(null)}
              style={{ minHeight: 0, minWidth: 0 }}
            >
              <T style={{ fontSize: 8.5, color: palette.text3 }}>添加供应商</T>
            </Pressable>
            <Icon name="chevron-right" size={9} color={palette.text3} />
            <T style={{ fontSize: 8.5, color: palette.text2 }}>{preset.id ? preset.name : "自定义端点"}</T>
          </View>
          <View style={{ flexDirection: "row", alignItems: "flex-end", gap: 12 }}>
            <View style={{ flex: 1, minWidth: 0, gap: 4 }}>
              <T role="header" style={{ fontSize: 25, fontWeight: 600, letterSpacing: -0.5 }}>
                {preset.id ? preset.name : "自定义端点"}
              </T>
              <T style={{ fontSize: 11.5, color: palette.text2, numberOfLines: 2 }}>
                {preset.description}
              </T>
            </View>
            <View style={{ flexDirection: "row", alignItems: "center", gap: 8 }}>
              <Toggle
                value={enabled()}
                onChange={enabled.set}
                label="保存后启用"
              />
              <Button label="取消" kind="secondary" size="sm" onPress={props.onCancel} />
              <Button
                testID="model-provider-create"
                label={saving() ? "保存中…" : "保存并启用"}
                kind="primary"
                size="sm"
                disabled={saving()}
                onPress={() => void save()}
              />
            </View>
          </View>
        </View>

        {error() ? <ErrorBanner message={error()!} /> : null}
        {notice() ? <Notice text={notice()!} /> : null}

        <Scroll style={{ flex: 1 }}>
          <View style={{ width: "100%", maxWidth: 852, gap: 12, paddingBottom: 20 }}>
            <Card title="基础信息" note="Provider ID 创建后建议保持不变">
              <View style={{ flexDirection: "row", gap: 8 }}>
                <FormField label="Provider ID *" flex={1}>
                  <TextInput
                    testID="model-provider-new-id"
                    value={providerId()}
                    onChange={providerId.set}
                    label="Provider ID"
                    placeholder="例如 opencode-go"
                    mono
                  />
                </FormField>
                <FormField label="显示名 *" flex={1.2}>
                  <TextInput
                    testID="model-provider-new-name"
                    value={displayName()}
                    onChange={displayName.set}
                    label="显示名"
                    placeholder="例如 OpenCode Go"
                  />
                </FormField>
              </View>
              <View style={{ flexDirection: "row", gap: 6 }}>
                {PROTOCOL_OPTIONS.map((option) => (
                  <Pressable
                    label={option.label}
                    onPress={() => protocol.set(option.id)}
                    style={{
                      minHeight: 0,
                      minWidth: 0,
                      flex: 1,
                      height: 28,
                      alignItems: "center",
                      justifyContent: "center",
                      borderRadius: radius.sm,
                      borderWidth: 1,
                      borderColor: protocol() === option.id ? palette.lineStrong : palette.line,
                      backgroundColor: protocol() === option.id ? palette.surface3 : "transparent",
                    }}
                  >
                    <T style={{ fontSize: 8, color: palette.text2 }}>{option.short}</T>
                  </Pressable>
                ))}
              </View>
              <FormField label="Base URL *" hint="不要包含 /chat/completions 等具体路径">
                <TextInput
                  value={baseUrl()}
                  onChange={baseUrl.set}
                  label="Base URL"
                  placeholder="https://api.example.com/v1"
                  mono
                />
              </FormField>
            </Card>

            <Card title="凭据" note="密钥只保存在本机；接口不回显">
              <View style={{ flexDirection: "row", gap: 8 }}>
                <FormField label="API Key" flex={1.4}>
                  <TextInput
                    testID="model-provider-new-key"
                    value={apiKey()}
                    onChange={apiKey.set}
                    label="API Key"
                    placeholder={auth() === "none" ? "该 Provider 无需密钥" : "输入 API Key"}
                  />
                </FormField>
                <FormField label="环境变量（可选）" flex={1}>
                  <TextInput
                    value={apiKeyEnv()}
                    onChange={apiKeyEnv.set}
                    label="API Key 环境变量"
                    placeholder="OPENCODE_API_KEY"
                    mono
                  />
                </FormField>
              </View>
              <View style={{ flexDirection: "row", gap: 6, alignItems: "center" }}>
                <T style={{ fontSize: 7.5, color: palette.text3 }}>鉴权</T>
                {AUTH_OPTIONS.map((option) => (
                  <Pressable
                    label={`鉴权 ${option.label}`}
                    onPress={() => auth.set(option.id)}
                    style={{
                      minHeight: 0,
                      minWidth: 0,
                      height: 24,
                      paddingHorizontal: 8,
                      alignItems: "center",
                      justifyContent: "center",
                      borderRadius: radius.sm,
                      borderWidth: 1,
                      borderColor: auth() === option.id ? palette.lineStrong : palette.line,
                      backgroundColor: auth() === option.id ? palette.surface3 : "transparent",
                    }}
                  >
                    <T style={{ fontSize: 7.5, color: palette.text2 }}>{option.label}</T>
                  </Pressable>
                ))}
              </View>
            </Card>

            <Card
              title={`模型 (${models().length})`}
              note="保存后仍可在详情页从 /models 拉取"
              right={
                <Button label="从 /models 拉取" kind="quiet" size="sm" onPress={() => {
                  notice.set("请先保存 Provider，再在详情页从 /models 拉取。");
                }} />
              }
            >
              <View style={{ flexDirection: "row", gap: 8, alignItems: "flex-end" }}>
                <FormField label="模型 ID" flex={1} hint="手动添加；保存后可拉取完整目录">
                  <View style={{ flexDirection: "row", gap: 6 }}>
                    <TextInput
                      value={modelInput()}
                      onChange={modelInput.set}
                      label="模型 ID"
                      placeholder="例如 deepseek-v4.1-flash"
                      mono
                    />
                    <Button label="添加" kind="secondary" size="sm" onPress={addModel} />
                  </View>
                </FormField>
              </View>
              {models().length ? (
                models().map((model, index) => (
                  <View
                    style={{
                      flexDirection: "row",
                      alignItems: "center",
                      gap: 8,
                      minHeight: 28,
                      borderTopWidth: index > 0 ? 1 : 0,
                      borderTopColor: palette.line,
                    }}
                  >
                    <Icon name="cpu" size={11} color={palette.text3} />
                    <View style={{ flex: 1, minWidth: 0, gap: 1 }}>
                      <T style={{ fontSize: 8.5, numberOfLines: 1 }}>{model.id}</T>
                      <Mono style={{ fontSize: 7, color: palette.text3 }}>
                        {`${model.context_window} / ${model.max_output_tokens}`}
                      </Mono>
                    </View>
                    <T style={{ fontSize: 7.5, color: palette.text3 }}>
                      {capabilitySummary(model)}
                    </T>
                    <Pressable
                      label={`移除 ${model.id}`}
                      onPress={() => removeModel(model.id)}
                      style={{ minHeight: 0, minWidth: 0 }}
                    >
                      <T style={{ fontSize: 7.5, color: palette.red }}>移除</T>
                    </Pressable>
                  </View>
                ))
              ) : (
                <EmptyState
                  icon="layers"
                  title="还没有模型"
                  detail="至少添加一个模型后才能启用；也可以先保存为停用状态。"
                  compact
                />
              )}
            </Card>
          </View>
        </Scroll>
      </View>
    </View>
    );
  }

  return (
    <View testID="model-provider-add-screen" style={{ flex: 1, minHeight: 0 }}>
      {selected() ? renderForm(selected()!) : renderCatalog()}
    </View>
  );
}

function protocolShort(protocol: string): string {
  return PROTOCOL_OPTIONS.find((option) => option.id === protocol)?.short ?? protocol;
}

function capabilitySummary(model: ModelSpec): string {
  const caps = [
    model.capabilities.tool_calls ? "工具" : null,
    model.capabilities.vision ? "视觉" : null,
    model.capabilities.reasoning ? "推理" : null,
    model.capabilities.json_mode ? "JSON" : null,
  ].filter(Boolean);
  return caps.length ? caps.join(" · ") : "文本";
}
