// Design-system primitives for the SBOT cockpit. All visual values come from
// `theme.ts` (generated from packages/ui-tokens), so desktop and mobile stay
// on the same palette, type scale, radii and motion.

import { Text, View, type JSX, type PanEvent, type TextStyle, type ViewStyle } from "nsh";
import { Icon, type IconName } from "./icons";
import { fontFamily, fontSize, monoFamily, palette, radius, touchTarget } from "../theme";

type Textish = TextStyle & { children?: JSX.Element | string };

/** Body text: Inter, design text color, 11.5pt unless overridden. */
export function T(props: {
  children?: JSX.Element | string | number;
  style?: Textish;
  role?: "header" | "text" | "none";
  testID?: string;
  numberOfLines?: number;
}) {
  return (
    <Text
      role={props.role}
      testID={props.testID}
      style={{
        fontFamily,
        fontSize: fontSize.body,
        color: palette.text,
        ...(props.numberOfLines === undefined ? {} : { numberOfLines: props.numberOfLines }),
        ...(props.style ?? {}),
      }}
    >
      {props.children}
    </Text>
  );
}

/** Monospace text for identifiers, counts and timestamps. */
export function Mono(props: {
  children?: JSX.Element | string | number;
  style?: Textish;
  testID?: string;
  numberOfLines?: number;
}) {
  return (
    <Text
      testID={props.testID}
      style={{
        fontFamily: monoFamily,
        fontSize: fontSize.caption,
        color: palette.text3,
        ...(props.numberOfLines === undefined ? {} : { numberOfLines: props.numberOfLines }),
        ...(props.style ?? {}),
      }}
    >
      {props.children}
    </Text>
  );
}

export function Pressable(props: {
  onPress?: () => void;
  children?: JSX.Element;
  label?: string;
  testID?: string;
  role?: "button" | "tab" | "link" | "none";
  disabled?: boolean;
  selected?: boolean;
  style?: ViewStyle;
  hoverStyle?: ViewStyle;
  activeStyle?: ViewStyle;
  /** Hover hint used by the icon-only desktop rail (shown after the
   * platform's delay, so the rail stays compact). */
  tooltip?: JSX.Element;
  /** Native pan hooks used by the model gateway's drag-to-reorder lists. */
  onPanStart?: (event: PanEvent) => void;
  onPanEnd?: (event: PanEvent) => void;
}) {
  return (
    <View
      role={props.role ?? "button"}
      disabled={props.disabled}
      testID={props.testID}
      accessibilityLabel={props.label}
      accessibilityState={props.selected === undefined ? undefined : { selected: props.selected }}
      tooltip={props.tooltip}
      onPanStart={props.onPanStart}
      onPanEnd={props.onPanEnd}
      onPress={() => {
        if (!props.disabled && props.onPress) props.onPress();
      }}
      hoverStyle={props.hoverStyle ?? { opacity: 0.9 }}
      activeStyle={props.activeStyle ?? { opacity: 0.72 }}
      style={[
        { minHeight: touchTarget, minWidth: touchTarget, justifyContent: "center" },
        props.style ?? {},
        props.disabled ? { opacity: 0.45 } : {},
      ]}
    >
      {props.children}
    </View>
  );
}

export type ButtonKind = "primary" | "secondary" | "ghost" | "danger" | "quiet";
export type ButtonSize = "sm" | "md" | "lg";

export function Button(props: {
  label: string;
  onPress: () => void;
  kind?: ButtonKind;
  size?: ButtonSize;
  disabled?: boolean;
  testID?: string;
  icon?: IconName;
  style?: ViewStyle;
}) {
  const kind = props.kind ?? "secondary";
  const size = props.size ?? "sm";
  const height = size === "lg" ? touchTarget : size === "md" ? 36 : 28;
  const horizontal = size === "lg" ? 18 : size === "md" ? 14 : 12;
  const background =
    kind === "primary"
      ? palette.accent
      : kind === "danger"
        ? palette.redSoft
        : kind === "ghost" || kind === "quiet"
          ? "transparent"
          : palette.surface3;
  const borderColor =
    kind === "primary"
      ? palette.accent
      : kind === "danger"
        ? "#43211E"
        : kind === "ghost" || kind === "quiet"
          ? "transparent"
          : palette.lineStrong;
  const textColor =
    kind === "primary"
      ? palette.accentInk
      : kind === "danger"
        ? palette.red
        : kind === "quiet"
          ? palette.text3
          : palette.text;
  return (
    <Pressable
      testID={props.testID}
      label={props.label}
      onPress={props.onPress}
      disabled={props.disabled}
      style={{
        height,
        minHeight: height,
        paddingHorizontal: horizontal,
        borderRadius: radius.sm + 1,
        borderWidth: kind === "secondary" || kind === "danger" ? 1 : 0,
        borderColor,
        backgroundColor: background,
        flexDirection: "row",
        alignItems: "center",
        justifyContent: "center",
        gap: 6,
        alignSelf: "flex-start",
        ...(props.style ?? {}),
      }}
    >
      {props.icon ? <Icon name={props.icon} size={13} color={textColor} /> : null}
      <T
        style={{
          fontFamily,
          fontSize: size === "lg" ? fontSize.body + 1 : fontSize.body,
          fontWeight: 600,
          color: textColor,
        }}
      >
        {props.label}
      </T>
    </Pressable>
  );
}

export function IconButton(props: {
  icon: IconName;
  onPress?: () => void;
  label: string;
  testID?: string;
  size?: number;
  color?: string;
  style?: ViewStyle;
}) {
  const box = props.size ?? 16;
  return (
    <Pressable
      role="button"
      testID={props.testID}
      label={props.label}
      onPress={props.onPress}
      style={{
        width: 32,
        height: 32,
        minWidth: 32,
        minHeight: 32,
        borderRadius: radius.sm + 1,
        alignItems: "center",
        justifyContent: "center",
        ...(props.style ?? {}),
      }}
    >
      <Icon name={props.icon} size={box} color={props.color ?? palette.text2} />
    </Pressable>
  );
}

export function Badge(props: {
  label: string;
  color?: string;
  background?: string;
  mono?: boolean;
  /** Compact badges can opt into a slightly larger glyph than the default. */
  textSize?: number;
  style?: ViewStyle;
  testID?: string;
}) {
  return (
    <View
      testID={props.testID}
      style={{
        alignSelf: "flex-start",
        paddingHorizontal: 6,
        paddingVertical: 2,
        borderRadius: radius.xs + 1,
        backgroundColor: props.background ?? palette.surface3,
        ...(props.style ?? {}),
      }}
    >
      {props.mono ? (
        <Mono style={{ fontSize: props.textSize ?? fontSize.micro, color: props.color ?? palette.text2 }}>
          {props.label}
        </Mono>
      ) : (
        <T style={{ fontSize: props.textSize ?? fontSize.micro, fontWeight: 600, color: props.color ?? palette.text2 }}>
          {props.label}
        </T>
      )}
    </View>
  );
}

export function RiskBadge(props: { risk: string; style?: ViewStyle }) {
  const high = props.risk === "R3" || props.risk === "R4";
  return (
    <Badge
      label={`${props.risk}${high ? " 高风险" : " 外部副作用"}`}
      color={high ? palette.red : palette.accent}
      background={high ? palette.redSoft : palette.accentSoft}
      style={props.style}
    />
  );
}

export function StatusDot(props: { color?: string; size?: number; style?: ViewStyle }) {
  return (
    <View
      style={{
        width: props.size ?? 5,
        height: props.size ?? 5,
        borderRadius: (props.size ?? 5) / 2,
        backgroundColor: props.color ?? palette.green,
        ...(props.style ?? {}),
      }}
    />
  );
}

export function Chip(props: {
  label: string;
  active?: boolean;
  onPress?: () => void;
  count?: number;
  tone?: "default" | "accent" | "danger";
  testID?: string;
}) {
  const active = props.active ?? false;
  const color =
    props.tone === "accent"
      ? palette.accent
      : props.tone === "danger"
        ? palette.red
        : active
          ? palette.text
          : palette.text2;
  return (
    <Pressable
      label={props.label}
      testID={props.testID}
      onPress={props.onPress}
      style={{
        minHeight: 0,
        minWidth: 0,
        height: 26,
        paddingHorizontal: 10,
        borderRadius: radius.sm,
        borderWidth: 1,
        borderColor: active ? palette.lineStrong : palette.line,
        backgroundColor: active ? palette.surface3 : "transparent",
        flexDirection: "row",
        alignItems: "center",
        gap: 5,
      }}
    >
      <T
        numberOfLines={1}
        style={{ fontSize: fontSize.body, fontWeight: active ? 600 : 400, color }}
      >
        {props.count === undefined ? props.label : `${props.label} ${props.count}`}
      </T>
    </Pressable>
  );
}

export function Card(props: {
  children?: JSX.Element;
  style?: ViewStyle;
  testID?: string;
  tone?: "default" | "raised" | "accent" | "danger";
}) {
  const background =
    props.tone === "raised" ? palette.surface2 : props.tone === "accent" ? palette.accentSoft : palette.surface;
  const border =
    props.tone === "accent" ? "#4A3A1A" : props.tone === "danger" ? "#43211E" : palette.line;
  return (
    <View
      testID={props.testID}
      style={{
        backgroundColor: background,
        borderWidth: 1,
        borderColor: border,
        borderRadius: radius.lg,
        padding: 12,
        gap: 8,
        ...(props.style ?? {}),
      }}
    >
      {props.children}
    </View>
  );
}

export function SectionHeader(props: {
  label: string;
  count?: number;
  tone?: "accent" | "muted";
  right?: JSX.Element;
  style?: ViewStyle;
}) {
  return (
    <View
      style={{
        flexDirection: "row",
        alignItems: "center",
        gap: 7,
        ...(props.style ?? {}),
      }}
    >
      <T
        style={{
          fontSize: fontSize.label + 0.5,
          fontWeight: 600,
          letterSpacing: 0.7,
          color: props.tone === "accent" ? palette.accent : palette.text3,
        }}
      >
        {props.label}
      </T>
      {props.count !== undefined ? (
        <Badge label={String(props.count)} style={{ paddingHorizontal: 5, paddingVertical: 1 }} />
      ) : null}
      <View style={{ flex: 1, height: 1, backgroundColor: palette.line }} />
      {props.right}
    </View>
  );
}

export function Divider(props: { style?: ViewStyle }) {
  return <View style={{ height: 1, backgroundColor: palette.line, ...(props.style ?? {}) }} />;
}

export function Avatar(props: { initial: string; size?: number; testID?: string }) {
  const size = props.size ?? 28;
  return (
    <View
      testID={props.testID}
      style={{
        width: size,
        height: size,
        borderRadius: size / 2,
        backgroundColor: "#2C3037",
        borderWidth: 1,
        borderColor: palette.lineStrong,
        alignItems: "center",
        justifyContent: "center",
      }}
    >
      <T style={{ fontSize: size * 0.42, fontWeight: 600, color: palette.text }}>{props.initial}</T>
    </View>
  );
}

export function EmptyState(props: {
  icon?: IconName;
  title: string;
  detail?: string;
  action?: JSX.Element;
  compact?: boolean;
}) {
  return (
    <View
      testID="empty-state"
      style={{
        alignItems: "center",
        justifyContent: "center",
        paddingVertical: props.compact ? 20 : 34,
        paddingHorizontal: 20,
        gap: 8,
        borderRadius: radius.lg,
        borderWidth: 1,
        borderColor: palette.line,
        borderStyle: "dashed",
        backgroundColor: palette.surface,
      }}
    >
      {props.icon ? <Icon name={props.icon} size={22} color={palette.text3} /> : null}
      <T style={{ fontSize: fontSize.body + 2, fontWeight: 600, color: palette.text }}>
        {props.title}
      </T>
      {props.detail ? (
        <T style={{ fontSize: fontSize.caption + 1, color: palette.text2, textAlign: "center" }}>
          {props.detail}
        </T>
      ) : null}
      {props.action}
    </View>
  );
}

export function LoadingState(props: { label?: string; compact?: boolean }) {
  return (
    <View
      testID="loading-state"
      style={{
        paddingVertical: props.compact ? 16 : 28,
        alignItems: "center",
        justifyContent: "center",
        flexDirection: "row",
        gap: 8,
      }}
    >
      <Icon name="loader-2" size={14} color={palette.text3} />
      <T style={{ fontSize: fontSize.body, color: palette.text2 }}>{props.label ?? "加载中…"}</T>
    </View>
  );
}

export function ErrorBanner(props: { message: string; onRetry?: () => void; testID?: string }) {
  return (
    <View
      testID={props.testID ?? "error-state"}
      style={{
        flexDirection: "row",
        alignItems: "center",
        gap: 8,
        paddingHorizontal: 11,
        paddingVertical: 8,
        borderRadius: radius.md,
        borderWidth: 1,
        borderColor: "#43211E",
        backgroundColor: palette.redSoft,
      }}
    >
      <Icon name="triangle-alert" size={13} color={palette.red} />
      <T style={{ flex: 1, fontSize: fontSize.caption + 1, color: "#F3B0AA" }}>{props.message}</T>
      {props.onRetry ? (
        <Pressable
          label="重试"
          onPress={props.onRetry}
          style={{ minHeight: 0, minWidth: 0, paddingHorizontal: 4 }}
        >
          <T style={{ fontSize: fontSize.caption + 1, color: palette.red }}>重试</T>
        </Pressable>
      ) : null}
    </View>
  );
}

export function Field(props: { label: string; hint?: string; children?: JSX.Element }) {
  return (
    <View style={{ gap: 5 }}>
      <T style={{ fontSize: fontSize.caption + 1, fontWeight: 600, color: palette.text2 }}>
        {props.label}
      </T>
      {props.children}
      {props.hint ? (
        <T style={{ fontSize: fontSize.caption, color: palette.text3 }}>{props.hint}</T>
      ) : null}
    </View>
  );
}

export function Toggle(props: {
  value: boolean;
  onChange: (value: boolean) => void;
  label?: string;
  testID?: string;
}) {
  return (
    <Pressable
      testID={props.testID}
      label={props.label}
      role="button"
      onPress={() => props.onChange(!props.value)}
      style={{ minHeight: 0, minWidth: 0, width: 34, height: 20 }}
    >
      <View
        style={{
          width: 34,
          height: 20,
          borderRadius: 10,
          backgroundColor: props.value ? palette.accent : palette.surface3,
          borderWidth: 1,
          borderColor: props.value ? palette.accent : palette.lineStrong,
          justifyContent: "center",
          paddingHorizontal: 2,
          alignItems: props.value ? "flex-end" : "flex-start",
        }}
      >
        <View
          style={{
            width: 14,
            height: 14,
            borderRadius: 7,
            backgroundColor: props.value ? palette.accentInk : palette.text2,
          }}
        />
      </View>
    </Pressable>
  );
}

export function ProgressBar(props: {
  value: number;
  max?: number;
  color?: string;
  height?: number;
  style?: ViewStyle;
}) {
  const max = props.max ?? 1;
  const ratio = max <= 0 ? 0 : Math.max(0, Math.min(1, props.value / max));
  return (
    <View
      style={{
        height: props.height ?? 4,
        borderRadius: (props.height ?? 4) / 2,
        backgroundColor: palette.surface3,
        overflow: "hidden",
        ...(props.style ?? {}),
      }}
    >
      <View
        style={{
          width: `${Math.round(ratio * 100)}%`,
          height: props.height ?? 4,
          borderRadius: (props.height ?? 4) / 2,
          backgroundColor: props.color ?? palette.accent,
        }}
      />
    </View>
  );
}

/** Small label/value pair used by inspectors and settings. */
export function Fact(props: { label: string; value: string; mono?: boolean }) {
  return (
    <View style={{ flexDirection: "row", alignItems: "flex-start", gap: 8 }}>
      <T style={{ width: 92, fontSize: fontSize.caption, color: palette.text3 }}>
        {props.label}
      </T>
      {props.mono ? (
        <Mono style={{ flex: 1, fontSize: fontSize.caption, color: palette.text }}>{props.value}</Mono>
      ) : (
        <T style={{ flex: 1, fontSize: fontSize.caption, color: palette.text }}>{props.value}</T>
      )}
    </View>
  );
}

export function KeyHint(props: { children: string }) {
  return (
    <View
      style={{
        backgroundColor: palette.surface3,
        borderRadius: radius.xs,
        paddingHorizontal: 5,
        paddingVertical: 2,
      }}
    >
      <Mono style={{ fontSize: fontSize.micro, color: palette.text3 }}>{props.children}</Mono>
    </View>
  );
}
