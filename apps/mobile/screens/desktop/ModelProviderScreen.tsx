// Provider 详情：连接、模型目录、测试与角色占用。
//
// 所有编辑先落在本地 draft，点“保存并生效”才调用 model.provider.save；
// 保存返回完整网关视图，父页面直接替换快照。

import { Scroll, View, signal, type JSX } from "nsh";
import { Icon } from "../../components/icons";
import {
  Badge,
  Button,
  EmptyState,
  ErrorBanner,
  LoadingState,
  Mono,
  Pressable,
  T,
  Toggle,
} from "../../components/design";
import { RpcClient, RpcError } from "../../lib/rpc";
import {
  AUTH_OPTIONS,
  PROTOCOL_OPTIONS,
  REASONING_LEVEL_OPTIONS,
  cloneReasoning,
  formatTokens,
  inferModelSpec,
  keySourceLabel,
  protocolLongLabel,
  providerLabel,
  reasoningLevelLabel,
  reasoningSourceLabel,
  splitModelRef,
  toProviderInput,
  type ModelGatewayView,
  type ModelProvider,
  type ModelSpec,
  type ModelTestResult,
  type ReasoningLevel,
  type ReasoningSpec,
  type RemoteModel,
} from "../../lib/modelGateway";
import { fontSize, palette, radius } from "../../theme";
import {
  CapabilityMark,
  CapabilityToggles,
  Card,
  ConfirmButtons,
  FormField,
  Notice,
  NumberInput,
  ScrollList,
  TextInput,
} from "./ModelGatewayParts";

export function ModelProviderScreen(props: {
  rpc: RpcClient;
  provider: ModelProvider;
  view: ModelGatewayView | null;
  onBack: () => void;
  onAuthRequired: () => void;
  onChanged: (next: ModelGatewayView, message?: string) => void;
  onDeleted: (next: ModelGatewayView) => void;
}) {
  const draft = signal<ModelProvider>(cloneProvider(props.provider));
  const keyInput = signal("");
  const clearKey = signal(false);
  const saving = signal(false);
  const testing = signal(false);
  const fetching = signal(false);
  const deleting = signal(false);
  const confirmDelete = signal(false);
  const testResult = signal<ModelTestResult | null>(null);
  const remoteModels = signal<RemoteModel[] | null>(null);
  const error = signal<string | null>(null);
  const notice = signal<string | null>(null);
  const editingIndex = signal<number | null>(null);
  const modelDraft = signal<ModelSpec | null>(null);
  const modelDragFrom = signal<number | null>(null);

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

  function update(patch: Partial<ModelProvider>) {
    draft.set({ ...draft(), ...patch });
    notice.set(null);
  }

  function updateModel(index: number, patch: Partial<ModelSpec>) {
    const models = draft().models.map((model, current) =>
      current === index ? { ...model, ...patch } : model,
    );
    update({ models });
  }

  function removeModel(index: number) {
    update({ models: draft().models.filter((_, current) => current !== index) });
    if (editingIndex() === index) closeEditor();
    notice.set("模型已从草稿移除；保存后生效。");
  }

  function beginModelDrag(index: number) {
    modelDragFrom.set(index);
  }

  function finishModelDrag(translationY: number) {
    const from = modelDragFrom();
    modelDragFrom.set(null);
    if (from === null) return;
    const delta = Math.round(translationY / 28);
    if (delta !== 0) moveModel(from, delta);
  }

  function moveModel(index: number, delta: number) {
    const target = index + delta;
    const models = [...draft().models];
    if (target < 0 || target >= models.length) return;
    const [moved] = models.splice(index, 1);
    models.splice(target, 0, moved);
    update({ models });
    if (editingIndex() === index) editingIndex.set(target);
    notice.set("模型顺序已调整；保存后生效。");
  }

  function closeEditor() {
    editingIndex.set(null);
    modelDraft.set(null);
  }

  function startNewModel() {
    modelDraft.set({
      ...inferModelSpec("new-model"),
      id: "",
      display_name: "",
    });
    editingIndex.set(-1);
    notice.set(null);
  }

  function startEditModel(index: number) {
    modelDraft.set(cloneModel(draft().models[index]));
    editingIndex.set(index);
    notice.set(null);
  }

  function applyModelDraft() {
    const index = editingIndex();
    const model = modelDraft();
    if (index === null || !model) return;
    const id = model.id.trim();
    if (!id) {
      error.set("模型 ID 不能为空");
      return;
    }
    if (draft().models.some((item, current) => item.id === id && current !== index)) {
      error.set(`模型 ${id} 已存在`);
      return;
    }
    const next = { ...model, id, display_name: model.display_name.trim() || id };
    if (index < 0) {
      update({ models: [...draft().models, next] });
    } else {
      update({
        models: draft().models.map((item, current) => (current === index ? next : item)),
      });
    }
    error.set(null);
    closeEditor();
    notice.set("模型已加入草稿；保存后生效。");
  }

  async function save() {
    if (saving()) return;
    saving.set(true);
    error.set(null);
    try {
      const next = await props.rpc.call<ModelGatewayView>("model.provider.save", {
        provider: toProviderInput(draft()),
        api_key: keyInput().trim() ? keyInput().trim() : null,
        clear_api_key: clearKey(),
      });
      const saved = next.providers.find((provider) => provider.id === draft().id);
      if (saved) draft.set(cloneProvider(saved));
      keyInput.set("");
      clearKey.set(false);
      props.onChanged(next, "Provider 已保存并生效");
    } catch (caught) {
      report(caught);
    } finally {
      saving.set(false);
    }
  }

  async function test(modelId?: string) {
    if (testing()) return;
    testing.set(true);
    error.set(null);
    testResult.set(null);
    try {
      const result = await props.rpc.call<ModelTestResult>("model.provider.test", {
        provider_id: draft().id,
        model_id: modelId ?? null,
      });
      testResult.set(result);
    } catch (caught) {
      report(caught);
    } finally {
      testing.set(false);
    }
  }

  async function fetchModels() {
    if (fetching()) return;
    fetching.set(true);
    error.set(null);
    remoteModels.set(null);
    try {
      const result = await props.rpc.call<{ provider_id: string; models: RemoteModel[] }>(
        "model.catalog.fetch",
        { provider_id: draft().id },
      );
      remoteModels.set(result.models);
      notice.set(
        result.models.length
          ? `拉到 ${result.models.length} 个远端模型；添加后保存生效。`
          : "远端没有返回模型。",
      );
    } catch (caught) {
      report(caught);
    } finally {
      fetching.set(false);
    }
  }

  function addRemoteModel(remote: RemoteModel) {
    const index = draft().models.findIndex((model) => model.id === remote.id);
    if (index >= 0) {
      const existing = draft().models[index];
      if (!remote.reasoning) {
        notice.set(`${remote.id} 的远端没有思考档位信息`);
        return;
      }
      if (existing.reasoning?.source === "manual") {
        notice.set(`${remote.id} 的档位是手动配置，未被覆盖`);
        return;
      }
      updateModel(index, {
        reasoning: cloneReasoning(remote.reasoning),
        capabilities: { ...existing.capabilities, reasoning: true },
      });
      notice.set(`${remote.id} 的思考档位已更新；保存后生效。`);
    } else {
      const spec = inferModelSpec(remote.id, current().template_id ?? current().id);
      spec.display_name = remote.display_name?.trim() || spec.display_name;
      if (remote.reasoning) {
        spec.reasoning = cloneReasoning(remote.reasoning);
        spec.capabilities = { ...spec.capabilities, reasoning: true };
      }
      update({ models: [...draft().models, spec] });
      notice.set(`${remote.id} 已加入草稿；保存后生效。`);
    }
    remoteModels.set((remoteModels() ?? []).filter((model) => model.id !== remote.id));
  }

  async function removeProvider() {
    if (deleting()) return;
    deleting.set(true);
    error.set(null);
    try {
      const next = await props.rpc.call<ModelGatewayView>("model.provider.delete", {
        provider_id: draft().id,
        force: true,
      });
      props.onDeleted(next);
    } catch (caught) {
      report(caught);
    } finally {
      deleting.set(false);
    }
  }

  function rolesUsing(): string[] {
    const roles = props.view?.roles ?? {};
    const used = Object.entries(roles)
      .filter(([, reference]) => splitModelRef(reference).providerId === draft().id)
      .map(([role]) => role);
    if (props.view?.default_model && splitModelRef(props.view.default_model).providerId === draft().id) {
      used.push("default");
    }
    return used;
  }

  function testTone(): string {
    const result = testResult();
    if (!result) return palette.text3;
    if (result.ok) return palette.green;
    return result.category === "disabled" ? palette.text3 : palette.red;
  }

  function updateReasoning(next: ReasoningSpec | null) {
    const model = modelDraft();
    if (!model) return;
    modelDraft.set({
      ...model,
      reasoning: next,
      capabilities: next
        ? { ...model.capabilities, reasoning: true }
        : model.capabilities,
    });
  }

  function toggleReasoningLevel(level: ReasoningLevel) {
    const model = modelDraft();
    if (!model) return;
    const current = model.reasoning;
    const levels = current ? [...current.levels] : [];
    const index = levels.indexOf(level);
    if (index >= 0) levels.splice(index, 1);
    else levels.push(level);
    levels.sort(
      (left, right) =>
        REASONING_LEVEL_OPTIONS.findIndex((option) => option.value === left) -
        REASONING_LEVEL_OPTIONS.findIndex((option) => option.value === right),
    );
    if (levels.length === 0) {
      updateReasoning(null);
      return;
    }
    updateReasoning({
      levels,
      default_level:
        current?.default_level && levels.includes(current.default_level)
          ? current.default_level
          : null,
      supports_toggle: current?.supports_toggle ?? false,
      source: "manual",
    });
  }

  function setDefaultReasoningLevel(level: ReasoningLevel | null) {
    const model = modelDraft();
    if (!model?.reasoning) return;
    updateReasoning({
      ...model.reasoning,
      default_level: level,
      source: "manual",
    });
  }

  function renderModelEditor(): JSX.Element | null {
    const model = modelDraft();
    const index = editingIndex();
    if (!model || index === null) return null;
    return (
      <View
        style={{
          borderRadius: radius.sm,
          borderWidth: 1,
          borderColor: palette.lineStrong,
          backgroundColor: palette.bg,
          padding: 10,
          gap: 9,
        }}
      >
        <View style={{ flexDirection: "row", alignItems: "center", gap: 8 }}>
          <T style={{ flex: 1, fontSize: 9, fontWeight: 600, color: palette.text2 }}>
            {index < 0 ? "添加模型" : `编辑 ${model.id}`}
          </T>
          <Button label="取消" kind="quiet" size="sm" onPress={closeEditor} />
          <Button label="加入草稿" kind="secondary" size="sm" onPress={applyModelDraft} />
        </View>
        <View style={{ flexDirection: "row", gap: 8 }}>
          <FormField label="模型 ID *" flex={1.4}>
            <TextInput
              value={model.id}
              onChange={(value) => modelDraft.set({ ...model, id: value })}
              label="模型 ID"
              placeholder="例如 deepseek-v4.1-flash"
              mono
            />
          </FormField>
          <FormField label="显示名" flex={1.2}>
            <TextInput
              value={model.display_name}
              onChange={(value) => modelDraft.set({ ...model, display_name: value })}
              label="显示名"
              placeholder="例如 DeepSeek V4.1 Flash"
            />
          </FormField>
          <FormField label="上下文" flex={0.7}>
            <NumberInput
              value={String(model.context_window)}
              onChange={(value) => modelDraft.set({ ...model, context_window: Number(value) || 0 })}
              label="上下文窗口"
              placeholder="128000"
            />
          </FormField>
          <FormField label="最大输出" flex={0.7}>
            <NumberInput
              value={String(model.max_output_tokens)}
              onChange={(value) =>
                modelDraft.set({ ...model, max_output_tokens: Number(value) || 0 })
              }
              label="最大输出"
              placeholder="8192"
            />
          </FormField>
        </View>
        <View style={{ gap: 5 }}>
          <T style={{ fontSize: 8, color: palette.text2, fontWeight: 500 }}>能力</T>
          <CapabilityToggles
            model={model}
            onChange={(patch) =>
              modelDraft.set({
                ...model,
                capabilities: { ...model.capabilities, ...patch },
              })
            }
          />
        </View>
        <View style={{ gap: 5 }}>
          <View style={{ flexDirection: "row", alignItems: "center", gap: 6 }}>
            <T style={{ fontSize: 8, color: palette.text2, fontWeight: 500 }}>思考档位</T>
            <T testID="model-reasoning-source" style={{ fontSize: 7.5, color: palette.text3 }}>
              {reasoningSourceLabel(model.reasoning?.source)}
            </T>
            <T style={{ flex: 1, fontSize: 7.5, color: palette.text3, textAlign: "right" }}>
              {model.reasoning?.levels.length
                ? `${model.reasoning.levels.length} 档`
                : model.capabilities.reasoning
                  ? "未声明 · 默认低/中/高"
                  : "模型未启用推理"}
            </T>
          </View>
          {model.capabilities.reasoning ? (
            <>
              <View style={{ flexDirection: "row", flexWrap: "wrap", gap: 5 }}>
                {REASONING_LEVEL_OPTIONS.map((option) => {
                  const active = model.reasoning?.levels.includes(option.value) ?? false;
                  return (
                    <Pressable
                      key={option.value}
                      testID={`model-reasoning-level-${option.value}`}
                      label={`思考档位 ${option.label}`}
                      onPress={() => toggleReasoningLevel(option.value)}
                      style={{
                        minHeight: 0,
                        minWidth: 0,
                        height: 22,
                        paddingHorizontal: 8,
                        alignItems: "center",
                        justifyContent: "center",
                        borderRadius: 6,
                        borderWidth: 1,
                        borderColor: active ? palette.accent : palette.line,
                        backgroundColor: active ? palette.accentSoft : "transparent",
                      }}
                    >
                      <T style={{ fontSize: 7.5, color: active ? palette.accent : palette.text2 }}>
                        {option.label}
                      </T>
                    </Pressable>
                  );
                })}
              </View>
              {model.reasoning?.levels.length ? (
                <View style={{ flexDirection: "row", flexWrap: "wrap", gap: 5, alignItems: "center" }}>
                  <T style={{ fontSize: 7.5, color: palette.text3 }}>默认</T>
                  <Pressable
                    testID="model-reasoning-default-none"
                    label="默认档位不指定"
                    onPress={() => setDefaultReasoningLevel(null)}
                    style={{
                      minHeight: 0,
                      minWidth: 0,
                      height: 20,
                      paddingHorizontal: 7,
                      alignItems: "center",
                      justifyContent: "center",
                      borderRadius: 5,
                      borderWidth: 1,
                      borderColor: model.reasoning?.default_level
                        ? palette.line
                        : palette.accent,
                    }}
                  >
                    <T
                      style={{
                        fontSize: 7,
                        color: model.reasoning?.default_level ? palette.text2 : palette.accent,
                      }}
                    >
                      不指定
                    </T>
                  </Pressable>
                  {model.reasoning.levels.map((level) => {
                    const active = model.reasoning?.default_level === level;
                    return (
                      <Pressable
                        key={level}
                        testID={`model-reasoning-default-${level}`}
                        label={`设为默认 ${reasoningLevelLabel(level)}`}
                        onPress={() => setDefaultReasoningLevel(level)}
                        style={{
                          minHeight: 0,
                          minWidth: 0,
                          height: 20,
                          paddingHorizontal: 7,
                          alignItems: "center",
                          justifyContent: "center",
                          borderRadius: 5,
                          borderWidth: 1,
                          borderColor: active ? palette.accent : palette.line,
                          backgroundColor: active ? palette.accentSoft : "transparent",
                        }}
                      >
                        <T style={{ fontSize: 7, color: active ? palette.accent : palette.text2 }}>
                          {reasoningLevelLabel(level)}
                        </T>
                      </Pressable>
                    );
                  })}
                </View>
              ) : null}
            </>
          ) : (
            <T style={{ fontSize: 7, color: palette.text3 }}>
              先在“能力”里启用推理，再选择模型支持的档位；留空表示使用通用低/中/高。
            </T>
          )}
        </View>
      </View>
    );
  }

  const current = () => draft();
  const usedBy = rolesUsing();

  return (
    <View testID="model-provider-screen" style={{ flex: 1, minHeight: 0, flexDirection: "row" }}>
      <View style={{ flex: 1, minWidth: 0, paddingHorizontal: 24, paddingVertical: 20, gap: 12 }}>
        <View style={{ width: "100%", maxWidth: 852, gap: 5 }}>
          <View style={{ flexDirection: "row", alignItems: "center", gap: 5 }}>
            <Pressable
              testID="model-provider-back"
              label="返回模型网关"
              onPress={props.onBack}
              style={{ minHeight: 0, minWidth: 0 }}
            >
              <T style={{ fontSize: 8.5, color: palette.text3 }}>模型网关</T>
            </Pressable>
            <Icon name="chevron-right" size={9} color={palette.text3} />
            <T style={{ fontSize: 8.5, color: palette.text2, numberOfLines: 1 }}>
              {providerLabel(current())}
            </T>
          </View>
          <View style={{ flexDirection: "row", alignItems: "flex-end", gap: 12 }}>
            <View style={{ flex: 1, minWidth: 0, gap: 4 }}>
              <View style={{ flexDirection: "row", alignItems: "center", gap: 8 }}>
                <T role="header" style={{ fontSize: 25, fontWeight: 600, letterSpacing: -0.5 }}>
                  {providerLabel(current())}
                </T>
                <Badge label={protocolLongLabel(current().protocol)} />
              </View>
              <T style={{ fontSize: 11.5, color: palette.text2, numberOfLines: 2 }}>
                {current().base_url}
              </T>
            </View>
            <View style={{ flexDirection: "row", alignItems: "center", gap: 8 }}>
              <Toggle
                value={current().enabled}
                onChange={(value) => update({ enabled: value })}
                label="启用 Provider"
              />
              <Button
                testID="model-provider-save"
                label={saving() ? "保存中…" : "保存并生效"}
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
        {testResult() ? (
          <Notice
            tone={testResult()!.ok ? "success" : "warning"}
            text={
              testResult()!.ok
                ? `${testResult()!.model_id ?? "模型"} 连接成功 · ${testResult()!.latency_ms}ms`
                : `${testResult()!.category} · ${testResult()!.detail}`
            }
          />
        ) : null}

        <Scroll style={{ flex: 1 }}>
          <View style={{ width: "100%", maxWidth: 852, gap: 12, paddingBottom: 20 }}>
            <Card title="连接" note="密钥只保存在本机；保存后立即生效">
              <View style={{ flexDirection: "row", gap: 8 }}>
                <FormField label="显示名" flex={1.2}>
                  <TextInput
                    value={current().display_name}
                    onChange={(value) => update({ display_name: value })}
                    label="显示名"
                    placeholder="例如 OpenCode Go"
                  />
                </FormField>
                <FormField label="Provider ID" flex={1} hint="唯一标识；创建后不可修改">
                  <View
                    style={{
                      height: 32,
                      justifyContent: "center",
                      paddingHorizontal: 9,
                      borderRadius: radius.sm,
                      borderWidth: 1,
                      borderColor: palette.line,
                      backgroundColor: palette.surface2,
                    }}
                  >
                    <Mono style={{ fontSize: 9, color: palette.text2 }}>{current().id}</Mono>
                  </View>
                </FormField>
                <FormField label="超时（秒）" flex={0.6}>
                  <NumberInput
                    value={String(current().timeout_secs)}
                    onChange={(value) => update({ timeout_secs: Number(value) || 120 })}
                    label="请求超时"
                  />
                </FormField>
              </View>

              <View style={{ flexDirection: "row", gap: 8 }}>
                {PROTOCOL_OPTIONS.map((option) => (
                  <Pressable
                    label={option.label}
                    onPress={() => update({ protocol: option.id })}
                    style={{
                      minHeight: 0,
                      minWidth: 0,
                      flex: 1,
                      height: 28,
                      alignItems: "center",
                      justifyContent: "center",
                      borderRadius: radius.sm,
                      borderWidth: 1,
                      borderColor:
                        current().protocol === option.id ? palette.lineStrong : palette.line,
                      backgroundColor:
                        current().protocol === option.id ? palette.surface3 : "transparent",
                    }}
                  >
                    <T style={{ fontSize: 8, color: palette.text2 }}>{option.short}</T>
                  </Pressable>
                ))}
              </View>

              <FormField label="Base URL *" hint="可覆盖预设；代理或区域端点可自定义">
                <TextInput
                  value={current().base_url}
                  onChange={(value) => update({ base_url: value })}
                  label="Base URL"
                  placeholder="https://api.example.com/v1"
                  mono
                />
              </FormField>

              <View style={{ flexDirection: "row", gap: 8 }}>
                <FormField label="会话头（可选）" flex={1} hint="文本请求携带会话 ID 的头名">
                  <TextInput
                    value={current().session_header ?? ""}
                    onChange={(value) => update({ session_header: value || null })}
                    label="会话头"
                    placeholder="x-opencode-session"
                    mono
                  />
                </FormField>
                <FormField label="User-Agent（可选）" flex={1} hint="部分网关要求客户端标识">
                  <TextInput
                    value={current().user_agent ?? ""}
                    onChange={(value) => update({ user_agent: value || null })}
                    label="User-Agent"
                    placeholder="sbot/0.1.0"
                    mono
                  />
                </FormField>
              </View>

              <View style={{ flexDirection: "row", gap: 8 }}>
                <FormField label="API Key" flex={1.5} hint="留空保持不变；写-only，不会回显">
                  <TextInput
                    value={keyInput()}
                    onChange={setKeyInputValue}
                    testID="model-provider-key"
                    label="API Key"
                    placeholder={current().has_key ? "已配置，输入新值可替换" : "输入 API Key"}
                  />
                </FormField>
                <FormField label="环境变量" flex={1} hint="可选；本地密钥优先">
                  <TextInput
                    value={current().api_key_env ?? ""}
                    onChange={(value) => update({ api_key_env: value.trim() || null })}
                    label="API Key 环境变量"
                    placeholder="OPENCODE_API_KEY"
                    mono
                  />
                </FormField>
              </View>
              <View style={{ flexDirection: "row", alignItems: "center", gap: 8 }}>
                <Icon
                  name="key-round"
                  size={11}
                  color={current().has_key && !clearKey() ? palette.green : palette.text3}
                />
                <T style={{ flex: 1, fontSize: 7.5, color: palette.text3 }}>
                  {current().has_key && !clearKey()
                    ? `密钥来源：${keySourceLabel(current().key_source)}`
                    : "尚未配置本地密钥"}
                </T>
                <Pressable
                  label="清除本地密钥"
                  onPress={() => {
                    clearKey.set(!clearKey());
                    keyInput.set("");
                  }}
                  style={{ minHeight: 0, minWidth: 0 }}
                >
                  <T style={{ fontSize: 7.5, color: clearKey() ? palette.red : palette.text3 }}>
                    {clearKey() ? "保存时清除（取消）" : "清除本地密钥"}
                  </T>
                </Pressable>
                <Button
                  label={testing() ? "测试中…" : "测试连接"}
                  kind="secondary"
                  size="sm"
                  disabled={testing() || !current().enabled}
                  onPress={() => void test()}
                />
              </View>
              <View style={{ flexDirection: "row", gap: 6 }}>
                {AUTH_OPTIONS.map((option) => (
                  <Pressable
                    label={`鉴权 ${option.label}`}
                    onPress={() => update({ auth: option.id })}
                    style={{
                      minHeight: 0,
                      minWidth: 0,
                      height: 24,
                      paddingHorizontal: 8,
                      alignItems: "center",
                      justifyContent: "center",
                      borderRadius: radius.sm,
                      borderWidth: 1,
                      borderColor: current().auth === option.id ? palette.lineStrong : palette.line,
                      backgroundColor:
                        current().auth === option.id ? palette.surface3 : "transparent",
                    }}
                  >
                    <T style={{ fontSize: 7.5, color: palette.text2 }}>{option.label}</T>
                  </Pressable>
                ))}
                <View style={{ flex: 1 }} />
                {usedBy.length ? (
                  <T style={{ fontSize: 7.5, color: palette.text3 }}>
                    {`被角色使用：${usedBy.map(roleLabel).join("、")}`}
                  </T>
                ) : null}
              </View>
            </Card>

            <Card
              title={`模型目录 (${current().models.length})`}
              note="拖动左侧手柄或使用箭头排序；能力不满足时在请求前快速失败"
              right={
                <View style={{ flexDirection: "row", alignItems: "center", gap: 10 }}>
                  <Pressable
                    testID="model-catalog-fetch"
                    label="从 /models 拉取"
                    onPress={() => void fetchModels()}
                    style={{ minHeight: 0, minWidth: 0 }}
                  >
                    <T style={{ fontSize: 7.5, color: fetching() ? palette.text3 : palette.text2 }}>
                      {fetching() ? "拉取中…" : "从 /models 拉取"}
                    </T>
                  </Pressable>
                  <Button label="添加模型" kind="quiet" size="sm" icon="plus" onPress={startNewModel} />
                </View>
              }
            >
              {remoteModels() ? (
                <View style={{ gap: 5 }}>
                  <View style={{ flexDirection: "row", alignItems: "center", gap: 6 }}>
                    <T style={{ flex: 1, fontSize: 8, fontWeight: 600, color: palette.text2 }}>
                      远端模型
                    </T>
                    <Pressable
                      label="关闭远端模型列表"
                      onPress={() => remoteModels.set(null)}
                      style={{ minHeight: 0, minWidth: 0 }}
                    >
                      <T style={{ fontSize: 7.5, color: palette.text3 }}>关闭</T>
                    </Pressable>
                  </View>
                  <ScrollList maxHeight={180}>
                    {remoteModels()!.map((remote) => {
                      const exists = current().models.some((model) => model.id === remote.id);
                      const levels = remote.reasoning?.levels
                        .map(reasoningLevelLabel)
                        .join(" / ");
                      return (
                        <View
                          style={{
                            flexDirection: "row",
                            alignItems: "center",
                            gap: 8,
                            height: 28,
                            paddingHorizontal: 9,
                          }}
                        >
                          <T style={{ flex: 1, fontSize: 8, numberOfLines: 1 }}>
                            {levels ? `${remote.id} · ${levels}` : remote.id}
                          </T>
                          <Pressable
                            label={`${exists ? "应用档位" : "添加"} ${remote.id}`}
                            onPress={() => addRemoteModel(remote)}
                            style={{ minHeight: 0, minWidth: 0 }}
                          >
                            <T style={{ fontSize: 7.5, color: palette.accent }}>
                              {exists ? "应用档位" : "添加"}
                            </T>
                          </Pressable>
                        </View>
                      );
                    })}
                  </ScrollList>
                </View>
              ) : null}

              {current().models.length ? (
                <View style={{ flexDirection: "row", alignItems: "center", gap: 6, paddingBottom: 1 }}>
                  <T style={{ width: 42, fontSize: 7, color: palette.text3 }} />
                  <T style={{ flex: 1.6, fontSize: 7, color: palette.text3 }}>模型</T>
                  <T style={{ width: 46, fontSize: 7, color: palette.text3, textAlign: "right" }}>
                    上下文
                  </T>
                  <T style={{ width: 46, fontSize: 7, color: palette.text3, textAlign: "right" }}>
                    最大输出
                  </T>
                  {["工具", "视觉", "推理", "JSON"].map((label) => (
                    <T
                      style={{ width: 24, fontSize: 7, color: palette.text3, textAlign: "center" }}
                    >
                      {label}
                    </T>
                  ))}
                  <T style={{ width: 96, fontSize: 7, color: palette.text3, textAlign: "right" }}>
                    操作
                  </T>
                </View>
              ) : null}
              {current().models.length ? (
                current().models.map((model, index) => (
                  <View
                    style={{
                      flexDirection: "row",
                      alignItems: "center",
                      gap: 6,
                      minHeight: 28,
                      borderTopWidth: index > 0 ? 1 : 0,
                      borderTopColor: palette.line,
                    }}
                  >
                    <View
                      style={{
                        width: 42,
                        flexDirection: "row",
                        alignItems: "center",
                        gap: 2,
                      }}
                    >
                      <Pressable
                        label={`拖动模型 ${model.id}`}
                        onPanStart={() => beginModelDrag(index)}
                        onPanEnd={(event) => finishModelDrag(event.translation.y)}
                        style={{ minHeight: 0, minWidth: 0, paddingHorizontal: 1 }}
                      >
                        <Icon name="layers" size={9} color={palette.text3} />
                      </Pressable>
                      <Toggle
                        value={model.enabled}
                        onChange={(value) => updateModel(index, { enabled: value })}
                      />
                    </View>
                    <View style={{ flex: 1.6, minWidth: 0, gap: 1 }}>
                      <T style={{ fontSize: 8.5, numberOfLines: 1 }}>
                        {model.display_name || model.id}
                      </T>
                      <Mono style={{ fontSize: 7, color: palette.text3, numberOfLines: 1 }}>
                        {model.id}
                      </Mono>
                    </View>
                    <T style={{ width: 46, fontSize: 8, color: palette.text2, textAlign: "right" }}>
                      {formatTokens(model.context_window)}
                    </T>
                    <T style={{ width: 46, fontSize: 8, color: palette.text2, textAlign: "right" }}>
                      {formatTokens(model.max_output_tokens)}
                    </T>
                    <View style={{ width: 24, alignItems: "center" }}>
                      <CapabilityMark value={model.capabilities.tool_calls} />
                    </View>
                    <View style={{ width: 24, alignItems: "center" }}>
                      <CapabilityMark value={model.capabilities.vision} />
                    </View>
                    <View style={{ width: 24, alignItems: "center" }}>
                      <CapabilityMark value={model.capabilities.reasoning} />
                    </View>
                    <View style={{ width: 24, alignItems: "center" }}>
                      <CapabilityMark value={model.capabilities.json_mode} />
                    </View>
                    <View
                      style={{
                        width: 118,
                        flexDirection: "row",
                        justifyContent: "flex-end",
                        gap: 8,
                      }}
                    >
                      <Pressable
                        label={`上移模型 ${model.id}`}
                        onPress={() => moveModel(index, -1)}
                        style={{ minHeight: 0, minWidth: 0 }}
                      >
                        <Icon
                          name="arrow-up"
                          size={10}
                          color={index > 0 ? palette.text3 : palette.line}
                        />
                      </Pressable>
                      <Pressable
                        label={`下移模型 ${model.id}`}
                        onPress={() => moveModel(index, 1)}
                        style={{ minHeight: 0, minWidth: 0 }}
                      >
                        <Icon
                          name="chevron-down"
                          size={10}
                          color={index < current().models.length - 1 ? palette.text3 : palette.line}
                        />
                      </Pressable>
                      <Pressable
                        label={`测试 ${model.id}`}
                        onPress={() => void test(model.id)}
                        style={{ minHeight: 0, minWidth: 0 }}
                      >
                        <T style={{ fontSize: 7.5, color: palette.text3 }}>测试</T>
                      </Pressable>
                      <Pressable
                        label={`编辑 ${model.id}`}
                        onPress={() => startEditModel(index)}
                        style={{ minHeight: 0, minWidth: 0 }}
                      >
                        <T style={{ fontSize: 7.5, color: palette.text3 }}>编辑</T>
                      </Pressable>
                      <Pressable
                        label={`删除 ${model.id}`}
                        onPress={() => removeModel(index)}
                        style={{ minHeight: 0, minWidth: 0 }}
                      >
                        <T style={{ fontSize: 7.5, color: palette.red }}>删除</T>
                      </Pressable>
                    </View>
                  </View>
                ))
              ) : (
                <EmptyState
                  icon="layers"
                  title="还没有模型"
                  detail="从 /models 拉取，或手动添加模型 ID。"
                  compact
                  action={
                    <Button label="添加模型" kind="secondary" size="sm" onPress={startNewModel} />
                  }
                />
              )}
              {renderModelEditor()}
              <T style={{ fontSize: 7, color: palette.text3 }}>
                停用的模型保留在目录中，但不会参与角色解析与请求。
              </T>
            </Card>

            <Card title="危险操作" note="删除会同时解除引用该 Provider 的角色">
              {confirmDelete() ? (
                <ConfirmButtons
                  label={`确认删除 ${providerLabel(current())}？`}
                  busy={deleting()}
                  onCancel={() => confirmDelete.set(false)}
                  onConfirm={() => void removeProvider()}
                />
              ) : (
                <View style={{ flexDirection: "row", alignItems: "center", gap: 8 }}>
                  <T style={{ flex: 1, fontSize: 8, color: palette.text3 }}>
                    删除后本地保存的密钥与模型目录一并移除，无法撤销。
                  </T>
                  <Button
                    label="删除 Provider"
                    kind="danger"
                    size="sm"
                    onPress={() => confirmDelete.set(true)}
                  />
                </View>
              )}
            </Card>
          </View>
        </Scroll>
      </View>
    </View>
  );

  function setKeyInputValue(value: string) {
    keyInput.set(value);
    if (value) clearKey.set(false);
  }

  function roleLabel(role: string): string {
    if (role === "router") return "Router";
    if (role === "worker") return "Worker";
    if (role === "utility") return "Tool";
    if (role === "judge") return "Judge";
    if (role === "default") return "默认";
    return role;
  }
}

function cloneModel(model: ModelSpec): ModelSpec {
  return {
    ...model,
    capabilities: { ...model.capabilities },
    pricing: model.pricing ? { ...model.pricing } : null,
    reasoning: cloneReasoning(model.reasoning),
  };
}

function cloneProvider(provider: ModelProvider): ModelProvider {
  return {
    ...provider,
    models: provider.models.map(cloneModel),
  };
}
