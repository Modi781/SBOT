// 模型网关 · 总览与路由。
//
// Provider 列表、角色绑定和添加/详情子页共享一次 `model.gateway.get`
// 快照；每次写操作返回同一形状的完整视图，界面无需二次猜测。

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
import { usePolling } from "../../lib/poll";
import { RpcClient, RpcError } from "../../lib/rpc";
import {
  availableModels,
  fetchGateway,
  formatTokens,
  keySourceLabel,
  modelRef,
  protocolLabel,
  providerLabel,
  providerStatus,
  splitModelRef,
  type ModelGatewayView,
  type ModelProvider,
} from "../../lib/modelGateway";
import { fontSize, palette, radius } from "../../theme";
import { ModelProviderAddScreen } from "./ModelProviderAddScreen";
import { ModelProviderScreen } from "./ModelProviderScreen";
import {
  Card,
  Notice,
  ProviderStatusDot,
  ScrollList,
  TextInput,
} from "./ModelGatewayParts";

const ROLE_ROWS = [
  { key: "router", label: "编排器", code: "Router" },
  { key: "worker", label: "执行器", code: "Worker" },
  { key: "utility", label: "工具模型", code: "Tool" },
  { key: "judge", label: "评估", code: "Judge" },
];

export function ModelGatewayScreen(props: {
  rpc: RpcClient;
  onBack: () => void;
  onAuthRequired: () => void;
  /** Rendered inside the settings tab, without the outer back/refresh bar. */
  embedded?: boolean;
}) {
  const view = signal<ModelGatewayView | null>(null);
  const loading = signal(true);
  const error = signal<string | null>(null);
  const notice = signal<string | null>(null);
  const route = signal<"overview" | "provider" | "add">("overview");
  const selectedId = signal<string | null>(null);
  const openRole = signal<string | null>(null);
  const busy = signal(false);
  const conflict = signal<{ providerId: string; enabled: boolean } | null>(null);
  const dragFrom = signal<number | null>(null);
  const dragged = signal(false);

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

  async function load() {
    try {
      const next = await fetchGateway(props.rpc);
      view.set(next);
      error.set(null);
      if (route() === "provider" && selectedId()) {
        const exists = next.providers.some((provider) => provider.id === selectedId());
        if (!exists) {
          route.set("overview");
          selectedId.set(null);
        }
      }
    } catch (caught) {
      report(caught);
    } finally {
      loading.set(false);
    }
  }

  usePolling(load, 60_000);

  function apply(next: ModelGatewayView, message?: string) {
    view.set(next);
    error.set(null);
    if (message) notice.set(message);
  }

  async function bindRole(role: string, model: string | null) {
    if (busy()) return;
    busy.set(true);
    error.set(null);
    try {
      const next = await props.rpc.call<ModelGatewayView>("model.role.set", {
        role,
        model,
      });
      apply(next, model ? "角色模型已更新" : "角色绑定已清除");
      openRole.set(null);
    } catch (caught) {
      report(caught);
    } finally {
      busy.set(false);
    }
  }

  async function setProviderEnabled(provider: ModelProvider, enabled: boolean, force = false) {
    if (busy()) return;
    busy.set(true);
    error.set(null);
    try {
      const next = await props.rpc.call<ModelGatewayView>("model.provider.set_enabled", {
        provider_id: provider.id,
        enabled,
        force,
      });
      apply(next, enabled ? `${providerLabel(provider)} 已启用` : `${providerLabel(provider)} 已停用`);
      conflict.set(null);
    } catch (caught) {
      if (caught instanceof RpcError && caught.message.includes("model_in_use")) {
        conflict.set({ providerId: provider.id, enabled });
        notice.set("该 Provider 仍被角色使用；确认后会同时解除角色绑定。");
      } else {
        report(caught);
      }
    } finally {
      busy.set(false);
    }
  }

  async function reorder(index: number, delta: number) {
    const current = view();
    if (!current || busy()) return;
    const target = index + delta;
    if (target < 0 || target >= current.providers.length) return;
    const ids = current.providers.map((provider) => provider.id);
    const [moved] = ids.splice(index, 1);
    ids.splice(target, 0, moved);
    busy.set(true);
    error.set(null);
    try {
      const next = await props.rpc.call<ModelGatewayView>("model.provider.reorder", {
        provider_ids: ids,
      });
      apply(next);
    } catch (caught) {
      report(caught);
    } finally {
      busy.set(false);
    }
  }

  function openProvider(provider: ModelProvider) {
    if (dragged()) {
      dragged.set(false);
      return;
    }
    selectedId.set(provider.id);
    route.set("provider");
    openRole.set(null);
    notice.set(null);
    error.set(null);
  }

  function beginProviderDrag(index: number) {
    dragFrom.set(index);
    dragged.set(false);
  }

  function finishProviderDrag(translationY: number) {
    const from = dragFrom();
    if (from === null) return;
    const delta = Math.round(translationY / 44);
    dragFrom.set(null);
    if (delta !== 0) {
      dragged.set(true);
      void reorder(from, delta);
    }
  }

  function currentProvider(): ModelProvider | null {
    const current = view();
    if (!current) return null;
    return current.providers.find((provider) => provider.id === selectedId()) ?? null;
  }

  function renderRoleCard(role: { key: string; label: string; code: string }): JSX.Element {
    const reference = view()?.roles[role.key] ?? "";
    const selected = reference ? splitModelRef(reference) : null;
    const provider = selected
      ? view()?.providers.find((item) => item.id === selected.providerId)
      : null;
    const model = selected && provider
      ? provider.models.find((item) => item.id === selected.modelId)
      : null;
    const active = openRole() === role.key;
    return (
      <Pressable
        testID={`model-role-${role.key}`}
        label={`更改 ${role.label} 模型`}
        onPress={() => openRole.set(active ? null : role.key)}
        style={{
          flex: 1,
          minWidth: 0,
          height: 58,
          borderRadius: radius.sm,
          borderWidth: 1,
          borderColor: active ? palette.lineStrong : palette.line,
          backgroundColor: active ? palette.surface3 : palette.surface2,
          paddingHorizontal: 9,
          paddingVertical: 7,
          gap: 2,
        }}
      >
        <View style={{ flexDirection: "row", alignItems: "center", gap: 5 }}>
          <T style={{ flex: 1, fontSize: 7.5, color: palette.text3 }}>{role.label}</T>
          <T style={{ fontSize: 7, color: palette.text3 }}>{role.code}</T>
        </View>
        <T style={{ fontSize: 9.5, fontWeight: 600, numberOfLines: 1 }}>
          {model ? model.display_name || model.id : reference ? selected?.modelId : "未绑定"}
        </T>
        <T style={{ fontSize: 7, color: palette.text3, numberOfLines: 1 }}>
          {provider ? providerLabel(provider) : "选择 Provider 与模型"}
        </T>
      </Pressable>
    );
  }

  function renderRolePicker(): JSX.Element | null {
    const role = openRole();
    const current = view();
    if (!role || !current) return null;
    const rows = availableModels(current);
    const selected = current.roles[role] ?? "";
    const isDefault = role === "default";
    return (
      <ScrollList maxHeight={260}>
        <Pressable
          label="清除角色绑定"
          onPress={() => void bindRole(role, null)}
          style={{
            minHeight: 0,
            minWidth: 0,
            height: 30,
            flexDirection: "row",
            alignItems: "center",
            paddingHorizontal: 10,
            gap: 8,
          }}
        >
          <Icon name="circle-x" size={11} color={palette.text3} />
          <T style={{ flex: 1, fontSize: 8.5, color: palette.text3 }}>
            {isDefault ? "不设置默认模型" : "未绑定"}
          </T>
          {!selected ? <Icon name="check" size={11} color={palette.green} /> : null}
        </Pressable>
        {rows.map((row) => {
          const active = row.reference === selected;
          return (
            <Pressable
              label={`选择 ${row.reference}`}
              onPress={() => void bindRole(role, row.reference)}
              style={{
                minHeight: 0,
                minWidth: 0,
                height: 34,
                flexDirection: "row",
                alignItems: "center",
                paddingHorizontal: 10,
                gap: 8,
                backgroundColor: active ? palette.surface3 : "transparent",
              }}
            >
              <Icon name="server" size={11} color={palette.text3} />
              <T style={{ flex: 1, fontSize: 8.5, color: palette.text, numberOfLines: 1 }}>
                {row.model.display_name || row.model.id}
              </T>
              <Mono style={{ fontSize: 7.5, color: palette.text3, numberOfLines: 1 }}>
                {`${providerLabel(row.provider)} · ${formatTokens(row.model.context_window)}`}
              </Mono>
              {active ? <Icon name="check" size={11} color={palette.green} /> : null}
            </Pressable>
          );
        })}
        {rows.length === 0 ? (
          <View style={{ paddingHorizontal: 10, paddingVertical: 12 }}>
            <T style={{ fontSize: 8, color: palette.text3 }}>
              还没有可用模型；先在供应商下启用至少一个模型。
            </T>
          </View>
        ) : null}
      </ScrollList>
    );
  }

  function renderProviderRow(provider: ModelProvider, index: number): JSX.Element {
    const status = providerStatus(provider);
    return (
      <View
        style={{
          flexDirection: "row",
          alignItems: "center",
          gap: 8,
          minHeight: 44,
          borderTopWidth: index > 0 ? 1 : 0,
          borderTopColor: palette.line,
          backgroundColor: dragFrom() === index ? palette.surface3 : undefined,
        }}
      >
        <Pressable
          testID={`model-provider-${provider.id}`}
          label={`打开 ${providerLabel(provider)}`}
          onPress={() => openProvider(provider)}
          onPanStart={() => beginProviderDrag(index)}
          onPanEnd={(event) => finishProviderDrag(event.translation.y)}
          style={{
            flex: 1,
            minWidth: 0,
            minHeight: 0,
            flexDirection: "row",
            alignItems: "center",
            gap: 9,
            paddingVertical: 6,
          }}
        >
          <View
            style={{
              width: 24,
              height: 24,
              borderRadius: 6,
              backgroundColor: palette.surface3,
              alignItems: "center",
              justifyContent: "center",
            }}
          >
            <Icon name="server" size={12} color={palette.text2} />
          </View>
          <View style={{ flex: 1, minWidth: 0, gap: 1 }}>
            <View style={{ flexDirection: "row", alignItems: "center", gap: 6 }}>
              <T style={{ fontSize: 9.5, fontWeight: 500, numberOfLines: 1 }}>
                {providerLabel(provider)}
              </T>
              <Badge label={protocolLabel(provider.protocol)} />
              {provider.template_id ? (
                <T style={{ fontSize: 7, color: palette.text3, numberOfLines: 1 }}>
                  {provider.template_id}
                </T>
              ) : null}
            </View>
            <T style={{ fontSize: 7.5, color: palette.text3, numberOfLines: 1 }}>
              {`${provider.models.filter((model) => model.enabled).length} 个启用模型 · ${keySourceLabel(provider.key_source)}`}
            </T>
          </View>
          <View style={{ flexDirection: "row", alignItems: "center", gap: 5 }}>
            <ProviderStatusDot tone={status.tone} />
            <T
              style={{
                fontSize: 7.5,
                color:
                  status.tone === "ready"
                    ? palette.green
                    : status.tone === "warning"
                      ? palette.accent
                      : palette.text3,
              }}
            >
              {status.label}
            </T>
          </View>
        </Pressable>
        <Toggle
          value={provider.enabled}
          onChange={(value) => void setProviderEnabled(provider, value)}
        />
        <Pressable
          label={`上移 ${providerLabel(provider)}`}
          onPress={() => void reorder(index, -1)}
          style={{ minHeight: 0, minWidth: 0, paddingHorizontal: 3 }}
        >
          <Icon name="arrow-up" size={10} color={index > 0 ? palette.text3 : palette.line} />
        </Pressable>
        <Pressable
          label={`下移 ${providerLabel(provider)}`}
          onPress={() => void reorder(index, 1)}
          style={{ minHeight: 0, minWidth: 0, paddingHorizontal: 3 }}
        >
          <Icon
            name="chevron-down"
            size={10}
            color={index < (view()?.providers.length ?? 0) - 1 ? palette.text3 : palette.line}
          />
        </Pressable>
        <Icon name="chevron-right" size={11} color={palette.text3} />
      </View>
    );
  }

  function renderOverview(): JSX.Element {
    const current = view();
    return (
      <View style={{ flex: 1, minHeight: 0, flexDirection: "row" }}>
        <View style={{ flex: 1, minWidth: 0, paddingHorizontal: 24, paddingVertical: 20, gap: 12 }}>
          <View style={{ width: "100%", maxWidth: 852, gap: 5 }}>
            <View style={{ flexDirection: "row", alignItems: "center", gap: 5 }}>
              <T style={{ fontSize: 8.5, color: palette.text3 }}>设置</T>
              <Icon name="chevron-right" size={9} color={palette.text3} />
              <T style={{ fontSize: 8.5, color: palette.text3 }}>模型网关</T>
            </View>
            <View style={{ flexDirection: "row", alignItems: "flex-end", gap: 12 }}>
              <View style={{ flex: 1, minWidth: 0, gap: 4 }}>
                <T role="header" style={{ fontSize: 25, fontWeight: 600, letterSpacing: -0.5 }}>
                  模型网关
                </T>
                <T style={{ fontSize: 11.5, color: palette.text2, numberOfLines: 2 }}>
                  全局共享的 Provider、模型目录与角色路由。保存后立即生效，无需重启 daemon。
                </T>
              </View>
              <View style={{ flexDirection: "row", alignItems: "center", gap: 8 }}>
                <Badge label={`来源 ${current?.source ?? "—"}`} />
                <Button
                  testID="model-provider-add"
                  label="添加供应商"
                  kind="primary"
                  size="sm"
                  icon="plus"
                  onPress={() => {
                    route.set("add");
                    notice.set(null);
                    error.set(null);
                  }}
                />
              </View>
            </View>
          </View>

          {loading() && !current ? <LoadingState compact /> : null}
          {error() ? <ErrorBanner message={error()!} onRetry={() => void load()} /> : null}
          {notice() ? <Notice text={notice()!} /> : null}
          {conflict() ? (
            <Notice
              tone="warning"
              text="该 Provider 仍被角色使用。确认停用会同时解除相关角色绑定。"
              action={
                <Button
                  label="强制停用"
                  kind="danger"
                  size="sm"
                  onPress={() => {
                    const pending = conflict();
                    const provider = pending
                      ? current?.providers.find((item) => item.id === pending.providerId)
                      : null;
                    if (pending && provider) {
                      void setProviderEnabled(provider, pending.enabled, true);
                    }
                  }}
                />
              }
            />
          ) : null}

          <Scroll style={{ flex: 1 }}>
            <View style={{ width: "100%", maxWidth: 852, gap: 12, paddingBottom: 20 }}>
              <Card
                title="角色模型"
                note="Router 负责交互与分流 · Worker 执行重任务"
              >
                <View style={{ flexDirection: "row", gap: 8 }}>
                  {ROLE_ROWS.map((role) => renderRoleCard(role))}
                </View>
                <Pressable
                  label="更改默认模型"
                  onPress={() => openRole.set(openRole() === "default" ? null : "default")}
                  style={{
                    minHeight: 0,
                    minWidth: 0,
                    height: 32,
                    flexDirection: "row",
                    alignItems: "center",
                    gap: 8,
                    paddingHorizontal: 9,
                    borderRadius: radius.sm,
                    borderWidth: 1,
                    borderColor: openRole() === "default" ? palette.lineStrong : palette.line,
                    backgroundColor: palette.surface2,
                  }}
                >
                  <T style={{ width: 74, fontSize: 8, color: palette.text3 }}>默认模型</T>
                  <T style={{ flex: 1, fontSize: 9, numberOfLines: 1 }}>
                    {current?.default_model ?? "未设置"}
                  </T>
                  <T style={{ fontSize: 7.5, color: palette.text3 }}>更改</T>
                </Pressable>
                {renderRolePicker()}
              </Card>

              <Card
                title={`供应商 (${current?.providers.length ?? 0})`}
                note="拖动或使用箭头调整顺序；顺序即降级与展示优先级"
                right={
                  <Button
                    testID="model-provider-add-card"
                    label="添加"
                    kind="quiet"
                    size="sm"
                    icon="plus"
                    onPress={() => route.set("add")}
                  />
                }
              >
                {current?.providers.length ? (
                  current.providers.map((provider, index) => renderProviderRow(provider, index))
                ) : (
                  <EmptyState
                    icon="server"
                    title="还没有供应商"
                    detail="从供应商目录选择预设，或接入一个完全自定义的 OpenAI 兼容端点。"
                    compact
                    action={
                      <Button
                        testID="model-provider-add-empty"
                        label="添加供应商"
                        kind="primary"
                        size="sm"
                        onPress={() => route.set("add")}
                      />
                    }
                  />
                )}
              </Card>

              <Card title="请求策略" note="对所有 Provider 生效">
                <View style={{ flexDirection: "row", gap: 18 }}>
                  <View style={{ gap: 2 }}>
                    <T style={{ fontSize: 7.5, color: palette.text3 }}>重试</T>
                    <T style={{ fontSize: 9.5, fontWeight: 600 }}>
                      {`最多 ${current?.policy.max_attempts ?? 3} 次`}
                    </T>
                  </View>
                  <View style={{ gap: 2 }}>
                    <T style={{ fontSize: 7.5, color: palette.text3 }}>退避</T>
                    <T style={{ fontSize: 9.5, fontWeight: 600 }}>
                      {`${current?.policy.base_backoff_ms ?? 200}–${current?.policy.max_backoff_ms ?? 2000}ms`}
                    </T>
                  </View>
                  <View style={{ gap: 2 }}>
                    <T style={{ fontSize: 7.5, color: palette.text3 }}>每 Provider 并发</T>
                    <T style={{ fontSize: 9.5, fontWeight: 600 }}>
                      {String(current?.policy.per_provider_concurrency ?? 4)}
                    </T>
                  </View>
                  <View style={{ flex: 1 }} />
                  <T style={{ fontSize: 7.5, color: palette.text3, numberOfLines: 2 }}>
                    失败按 Provider 顺序降级；流式首 token 前可重试。
                  </T>
                </View>
              </Card>
            </View>
          </Scroll>
        </View>
      </View>
    );
  }

  function renderRoute(): JSX.Element {
    if (route() === "add") {
      return (
        <ModelProviderAddScreen
          rpc={props.rpc}
          view={view()}
          onCancel={() => route.set("overview")}
          onAuthRequired={props.onAuthRequired}
          onSaved={(next, providerId) => {
            apply(next, `${providerId} 已保存并生效`);
            selectedId.set(providerId);
            route.set("provider");
          }}
        />
      );
    }

    const provider = currentProvider();
    if (route() === "provider" && provider) {
      return (
        <ModelProviderScreen
          rpc={props.rpc}
          provider={provider}
          view={view()}
          onBack={() => {
            route.set("overview");
            selectedId.set(null);
            void load();
          }}
          onAuthRequired={props.onAuthRequired}
          onChanged={(next, message) => apply(next, message)}
          onDeleted={(next) => {
            apply(next, `${providerLabel(provider)} 已删除`);
            route.set("overview");
            selectedId.set(null);
          }}
        />
      );
    }

    return (
      <View style={{ flex: 1, minHeight: 0 }}>
        {props.embedded ? null : (
          <View
            style={{
              flexDirection: "row",
              alignItems: "center",
              gap: 8,
              paddingHorizontal: 24,
              paddingTop: 14,
            }}
          >
            <Button
              label="返回设置"
              kind="quiet"
              size="sm"
              icon="arrow-left"
              onPress={props.onBack}
            />
            <View style={{ flex: 1 }} />
            <Button
              label="刷新"
              kind="quiet"
              size="sm"
              icon="refresh-cw"
              onPress={() => void load()}
            />
          </View>
        )}
        {renderOverview()}
      </View>
    );
  }

  return (
    <View testID="model-gateway-screen" style={{ flex: 1, minHeight: 0 }}>
      {renderRoute()}
    </View>
  );
}
