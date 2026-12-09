// Model, reasoning and approval controls for one Bot. The model section keeps
// Router and Worker choices apart: every Bot picks a provider and one of its
// models, while workers either follow the Router or pick their own.

import { Input } from "nsh/base";
import { Scroll, View } from "nsh";
import { Icon } from "../../components/icons";
import { Mono, Pressable, StatusDot, T } from "../../components/design";
import type { ApprovalMode, Bot, ReasoningEffort } from "../../lib/types";
import { palette } from "../../theme";

export type PickerKind = "model" | "effort" | "approval";

export type BotPatch = {
  model?: string;
  worker_model?: string;
  reasoning_effort?: string;
  approval_mode?: ApprovalMode;
};

export type ProviderModel = {
  id: string;
  name: string;
  vision?: boolean;
  reasoning?: boolean;
  reasoning_levels?: ReasoningEffort[];
  default_reasoning_level?: ReasoningEffort | null;
  reasoning_toggle?: boolean;
  reasoning_source?: string;
};

export type ProviderGroup = {
  id: string;
  name: string;
  models: ProviderModel[];
};

export type ModelScope = "router" | "worker";
type EffortValue = ReasoningEffort | "default";

const EFFORT_ORDER: ReasoningEffort[] = [
  "off",
  "minimal",
  "low",
  "medium",
  "high",
  "xhigh",
  "max",
];

const EFFORT_META: Record<
  ReasoningEffort,
  { label: string; desc: string; badge: string; bars: number; hues: [string, string, string] }
> = {
  off: {
    label: "关闭",
    desc: "不启用思考",
    badge: "关闭",
    bars: 0,
    hues: ["#6B7280", "#94A3B8", "#CBD5E1"],
  },
  minimal: {
    label: "极低",
    desc: "最少推理",
    badge: "极低",
    bars: 1,
    hues: ["#34D399", "#22D3EE", "#60A5FA"],
  },
  low: {
    label: "低",
    desc: "更快，适合简单调度",
    badge: "快速",
    bars: 2,
    hues: ["#34D399", "#22D3EE", "#60A5FA"],
  },
  medium: {
    label: "中",
    desc: "质量与速度平衡",
    badge: "平衡",
    bars: 3,
    hues: ["#38BDF8", "#818CF8", "#A78BFA"],
  },
  high: {
    label: "高",
    desc: "更多推理，适合复杂规划",
    badge: "复杂规划",
    bars: 4,
    hues: ["#FFB242", "#FF78DC", "#78AAFF"],
  },
  xhigh: {
    label: "极高",
    desc: "更深的推理预算",
    badge: "深度推理",
    bars: 5,
    hues: ["#FF9F43", "#FF6B9D", "#9B8CFF"],
  },
  max: {
    label: "最高",
    desc: "模型允许的最大推理",
    badge: "最大",
    bars: 6,
    hues: ["#FF6B6B", "#FFB242", "#78AAFF"],
  },
};

const DEFAULT_EFFORT_META = {
  label: "默认",
  desc: "由模型和 Provider 决定",
  badge: "自动",
  bars: 0,
  hues: ["#6B7280", "#94A3B8", "#CBD5E1"] as [string, string, string],
};

const APPROVAL_OPTIONS: Array<{
  value: ApprovalMode;
  name: string;
  desc: string;
}> = [
  { value: "confirm", name: "变更前确认", desc: "每个有副作用的动作都先询问" },
  { value: "autonomous", name: "自主模式", desc: "低风险自动执行，高风险询问" },
  { value: "full_access", name: "完全访问", desc: "工作区内直接执行，仅破坏性操作询问" },
];

function effortLabel(
  effort: ReasoningEffort | null | undefined,
  levels: ReasoningEffort[],
): string {
  if (!effort || !levels.includes(effort)) return DEFAULT_EFFORT_META.label;
  return EFFORT_META[effort].label;
}

/** Clamp a saved effort to the levels the newly selected model supports. */
function clampEffort(
  effort: ReasoningEffort | null | undefined,
  levels: ReasoningEffort[],
): ReasoningEffort | "" | null {
  if (!effort) return null;
  if (levels.length === 0) return "";
  if (levels.includes(effort)) return null;
  const rank = EFFORT_ORDER.indexOf(effort);
  return levels.reduce((best, level) => {
    const distance = Math.abs(EFFORT_ORDER.indexOf(level) - rank);
    const bestDistance = Math.abs(EFFORT_ORDER.indexOf(best) - rank);
    return distance < bestDistance ||
      (distance === bestDistance && EFFORT_ORDER.indexOf(level) > EFFORT_ORDER.indexOf(best))
      ? level
      : best;
  });
}

function approvalLabel(mode: ApprovalMode | undefined): string {
  if (mode === "confirm") return "变更前确认";
  if (mode === "full_access") return "完全访问";
  return "自主模式";
}

function approvalTone(mode: ApprovalMode): string {
  if (mode === "confirm") return palette.accent;
  if (mode === "full_access") return palette.green;
  return palette.blue;
}

function modelRef(providerId: string, modelId: string): string {
  return providerId ? `${providerId}/${modelId}` : modelId;
}

function modelTail(model: string | null | undefined): string {
  const value = model?.trim() ?? "";
  const slash = value.indexOf("/");
  return slash > 0 ? value.slice(slash + 1) : "选择 Provider";
}

function providerIdForRef(
  value: string | null | undefined,
  providers: ProviderGroup[],
): string | null {
  const ref = value?.trim() ?? "";
  if (!ref) return null;
  const slash = ref.indexOf("/");
  if (slash > 0) {
    const prefix = ref.slice(0, slash);
    if (providers.some((provider) => provider.id === prefix)) return prefix;
    return prefix;
  }
  for (const provider of providers) {
    if (provider.models.some((model) => model.id === ref)) return provider.id;
  }
  return null;
}

function selectedModelId(value: string | null | undefined): string {
  const ref = value?.trim() ?? "";
  const slash = ref.indexOf("/");
  return slash >= 0 ? ref.slice(slash + 1) : ref;
}

function providerInitial(name: string): string {
  return Array.from(name.trim())[0]?.toUpperCase() ?? "P";
}

function providerTone(index: number) {
  return [
    { background: palette.accentSoft, color: palette.accent },
    { background: palette.blueSoft, color: palette.blue },
    { background: palette.greenSoft, color: palette.green },
    { background: palette.surface3, color: palette.text2 },
  ][index % 4];
}

function SettingsChip(props: {
  icon: "cpu" | "brain" | "shield";
  label: string;
  testID: string;
  tone?: string;
  active: boolean;
  onPress: () => void;
}) {
  return (
    <Pressable
      role="button"
      testID={props.testID}
      label={props.label}
      onPress={props.onPress}
      style={{
        minHeight: 0,
        minWidth: 0,
        height: 26,
        flexDirection: "row",
        alignItems: "center",
        gap: 5,
        paddingHorizontal: 8,
        borderRadius: 7,
        backgroundColor: props.active ? palette.surface3 : "transparent",
        borderWidth: 1,
        borderColor: props.active ? palette.lineStrong : palette.line,
      }}
      hoverStyle={{ backgroundColor: palette.surface3 }}
    >
      <Icon name={props.icon} size={11} color={props.tone ?? palette.text2} />
      <T
        style={{
          maxWidth: 160,
          fontSize: 8.5,
          color: props.tone ?? palette.text2,
        }}
        numberOfLines={1}
      >
        {props.label}
      </T>
      <Icon name="chevron-down" size={9} color={palette.text3} />
    </Pressable>
  );
}

function PickerHeader(props: {
  icon: string;
  title: string;
  subtitle: string;
  badge: string;
  soft: string;
  tone: string;
  onClose: () => void;
}) {
  return (
    <View
      style={{
        flexDirection: "row",
        alignItems: "center",
        gap: 10,
        paddingHorizontal: 14,
        paddingVertical: 12,
      }}
    >
      <View
        style={{
          width: 30,
          height: 30,
          borderRadius: 8,
          alignItems: "center",
          justifyContent: "center",
          backgroundColor: props.soft,
          flexShrink: 0,
        }}
      >
        <Icon name={props.icon} size={15} color={props.tone} />
      </View>
      <View style={{ flex: 1, gap: 1 }}>
        <T style={{ fontSize: 13, fontWeight: 600 }}>{props.title}</T>
        <T style={{ fontSize: 10.5, color: palette.text3 }} numberOfLines={1}>
          {props.subtitle}
        </T>
      </View>
      <View
        style={{
          paddingHorizontal: 6,
          paddingVertical: 2,
          borderRadius: 4,
          backgroundColor: palette.surface3,
        }}
      >
        <Mono style={{ fontSize: 9, color: palette.text3 }}>{props.badge}</Mono>
      </View>
      <Pressable
        testID="bot-picker-close"
        role="button"
        label="关闭设置面板"
        onPress={props.onClose}
        style={{ minHeight: 0, minWidth: 0, width: 20, height: 20, alignItems: "center", justifyContent: "center" }}
      >
        <Icon name="x" size={13} color={palette.text3} />
      </Pressable>
    </View>
  );
}

function PickerFooter(props: {
  label: string;
  onReset: () => void;
  onClose: () => void;
}) {
  return (
    <View>
      <View style={{ height: 1, backgroundColor: palette.line }} />
      <View
        style={{
          flexDirection: "row",
          alignItems: "center",
          gap: 8,
          paddingHorizontal: 14,
          paddingVertical: 10,
        }}
      >
        <Pressable
          testID="bot-picker-reset"
          role="button"
          label="恢复默认"
          onPress={props.onReset}
          style={{
            minHeight: 0,
            minWidth: 0,
            width: 32,
            height: 32,
            borderRadius: 16,
            borderWidth: 1,
            borderColor: palette.line,
            backgroundColor: palette.surface2,
            alignItems: "center",
            justifyContent: "center",
          }}
        >
          <Icon name="rotate-ccw" size={14} color={palette.text2} />
        </Pressable>
        <Pressable
          testID="bot-picker-apply"
          role="button"
          label={props.label}
          onPress={props.onClose}
          style={{
            minHeight: 0,
            flex: 1,
            height: 36,
            borderRadius: 8,
            borderWidth: 1,
            borderColor: palette.lineStrong,
            backgroundColor: palette.surface3,
            alignItems: "center",
            justifyContent: "center",
          }}
          hoverStyle={{ backgroundColor: palette.surface2 }}
        >
          <T style={{ fontSize: 12, fontWeight: 600 }}>{props.label}</T>
        </Pressable>
      </View>
    </View>
  );
}

function PickerRow(props: {
  label: string;
  detail: string;
  badge?: string;
  selected: boolean;
  dot?: string;
  testID?: string;
  onPress: () => void;
}) {
  return (
    <Pressable
      testID={props.testID}
      role="button"
      label={props.label}
      selected={props.selected}
      onPress={props.onPress}
      style={{
        minHeight: 0,
        width: "100%",
        height: 40,
        flexDirection: "row",
        alignItems: "center",
        gap: 8,
        paddingHorizontal: 9,
        paddingVertical: 8,
        borderRadius: 8,
        backgroundColor: props.selected ? palette.surface3 : "transparent",
      }}
      hoverStyle={{ backgroundColor: palette.surface3 }}
    >
      {props.dot ? <StatusDot color={props.dot} size={8} /> : null}
      <View style={{ flex: 1, gap: 1 }}>
        <T style={{ fontSize: 12.5, fontWeight: props.selected ? 600 : 400 }}>
          {props.label}
        </T>
        <T style={{ fontSize: 9.5, color: palette.text3 }} numberOfLines={1}>
          {props.detail}
        </T>
      </View>
      {props.badge ? (
        <View
          style={{
            paddingHorizontal: 5,
            paddingVertical: 1,
            borderRadius: 4,
            backgroundColor: palette.surface,
          }}
        >
          <T style={{ fontSize: 9, color: palette.text3 }}>{props.badge}</T>
        </View>
      ) : null}
      {props.selected ? <Icon name="check" size={12} color={palette.accent} /> : null}
    </Pressable>
  );
}

function EffortBars(props: { bars: number; large?: boolean }) {
  const heights = props.large ? [8, 12, 16, 20] : [7, 10, 13, 16];
  return (
    <View
      style={{
        flexDirection: "row",
        alignItems: "flex-end",
        gap: props.large ? 3 : 2,
      }}
    >
      {heights.map((height, index) => (
        <View
          style={{
            width: props.large ? 5 : 4,
            height,
            borderRadius: 1,
            backgroundColor: index < props.bars ? palette.accent : palette.surface3,
          }}
        />
      ))}
    </View>
  );
}

function ProviderRow(props: {
  providers: ProviderGroup[];
  providerId: string;
  open: boolean;
  onToggle: () => void;
}) {
  const provider = () =>
    props.providers.find((item) => item.id === props.providerId) ?? props.providers[0] ?? null;
  const index = () => {
    const current = provider();
    return current ? props.providers.indexOf(current) : 0;
  };
  return (
    <Pressable
      testID="bot-provider-toggle"
      role="button"
      label={provider() ? `切换 Provider，当前 ${provider()!.name}` : "选择 Provider"}
      onPress={props.onToggle}
      style={{
        minHeight: 0,
        height: 42,
        flexDirection: "row",
        alignItems: "center",
        gap: 9,
        paddingHorizontal: 10,
        borderRadius: 8,
        borderWidth: 1,
        borderColor: palette.line,
        backgroundColor: palette.surface2,
      }}
      hoverStyle={{ backgroundColor: palette.surface3 }}
    >
      <View
        style={{
          width: 24,
          height: 24,
          borderRadius: 6,
          alignItems: "center",
          justifyContent: "center",
          backgroundColor: provider() ? providerTone(index()).background : palette.surface3,
          flexShrink: 0,
        }}
      >
        <T
          style={{
            fontSize: 11,
            fontWeight: 600,
            color: provider() ? providerTone(index()).color : palette.text3,
          }}
        >
          {provider() ? providerInitial(provider()!.name) : "?"}
        </T>
      </View>
      <View style={{ flex: 1, gap: 1 }}>
        <T style={{ fontSize: 12, fontWeight: 600 }}>
          {provider() ? provider()!.name : "还没有配置 Provider"}
        </T>
        <T style={{ fontSize: 9.5, color: palette.text3 }}>
          {provider() ? `${provider()!.models.length} 个模型` : "在设置 → 模型网关中添加"}
        </T>
      </View>
      <Icon name={props.open ? "chevron-up" : "chevron-down"} size={12} color={palette.text3} />
    </Pressable>
  );
}

function ProviderMenu(props: {
  providers: ProviderGroup[];
  providerId: string;
  onSelect: (providerId: string) => void;
}) {
  return (
    <View style={{ gap: 2, paddingHorizontal: 6, paddingVertical: 4 }}>
      {props.providers.map((provider, index) => (
        <Pressable
          key={provider.id}
          testID={`bot-provider-${provider.id}`}
          role="button"
          label={provider.name}
          selected={provider.id === props.providerId}
          onPress={() => props.onSelect(provider.id)}
          style={{
            minHeight: 0,
            height: 40,
            flexDirection: "row",
            alignItems: "center",
            gap: 9,
            paddingHorizontal: 9,
            borderRadius: 8,
            backgroundColor: provider.id === props.providerId ? palette.surface3 : "transparent",
          }}
          hoverStyle={{ backgroundColor: palette.surface3 }}
        >
          <View
            style={{
              width: 24,
              height: 24,
              borderRadius: 6,
              alignItems: "center",
              justifyContent: "center",
              backgroundColor: providerTone(index).background,
            }}
          >
            <T style={{ fontSize: 11, fontWeight: 600, color: providerTone(index).color }}>
              {providerInitial(provider.name)}
            </T>
          </View>
          <View style={{ flex: 1, gap: 1 }}>
            <T style={{ fontSize: 12, fontWeight: 600 }}>{provider.name}</T>
            <T style={{ fontSize: 9.5, color: palette.text3 }}>{`${provider.models.length} 个模型`}</T>
          </View>
          {provider.id === props.providerId ? (
            <Icon name="check" size={12} color={palette.accent} />
          ) : null}
        </Pressable>
      ))}
    </View>
  );
}

function ModelPanel(props: {
  bot: Bot;
  scope: ModelScope;
  query: string;
  providers: ProviderGroup[];
  providerId: string;
  providerOpen: boolean;
  followRouter: boolean;
  onScope: (scope: ModelScope) => void;
  onQuery: (query: string) => void;
  onProviderOpen: (open: boolean) => void;
  onProvider: (providerId: string) => void;
  onFollow: (follow: boolean) => void;
  onModel: (value: string) => void;
  onEffort: () => void;
  effortLabel: string;
  effortBars: number;
  effortAvailable: boolean;
}) {
  const provider = () =>
    props.providers.find((item) => item.id === props.providerId) ?? props.providers[0] ?? null;
  const models = () => {
    const current = provider();
    if (!current) return [];
    const query = props.query.trim().toLowerCase();
    if (!query) return current.models;
    return current.models.filter(
      (model) =>
        model.id.toLowerCase().includes(query) || model.name.toLowerCase().includes(query),
    );
  };
  const selected = () => {
    if (props.scope === "worker") {
      const ref = props.bot.worker_model ?? "";
      return { provider: providerIdForRef(ref, props.providers), model: selectedModelId(ref) };
    }
    const ref = props.bot.model ?? "";
    return { provider: providerIdForRef(ref, props.providers), model: selectedModelId(ref) };
  };

  return (
    <View>
      <View style={{ paddingHorizontal: 14, paddingVertical: 8 }}>
        <View
          style={{
            height: 32,
            flexDirection: "row",
            alignItems: "center",
            gap: 3,
            padding: 3,
            borderRadius: 8,
            backgroundColor: palette.surface2,
          }}
        >
          {(["router", "worker"] as const).map((scope) => {
            const active = props.scope === scope;
            return (
              <Pressable
                testID={`bot-model-scope-${scope}`}
                role="tab"
                selected={active}
                label={scope === "router" ? "Router 模型" : "Worker 模型"}
                onPress={() => props.onScope(scope)}
                style={{
                  minHeight: 0,
                  minWidth: 0,
                  flex: 1,
                  height: 26,
                  borderRadius: 6,
                  alignItems: "center",
                  justifyContent: "center",
                  backgroundColor: active ? palette.surface3 : "transparent",
                  borderWidth: active ? 1 : 0,
                  borderColor: palette.lineStrong,
                }}
              >
                <T
                  style={{
                    fontSize: 11,
                    fontWeight: active ? 600 : 400,
                    color: active ? palette.text : palette.text2,
                  }}
                >
                  {scope === "router" ? "Router 模型" : "Worker 模型"}
                </T>
              </Pressable>
            );
          })}
        </View>
      </View>
      {props.scope === "worker" ? (
        <View style={{ paddingHorizontal: 14, paddingBottom: 4 }}>
          <Pressable
            testID="bot-worker-follow"
            role="button"
            selected={props.followRouter}
            label="跟随 Router"
            onPress={() => props.onFollow(!props.followRouter)}
            style={{
              minHeight: 0,
              height: 44,
              flexDirection: "row",
              alignItems: "center",
              gap: 9,
              paddingHorizontal: 10,
              paddingVertical: 8,
              borderRadius: 8,
              borderWidth: 1,
              borderColor: palette.line,
              backgroundColor: palette.surface2,
            }}
            hoverStyle={{ backgroundColor: palette.surface3 }}
          >
            <View
              style={{
                width: 26,
                height: 26,
                borderRadius: 7,
                alignItems: "center",
                justifyContent: "center",
                backgroundColor: palette.surface3,
                flexShrink: 0,
              }}
            >
              <Icon name="git-branch" size={13} color={palette.text2} />
            </View>
            <View style={{ flex: 1, gap: 1 }}>
              <T style={{ fontSize: 12, fontWeight: 600 }}>跟随 Router</T>
              <T style={{ fontSize: 9.5, color: palette.text3 }}>
                Worker 使用 Router 的模型
              </T>
            </View>
            <View
              style={{
                width: 34,
                height: 18,
                borderRadius: 9,
                paddingHorizontal: 2,
                borderWidth: 1,
                borderColor: palette.line,
                backgroundColor: props.followRouter ? palette.accent : palette.surface3,
                alignItems: props.followRouter ? "flex-end" : "flex-start",
              }}
            >
              <View
                style={{
                  width: 14,
                  height: 14,
                  borderRadius: 7,
                  backgroundColor: props.followRouter ? palette.accentInk : palette.text3,
                }}
              />
            </View>
          </Pressable>
        </View>
      ) : null}
      {props.scope === "worker" && props.followRouter ? (
        <View style={{ paddingHorizontal: 14, paddingVertical: 8 }}>
          <T style={{ fontSize: 10.5, color: palette.text3 }}>
            {`Worker 将使用 Router 的模型：${modelTail(props.bot.model)}`}
          </T>
        </View>
      ) : (
        <>
          <View style={{ paddingHorizontal: 14, paddingVertical: 4 }}>
            <ProviderRow
              providers={props.providers}
              providerId={props.providerId}
              open={props.providerOpen}
              onToggle={() => props.onProviderOpen(!props.providerOpen)}
            />
          </View>
          {props.providerOpen ? (
            <Scroll style={{ maxHeight: 190 }}>
              <ProviderMenu
                providers={props.providers}
                providerId={props.providerId}
                onSelect={props.onProvider}
              />
            </Scroll>
          ) : (
            <>
              <View
                style={{
                  flexDirection: "row",
                  alignItems: "center",
                  gap: 8,
                  paddingHorizontal: 14,
                  paddingVertical: 8,
                }}
              >
                <T style={{ fontSize: 10.5, color: palette.text3 }}>模型</T>
                <View
                  style={{
                    flex: 1,
                    height: 30,
                    flexDirection: "row",
                    alignItems: "center",
                    gap: 6,
                    paddingHorizontal: 8,
                    borderRadius: 8,
                    borderWidth: 1,
                    borderColor: palette.line,
                    backgroundColor: palette.surface2,
                  }}
                >
                  <Icon name="search" size={12} color={palette.text3} />
                  <Input
                    testID="bot-model-search"
                    value={props.query}
                    onChange={(event) => props.onQuery(event.value.slice(0, 80))}
                    placeholder={props.scope === "worker" ? "搜索 Worker 模型..." : "搜索模型..."}
                    maxLength={80}
                    accessibilityLabel="搜索模型"
                    style={{
                      flex: 1,
                      minHeight: 0,
                      backgroundColor: "transparent",
                      borderWidth: 0,
                      color: palette.text,
                      fontSize: 11,
                      paddingHorizontal: 0,
                      placeholderColor: palette.text3,
                      caretColor: palette.accent,
                    }}
                  />
                </View>
              </View>
              <Scroll style={{ maxHeight: 196 }}>
                <View style={{ gap: 2, paddingHorizontal: 6, paddingVertical: 4 }}>
                  {models().map((model) => {
                    const ref = provider() ? modelRef(provider()!.id, model.id) : model.id;
                    const current = selected();
                    const isSelected =
                      current.provider === provider()?.id && current.model === model.id;
                    return (
                      <PickerRow
                        key={model.id}
                        testID={`bot-model-${model.id}`}
                        label={model.name || model.id}
                        detail={`${provider()?.name ?? "Provider"} · 当前模型`}
                        badge={model.vision ? "视觉" : undefined}
                        selected={isSelected}
                        onPress={() => props.onModel(ref)}
                      />
                    );
                  })}
                  {models().length === 0 ? (
                    <T style={{ fontSize: 10.5, color: palette.text3, padding: 8 }}>
                      {props.providers.length ? "该 Provider 下还没有模型" : "还没有配置 Provider"}
                    </T>
                  ) : null}
                </View>
              </Scroll>
              {props.scope === "router" && props.effortAvailable ? (
                <Pressable
                  testID="bot-model-effort-open"
                  role="button"
                  label="打开思考强度"
                  onPress={props.onEffort}
                  style={{
                    minHeight: 0,
                    flexDirection: "row",
                    alignItems: "center",
                    gap: 8,
                    paddingHorizontal: 14,
                    paddingVertical: 10,
                  }}
                  hoverStyle={{ backgroundColor: palette.surface2 }}
                >
                  <View style={{ flex: 1, flexDirection: "row", alignItems: "center", gap: 6 }}>
                    <T style={{ fontSize: 10.5, color: palette.text3 }}>思考强度</T>
                    <T style={{ fontSize: 10.5 }}>{props.effortLabel}</T>
                    <EffortBars bars={props.effortBars} />
                  </View>
                  <View
                    style={{
                      paddingHorizontal: 5,
                      paddingVertical: 1,
                      borderRadius: 4,
                      backgroundColor: palette.surface3,
                    }}
                  >
                    <Mono style={{ fontSize: 9, color: palette.text3 }}>Ctrl+T</Mono>
                  </View>
                  <Icon name="chevron-right" size={12} color={palette.text3} />
                </Pressable>
              ) : null}
            </>
          )}
        </>
      )}
    </View>
  );
}

function EffortPanel(props: {
  effort: ReasoningEffort | null | undefined;
  levels: ReasoningEffort[];
  defaultLevel: ReasoningEffort | null;
  ignition: { x: number; opacity: number; hues: [string, string, string] } | null;
  onSelect: (value: EffortValue) => void;
  onIgnite: (hues: [string, string, string], label: string) => void;
}) {
  const options = () => {
    const defaultDesc = props.defaultLevel
      ? `模型默认：${EFFORT_META[props.defaultLevel].label}`
      : DEFAULT_EFFORT_META.desc;
    return [
      { value: "default" as EffortValue, ...DEFAULT_EFFORT_META, desc: defaultDesc },
      ...props.levels.map((level) => ({
        value: level as EffortValue,
        ...EFFORT_META[level],
      })),
    ];
  };
  const current = () => {
    if (props.effort && props.levels.includes(props.effort)) {
      return EFFORT_META[props.effort];
    }
    return options()[0];
  };

  function select(value: EffortValue) {
    const level = options().find((item) => item.value === value) ?? options()[0];
    props.onSelect(value);
    if (level.bars > 0) props.onIgnite(level.hues, level.label);
  }

  return (
    <View>
      <View
        style={{
          position: "relative",
          overflow: "hidden",
          paddingHorizontal: 14,
          paddingVertical: 14,
          gap: 4,
        }}
      >
        {props.ignition ? (
          <View
            style={{
              position: "absolute",
              left: 0,
              right: 0,
              top: 0,
              bottom: 0,
              backgroundColor: props.ignition.hues[0],
              opacity: props.ignition.opacity * 0.45,
            }}
          />
        ) : null}
        {props.ignition ? (
          <View
            style={{
              position: "absolute",
              left: props.ignition.x,
              top: 0,
              bottom: 0,
              width: 140,
              flexDirection: "row",
              opacity: props.ignition.opacity,
              zIndex: 2,
            }}
          >
            {props.ignition.hues.map((hue) => (
              <View style={{ flex: 1, backgroundColor: hue }} />
            ))}
          </View>
        ) : null}
        <View style={{ gap: 4, zIndex: 1 }}>
          <T style={{ fontSize: 10.5, color: palette.text3 }}>当前强度</T>
          <View style={{ flexDirection: "row", alignItems: "flex-end", gap: 8 }}>
            <T style={{ fontSize: 22, fontWeight: 700, color: palette.accent, width: 12 }}>
              {current().bars > 0 ? "›" : " "}
            </T>
            <T style={{ fontSize: 22, fontWeight: 600 }}>{current().label}</T>
            <View
              style={{
                paddingHorizontal: 6,
                paddingVertical: 2,
                borderRadius: 5,
                backgroundColor:
                  current().bars >= 4
                    ? palette.accentSoft
                    : current().bars >= 3
                      ? palette.blueSoft
                      : current().bars >= 1
                        ? palette.greenSoft
                        : palette.surface3,
              }}
            >
              <T
                style={{
                  fontSize: 9.5,
                  color:
                    current().bars >= 4
                      ? palette.accent
                      : current().bars >= 3
                        ? palette.blue
                        : current().bars >= 1
                          ? palette.green
                          : palette.text3,
                }}
              >
                {current().badge}
              </T>
            </View>
            <View style={{ flex: 1 }} />
            <EffortBars bars={current().bars} large />
          </View>
          <T style={{ fontSize: 10.5, color: palette.text3 }}>{current().desc}</T>
        </View>
      </View>
      <View style={{ height: 1, backgroundColor: palette.line }} />
      <View style={{ gap: 2, paddingHorizontal: 6, paddingVertical: 6 }}>
        {options().map((level) => {
          const selected = level.value === (props.effort ?? "default");
          return (
            <Pressable
              key={level.value}
              testID={`bot-effort-${level.value}`}
              role="button"
              label={level.label}
              selected={selected}
              onPress={() => select(level.value)}
              style={{
                minHeight: 0,
                height: 48,
                flexDirection: "row",
                alignItems: "center",
                gap: 8,
                paddingHorizontal: 10,
                paddingVertical: 8,
                borderRadius: 8,
                backgroundColor: selected ? palette.surface3 : "transparent",
              }}
              hoverStyle={{ backgroundColor: palette.surface3 }}
            >
              {selected ? (
                <View
                  style={{
                    position: "absolute",
                    left: 0,
                    top: 8,
                    width: 2,
                    height: 32,
                    borderRadius: 1,
                    backgroundColor: palette.accent,
                  }}
                />
              ) : null}
              <View style={{ flex: 1, gap: 2 }}>
                <T style={{ fontSize: 12.5, fontWeight: selected ? 600 : 400 }}>
                  {level.label}
                </T>
                <T style={{ fontSize: 9.5, color: palette.text3 }}>{level.desc}</T>
              </View>
              <EffortBars bars={level.bars} />
              {selected ? <Icon name="check" size={13} color={palette.accent} /> : null}
            </Pressable>
          );
        })}
      </View>
    </View>
  );
}

function PermissionPanel(props: {
  mode: ApprovalMode;
  onSelect: (mode: ApprovalMode) => void;
}) {
  return (
    <View>
      <View style={{ gap: 6, paddingHorizontal: 14, paddingVertical: 10 }}>
        {APPROVAL_OPTIONS.map((option) => {
          const selected = option.value === props.mode;
          const tone =
            option.value === "confirm"
              ? palette.accent
              : option.value === "full_access"
                ? palette.green
                : palette.blue;
          return (
            <Pressable
              key={option.value}
              testID={`bot-permission-${option.value}`}
              role="button"
              label={option.name}
              selected={selected}
              onPress={() => props.onSelect(option.value)}
              style={{
                minHeight: 0,
                height: 64,
                flexDirection: "row",
                alignItems: "center",
                gap: 10,
                paddingHorizontal: 12,
                paddingVertical: 10,
                borderRadius: 10,
                borderWidth: 1,
                borderColor: selected ? palette.lineStrong : palette.line,
                backgroundColor: selected ? palette.surface3 : palette.surface2,
              }}
              hoverStyle={{ backgroundColor: palette.surface3 }}
            >
              <StatusDot color={tone} size={8} />
              <View style={{ flex: 1, gap: 2 }}>
                <View style={{ flexDirection: "row", alignItems: "center", gap: 6 }}>
                  <T style={{ fontSize: 12.5, fontWeight: 600 }}>{option.name}</T>
                  {option.value === "autonomous" ? (
                    <View
                      style={{
                        paddingHorizontal: 5,
                        paddingVertical: 1,
                        borderRadius: 4,
                        backgroundColor: palette.accentSoft,
                      }}
                    >
                      <T style={{ fontSize: 9, color: palette.accent }}>推荐</T>
                    </View>
                  ) : null}
                </View>
                <T style={{ fontSize: 9.5, color: palette.text3 }}>{option.desc}</T>
              </View>
              {selected ? <Icon name="check" size={13} color={palette.accent} /> : null}
            </Pressable>
          );
        })}
      </View>
      <View
        style={{
          flexDirection: "row",
          alignItems: "center",
          gap: 7,
          paddingHorizontal: 14,
          paddingVertical: 8,
        }}
      >
        <Icon name="shield-alert" size={13} color={palette.accent} />
        <T style={{ flex: 1, fontSize: 10, color: palette.text3 }}>
          高风险动作始终需要确认；完全访问仅限工作区。
        </T>
      </View>
    </View>
  );
}

export function BotControls(props: {
  bot: Bot | null;
  busy: boolean;
  picker: PickerKind | null;
  providers: ProviderGroup[];
  scope: ModelScope;
  query: string;
  routerProvider: string | null;
  workerProvider: string | null;
  providerOpen: boolean;
  effortIgnition: { x: number; opacity: number; hues: [string, string, string] } | null;
  onScope: (scope: ModelScope) => void;
  onQuery: (query: string) => void;
  onRouterProvider: (providerId: string) => void;
  onWorkerProvider: (providerId: string) => void;
  onProviderOpen: (open: boolean) => void;
  onEffortIgnite: (hues: [string, string, string], label: string) => void;
  onPicker: (picker: PickerKind | null) => void;
  onPatch: (patch: BotPatch) => void;
}) {
  if (!props.bot) return null;

  const routerProviderId = () =>
    props.routerProvider ??
    providerIdForRef(props.bot!.model, props.providers) ??
    props.providers[0]?.id ??
    "";
  const workerProviderId = () =>
    props.workerProvider ??
    providerIdForRef(props.bot!.worker_model, props.providers) ??
    routerProviderId();

  const modelForRef = (reference: string | null | undefined) => {
    const provider = props.providers.find(
      (item) => item.id === providerIdForRef(reference, props.providers),
    );
    const modelId = selectedModelId(reference);
    return provider?.models.find((model) => model.id === modelId) ?? null;
  };
  const routerModel = () => modelForRef(props.bot!.model);
  const effortLevels = () => routerModel()?.reasoning_levels ?? [];
  const effortAvailable = () => Boolean(routerModel()?.reasoning) || effortLevels().length > 0;
  const effortDefault = () => routerModel()?.default_reasoning_level ?? null;
  const currentEffort = () => props.bot!.reasoning_effort as ReasoningEffort | null | undefined;
  const currentEffortMeta = () => {
    const effort = currentEffort();
    return effort && effortLevels().includes(effort) ? EFFORT_META[effort] : DEFAULT_EFFORT_META;
  };

  const close = () => props.onPicker(null);

  const reset = () => {
    if (props.picker === "model") {
      if (props.scope === "worker") {
        props.onPatch({ worker_model: "" });
      } else {
        props.onPatch({ model: "" });
      }
    } else if (props.picker === "effort") {
      props.onPatch({ reasoning_effort: "" });
    } else if (props.picker === "approval") {
      props.onPatch({ approval_mode: "autonomous" });
    }
  };

  return (
    <View testID="bot-controls" style={{ position: "relative", gap: 6, zIndex: 40 }}>
      {props.picker ? (
        <View
          testID="bot-picker"
          style={{
            position: "absolute",
            right: 0,
            bottom: 32,
            width: 400,
            zIndex: 40,
            backgroundColor: palette.surface,
            borderWidth: 1,
            borderColor: palette.lineStrong,
            borderRadius: 14,
            boxShadow: "0 -12px 36px #000000B3",
            overflow: "hidden",
          }}
        >
          <PickerHeader
            icon={props.picker === "model" ? "cpu" : props.picker === "effort" ? "brain" : "shield"}
            title={
              props.picker === "model"
                ? "模型与运行"
                : props.picker === "effort"
                  ? "思考强度"
                  : "权限模式"
            }
            subtitle={
              props.picker === "model"
                ? `${props.bot.name} · Router 与 Worker 模型`
                : props.picker === "effort"
                  ? `${props.bot.name} · 仅影响后续对话`
                  : `${props.bot.name} · 高风险动作始终确认`
            }
            badge={props.picker === "model" ? "API" : props.picker === "effort" ? "Ctrl+T" : "策略"}
            soft={props.picker === "approval" ? palette.greenSoft : palette.accentSoft}
            tone={props.picker === "approval" ? palette.green : palette.accent}
            onClose={close}
          />
          <View style={{ height: 1, backgroundColor: palette.line }} />
          {props.picker === "model" ? (
            <ModelPanel
              bot={props.bot}
              scope={props.scope}
              query={props.query}
              providers={props.providers}
              providerId={props.scope === "router" ? routerProviderId() : workerProviderId()}
              providerOpen={props.providerOpen}
              followRouter={!props.bot.worker_model}
              onScope={(scope) => {
                props.onScope(scope);
                props.onQuery("");
                props.onProviderOpen(false);
              }}
              onQuery={props.onQuery}
              onProviderOpen={props.onProviderOpen}
              onProvider={(providerId) => {
                if (props.scope === "router") {
                  props.onRouterProvider(providerId);
                } else {
                  props.onWorkerProvider(providerId);
                }
                props.onQuery("");
                props.onProviderOpen(false);
              }}
              onFollow={(follow) => {
                if (follow) {
                  props.onPatch({ worker_model: "" });
                } else {
                  const provider =
                    props.providers.find((item) => item.id === workerProviderId()) ??
                    props.providers[0];
                  const model = provider?.models[0];
                  if (provider) props.onWorkerProvider(provider.id);
                  props.onPatch({
                    worker_model: model ? modelRef(provider!.id, model.id) : "worker",
                  });
                }
              }}
              onModel={(value) => {
                if (props.scope === "router") {
                  const levels = modelForRef(value)?.reasoning_levels ?? [];
                  const clamped = clampEffort(currentEffort(), levels);
                  props.onPatch({
                    model: value,
                    ...(clamped === null ? {} : { reasoning_effort: clamped }),
                  });
                } else {
                  props.onPatch({ worker_model: value });
                }
              }}
              onEffort={() => {
                props.onProviderOpen(false);
                props.onPicker("effort");
              }}
              effortLabel={effortLabel(currentEffort(), effortLevels())}
              effortBars={currentEffortMeta().bars}
              effortAvailable={effortAvailable()}
            />
          ) : props.picker === "effort" ? (
            <EffortPanel
              effort={props.bot.reasoning_effort as ReasoningEffort | null | undefined}
              levels={effortLevels()}
              defaultLevel={effortDefault()}
              ignition={props.effortIgnition}
              onIgnite={props.onEffortIgnite}
              onSelect={(value) =>
                props.onPatch({
                  reasoning_effort: value === "default" ? "" : value,
                })
              }
            />
          ) : (
            <PermissionPanel
              mode={
                props.bot.approval_mode === "confirm"
                  ? "confirm"
                  : props.bot.approval_mode === "full_access"
                    ? "full_access"
                    : "autonomous"
              }
              onSelect={(mode) => props.onPatch({ approval_mode: mode })}
            />
          )}
          <PickerFooter
            label={
              props.picker === "model"
                ? "选择模型"
                : props.picker === "effort"
                  ? "应用思考强度"
                  : "应用权限模式"
            }
            onReset={reset}
            onClose={close}
          />
        </View>
      ) : null}
      <View style={{ flexDirection: "row", alignItems: "center", gap: 5 }}>
        <SettingsChip
          icon="cpu"
          testID="bot-control-model"
          label={modelTail(props.bot.model)}
          tone={props.bot.model?.includes("/") ? undefined : palette.accent}
          active={props.picker === "model"}
          onPress={() => {
            props.onProviderOpen(false);
            props.onPicker(props.picker === "model" ? null : "model");
          }}
        />
        {effortAvailable() ? (
          <SettingsChip
            icon="brain"
            testID="bot-control-effort"
            label={`思考 ${effortLabel(currentEffort(), effortLevels())}`}
            active={props.picker === "effort"}
            onPress={() => props.onPicker(props.picker === "effort" ? null : "effort")}
          />
        ) : null}
        <SettingsChip
          icon="shield"
          testID="bot-control-approval"
          label={approvalLabel(
            props.bot.approval_mode === "confirm"
              ? "confirm"
              : props.bot.approval_mode === "full_access"
                ? "full_access"
                : "autonomous",
          )}
          tone={approvalTone(
            props.bot.approval_mode === "confirm"
              ? "confirm"
              : props.bot.approval_mode === "full_access"
                ? "full_access"
                : "autonomous",
          )}
          active={props.picker === "approval"}
          onPress={() => props.onPicker(props.picker === "approval" ? null : "approval")}
        />
        {props.busy ? (
          <T style={{ fontSize: 9, color: palette.text3 }}>保存中…</T>
        ) : null}
      </View>
    </View>
  );
}
