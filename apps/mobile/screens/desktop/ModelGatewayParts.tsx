// Shared visual pieces for the model gateway screens. Kept separate so the
// overview, provider detail and add flow use one set of input styles.

import { Input } from "nsh/base";
import { Scroll, View, type JSX } from "nsh";
import { Icon } from "../../components/icons";
import { Button, Mono, Pressable, T, Toggle } from "../../components/design";
import { fontSize, palette, radius } from "../../theme";
import type { ModelSpec } from "../../lib/modelGateway";

export const inputStyle = {
  height: 32,
  backgroundColor: palette.surface2,
  borderWidth: 1,
  borderColor: palette.line,
  borderRadius: radius.sm,
  color: palette.text,
  fontSize: 9,
  paddingHorizontal: 9,
  placeholderColor: palette.text3,
  caretColor: palette.accent,
};

export function Card(props: {
  title: string;
  note?: string;
  right?: JSX.Element;
  children?: JSX.Element;
  maxWidth?: number;
}) {
  return (
    <View
      style={{
        width: "100%",
        maxWidth: props.maxWidth ?? 852,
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

export function FormField(props: {
  label: string;
  hint?: string;
  children?: JSX.Element;
  flex?: number;
}) {
  return (
    <View style={{ flex: props.flex ?? 1, minWidth: 0, gap: 4 }}>
      <T style={{ fontSize: 8, color: palette.text2, fontWeight: 500 }}>{props.label}</T>
      {props.children}
      {props.hint ? (
        <T style={{ fontSize: 7, color: palette.text3, numberOfLines: 1 }}>{props.hint}</T>
      ) : null}
    </View>
  );
}

export function TextInput(props: {
  value: string;
  onChange: (value: string) => void;
  placeholder?: string;
  label: string;
  testID?: string;
  flex?: number;
  maxLength?: number;
  mono?: boolean;
}) {
  return (
    <View style={{ flex: props.flex ?? 1, minWidth: 0 }}>
      <Input
        testID={props.testID}
        value={props.value}
        onChange={(event) => props.onChange(event.value)}
        placeholder={props.placeholder}
        maxLength={props.maxLength ?? 400}
        accessibilityLabel={props.label}
        style={{
          ...inputStyle,
          fontFamily: props.mono ? "monospace" : undefined,
        }}
      />
    </View>
  );
}

export function NumberInput(props: {
  value: string;
  onChange: (value: string) => void;
  placeholder?: string;
  label: string;
  testID?: string;
  flex?: number;
}) {
  return (
    <View style={{ flex: props.flex ?? 1, minWidth: 0 }}>
      <Input
        testID={props.testID}
        value={props.value}
        onChange={(event) => props.onChange(event.value.replace(/[^0-9]/g, ""))}
        placeholder={props.placeholder}
        keyboardType="number-pad"
        maxLength={10}
        accessibilityLabel={props.label}
        style={inputStyle}
      />
    </View>
  );
}

export function Notice(props: {
  text: string;
  tone?: "info" | "success" | "warning" | "error";
  action?: JSX.Element;
}) {
  const tone = props.tone ?? "info";
  const color =
    tone === "success"
      ? palette.green
      : tone === "warning"
        ? palette.accent
        : tone === "error"
          ? palette.red
          : palette.text3;
  const background =
    tone === "success"
      ? palette.greenSoft
      : tone === "error"
        ? palette.redSoft
        : tone === "warning"
          ? palette.accentSoft
          : palette.surface2;
  return (
    <View
      style={{
        flexDirection: "row",
        alignItems: "center",
        gap: 7,
        paddingHorizontal: 10,
        paddingVertical: 8,
        borderRadius: 8,
        backgroundColor: background,
        borderWidth: 1,
        borderColor: palette.line,
      }}
    >
      <Icon
        name={
          tone === "success"
            ? "circle-check"
            : tone === "error"
              ? "circle-alert"
              : tone === "warning"
                ? "triangle-alert"
                : "info"
        }
        size={11}
        color={color}
      />
      <T style={{ flex: 1, fontSize: fontSize.caption, color: palette.text2 }}>{props.text}</T>
      {props.action}
    </View>
  );
}

export function CapabilityMark(props: { value: boolean }) {
  return (
    <Icon
      name={props.value ? "check" : "circle-x"}
      size={10}
      color={props.value ? palette.green : palette.text3}
    />
  );
}

export function CapabilityToggles(props: {
  model: ModelSpec;
  onChange: (patch: Partial<ModelSpec["capabilities"]>) => void;
}) {
  const rows: Array<{ key: keyof ModelSpec["capabilities"]; label: string }> = [
    { key: "tool_calls", label: "工具" },
    { key: "vision", label: "视觉" },
    { key: "reasoning", label: "推理" },
    { key: "json_mode", label: "JSON" },
    { key: "embeddings", label: "嵌入" },
  ];
  return (
    <View style={{ flexDirection: "row", flexWrap: "wrap", gap: 8 }}>
      {rows.map((row) => (
        <Pressable
          label={`切换 ${row.label}`}
          onPress={() => props.onChange({ [row.key]: !props.model.capabilities[row.key] })}
          style={{
            minHeight: 0,
            minWidth: 0,
            flexDirection: "row",
            alignItems: "center",
            gap: 5,
            paddingHorizontal: 8,
            height: 24,
            borderRadius: radius.sm,
            borderWidth: 1,
            borderColor: props.model.capabilities[row.key]
              ? palette.lineStrong
              : palette.line,
            backgroundColor: props.model.capabilities[row.key]
              ? palette.surface3
              : "transparent",
          }}
        >
          <T style={{ fontSize: 8, color: palette.text2 }}>{row.label}</T>
          <CapabilityMark value={props.model.capabilities[row.key]} />
        </Pressable>
      ))}
    </View>
  );
}

export function ProviderStatusDot(props: { tone: "ready" | "muted" | "warning" }) {
  return (
    <View
      style={{
        width: 7,
        height: 7,
        borderRadius: 4,
        backgroundColor:
          props.tone === "ready"
            ? palette.green
            : props.tone === "warning"
              ? palette.accent
              : palette.text3,
      }}
    />
  );
}

export function IconTextButton(props: {
  icon: "arrow-up" | "arrow-down" | "pen-line" | "trash-2" | "refresh-cw";
  label: string;
  onPress: () => void;
  tone?: string;
}) {
  return (
    <Pressable
      label={props.label}
      onPress={props.onPress}
      style={{ minHeight: 0, minWidth: 0, flexDirection: "row", alignItems: "center", gap: 3 }}
    >
      <Icon name={props.icon} size={10} color={props.tone ?? palette.text3} />
    </Pressable>
  );
}

export function KeyStatus(props: { provider: { has_key: boolean; key_source: string } }) {
  return (
    <View style={{ flexDirection: "row", alignItems: "center", gap: 5 }}>
      <Icon
        name="key-round"
        size={10}
        color={props.provider.has_key ? palette.green : palette.text3}
      />
      <T style={{ fontSize: 7.5, color: props.provider.has_key ? palette.text2 : palette.accent }}>
        {props.provider.has_key ? "密钥已配置" : "未配置密钥"}
      </T>
    </View>
  );
}

export function ConfirmButtons(props: {
  label: string;
  onCancel: () => void;
  onConfirm: () => void;
  busy?: boolean;
}) {
  return (
    <View style={{ flexDirection: "row", alignItems: "center", gap: 8 }}>
      <T style={{ flex: 1, fontSize: 8, color: palette.text3 }}>{props.label}</T>
      <Button label="取消" kind="quiet" size="sm" onPress={props.onCancel} />
      <Button
        label={props.busy ? "处理中…" : "确认"}
        kind="danger"
        size="sm"
        disabled={props.busy}
        onPress={props.onConfirm}
      />
    </View>
  );
}

export function ProviderModelsSummary(props: { models: ModelSpec[] }) {
  const enabled = props.models.filter((model) => model.enabled);
  return (
    <T style={{ fontSize: 7.5, color: palette.text3 }}>
      {`${enabled.length}/${props.models.length} 个模型启用`}
    </T>
  );
}

export function MonoText(props: { text: string; style?: Record<string, unknown> }) {
  return (
    <Mono style={{ fontSize: 7.5, color: palette.text2, ...(props.style ?? {}) }}>
      {props.text}
    </Mono>
  );
}

export function ScrollList(props: { children?: JSX.Element; maxHeight?: number }) {
  return (
    <View
      style={{
        maxHeight: props.maxHeight ?? 260,
        borderWidth: 1,
        borderColor: palette.line,
        borderRadius: radius.sm,
        backgroundColor: palette.surface2,
        overflow: "hidden",
      }}
    >
      <Scroll style={{ maxHeight: props.maxHeight ?? 260 }}>
        <View style={{ paddingVertical: 2 }}>{props.children}</View>
      </Scroll>
    </View>
  );
}
