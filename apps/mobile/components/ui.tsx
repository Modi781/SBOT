// Shared visual kit for the SBOT cockpit.
//
// Everything here is presentation only: screens own data and navigation, this
// file owns the responsive shell, typography, icons and the design-system
// primitives used by both the mobile web app and the GPUI desktop window.

import { Scroll, Text, View, windowSize } from "nsh";
import type { AccessibilityRole, JSX, ViewStyle } from "nsh";
import { Input } from "nsh/base";
import { monoFamily, palette, radius, space, touchTarget } from "../theme";

// Re-export the layout tokens screens already style with, so a screen only
// needs one import for the visual kit.
export { palette, radius, space };

export const color = {
  ...palette,
  raised: "#17191D",
  lineSoft: "#202329",
  accentLine: "#5C4618",
  accentSurface: "#241C0E",
  greenSurface: "#10241D",
  redSurface: "#2A1515",
  overlay: "#0E0F11",
} as const;

/** Desktop layout, matching the three-column cockpit in the design previews. */
export function isWide(): boolean {
  return windowSize().width >= 1040;
}

/** Medium desktop / tablet: no sidebar, but room for two columns. */
export function isMedium(): boolean {
  return windowSize().width >= 600;
}

export function displaySize(wide = isWide()): number {
  return wide ? 25 : 32;
}

export function titleSize(wide = isWide()): number {
  return wide ? 17 : 22;
}

export function sectionSize(wide = isWide()): number {
  return wide ? 14 : 16.5;
}

export function bodySize(wide = isWide()): number {
  return wide ? 12.5 : 15;
}

export function smallSize(wide = isWide()): number {
  return wide ? 11.5 : 13.5;
}

export function captionSize(wide = isWide()): number {
  return wide ? 10.5 : 12;
}

export function pagePadding(wide = isWide()): number {
  return wide ? 28 : 20;
}

export type NavKey =
  | "inbox"
  | "projects"
  | "tasks"
  | "monitor"
  | "threads"
  | "memory"
  | "channels"
  | "devices"
  | "settings";

export type MobileTab = "inbox" | "projects" | "tasks" | "devices" | "me";

const MOBILE_TABS: { key: MobileTab; label: string; icon: IconName }[] = [
  { key: "inbox", label: "收件箱", icon: "inbox" },
  { key: "projects", label: "项目", icon: "folder" },
  { key: "tasks", label: "任务", icon: "tasks" },
  { key: "devices", label: "设备", icon: "devices" },
  { key: "me", label: "我", icon: "me" },
];

const SIDEBAR_ITEMS: {
  key: NavKey;
  label: string;
  icon: IconName;
  m2?: boolean;
}[] = [
  { key: "inbox", label: "收件箱", icon: "inbox" },
  { key: "projects", label: "项目", icon: "folder", m2: true },
  { key: "tasks", label: "任务", icon: "tasks" },
  { key: "monitor", label: "监控", icon: "monitor", m2: true },
  { key: "threads", label: "线程", icon: "thread", m2: true },
  { key: "memory", label: "记忆", icon: "memory", m2: true },
  { key: "channels", label: "信道", icon: "channel", m2: true },
  { key: "devices", label: "设备", icon: "devices" },
  { key: "settings", label: "设置", icon: "settings" },
];

export type IconName =
  | "inbox"
  | "folder"
  | "tasks"
  | "monitor"
  | "thread"
  | "memory"
  | "channel"
  | "devices"
  | "settings"
  | "me"
  | "bell"
  | "search"
  | "mail"
  | "terminal"
  | "git"
  | "doc"
  | "spark"
  | "check"
  | "alert"
  | "clock"
  | "undo"
  | "refresh"
  | "plus"
  | "chevron"
  | "more"
  | "stop"
  | "play"
  | "shield"
  | "close";

/**
 * A small monochrome line icon. The paths are drawn with views instead of a
 * font so the same glyphs render in QuickJS web and GPUI without assets.
 */
export function Icon(props: {
  name: IconName;
  size?: number;
  color?: string;
  stroke?: number;
  testID?: string;
}) {
  const size = props.size ?? 20;
  const tint = props.color ?? palette.text2;
  const stroke = props.stroke ?? 1.6;
  const u = size / 20;
  const box = (style: ViewStyle) => (
    <View style={[{ position: "absolute", borderColor: tint }, style]} />
  );
  const bar = (style: ViewStyle) => (
    <View style={[{ position: "absolute", backgroundColor: tint, borderRadius: 2 }, style]} />
  );

  let glyph: string | null = null;
  let shapes: JSX.Element[] = [];
  switch (props.name) {
    case "inbox":
      shapes = [
        box({ left: 2 * u, top: 4 * u, width: 16 * u, height: 13 * u, borderWidth: stroke, borderRadius: 3 * u }),
        bar({ left: 3 * u, top: 11 * u, width: 5 * u, height: stroke }),
        bar({ left: 12 * u, top: 11 * u, width: 5 * u, height: stroke }),
      ];
      break;
    case "folder":
      shapes = [
        box({ left: 2 * u, top: 4 * u, width: 8 * u, height: 4 * u, borderWidth: stroke, borderRadius: 2 * u }),
        box({ left: 2 * u, top: 6 * u, width: 16 * u, height: 11 * u, borderWidth: stroke, borderRadius: 2.5 * u }),
      ];
      break;
    case "tasks":
      shapes = [
        box({ left: 2 * u, top: 4 * u, width: 4 * u, height: 4 * u, borderWidth: stroke, borderRadius: 1 * u }),
        box({ left: 2 * u, top: 10 * u, width: 4 * u, height: 4 * u, borderWidth: stroke, borderRadius: 1 * u }),
        bar({ left: 9 * u, top: 5.4 * u, width: 9 * u, height: stroke }),
        bar({ left: 9 * u, top: 11.4 * u, width: 7 * u, height: stroke }),
        bar({ left: 2 * u, top: 17 * u, width: 4 * u, height: stroke }),
        bar({ left: 9 * u, top: 17 * u, width: 9 * u, height: stroke }),
      ];
      break;
    case "monitor":
    case "devices":
      shapes = [
        box({ left: 2 * u, top: 3 * u, width: 16 * u, height: 11 * u, borderWidth: stroke, borderRadius: 2.5 * u }),
        bar({ left: 9.2 * u, top: 14 * u, width: stroke, height: 2.5 * u }),
        bar({ left: 6 * u, top: 16.5 * u, width: 8 * u, height: stroke }),
      ];
      break;
    case "thread":
      shapes = [
        box({ left: 2 * u, top: 3 * u, width: 13 * u, height: 10 * u, borderWidth: stroke, borderRadius: 3 * u }),
        box({ left: 7 * u, top: 8 * u, width: 11 * u, height: 8 * u, borderWidth: stroke, borderRadius: 3 * u }),
      ];
      break;
    case "memory":
      shapes = [
        box({ left: 4 * u, top: 4 * u, width: 12 * u, height: 12 * u, borderWidth: stroke, borderRadius: 2 * u }),
        bar({ left: 9 * u, top: 1.5 * u, width: stroke, height: 3 * u }),
        bar({ left: 9 * u, top: 15.5 * u, width: stroke, height: 3 * u }),
        bar({ left: 1.5 * u, top: 9 * u, width: 3 * u, height: stroke }),
        bar({ left: 15.5 * u, top: 9 * u, width: 3 * u, height: stroke }),
      ];
      break;
    case "channel":
      shapes = [
        box({ left: 2 * u, top: 3 * u, width: 16 * u, height: 14 * u, borderWidth: stroke, borderRadius: 3 * u }),
        bar({ left: 5 * u, top: 8 * u, width: 4 * u, height: 1.4 * u }),
        bar({ left: 5 * u, top: 11.5 * u, width: 7 * u, height: 1.4 * u }),
      ];
      break;
    case "me":
      shapes = [
        box({ left: 6.5 * u, top: 2.5 * u, width: 7 * u, height: 7 * u, borderWidth: stroke, borderRadius: 4 * u }),
        box({
          left: 3 * u,
          top: 11.5 * u,
          width: 14 * u,
          height: 6 * u,
          borderWidth: stroke,
          borderBottomWidth: 0,
          borderRadius: 7 * u,
        }),
      ];
      break;
    case "bell":
      shapes = [
        box({
          left: 5 * u,
          top: 2.5 * u,
          width: 10 * u,
          height: 10 * u,
          borderWidth: stroke,
          borderBottomWidth: 0,
          borderRadius: 5 * u,
        }),
        bar({ left: 5 * u, top: 9 * u, width: stroke, height: 4.2 * u }),
        bar({ left: 14.4 * u, top: 9 * u, width: stroke, height: 4.2 * u }),
        bar({ left: 2.8 * u, top: 13.2 * u, width: 14.4 * u, height: stroke, borderRadius: 3 * u }),
        box({ left: 8.5 * u, top: 14.8 * u, width: 3 * u, height: 3 * u, borderWidth: stroke, borderRadius: 2 * u }),
      ];
      break;
    case "search":
      shapes = [
        box({ left: 2 * u, top: 2 * u, width: 12 * u, height: 12 * u, borderWidth: stroke, borderRadius: 6 * u }),
        bar({ left: 13 * u, top: 14 * u, width: 6 * u, height: stroke, transform: "rotate(45deg)" }),
      ];
      break;
    case "mail":
      shapes = [
        box({ left: 2 * u, top: 4 * u, width: 16 * u, height: 12 * u, borderWidth: stroke, borderRadius: 2.5 * u }),
        bar({ left: 5 * u, top: 8 * u, width: 6 * u, height: 1.3 * u, transform: "rotate(30deg)" }),
        bar({ left: 10 * u, top: 8 * u, width: 6 * u, height: 1.3 * u, transform: "rotate(-30deg)" }),
      ];
      break;
    case "terminal":
      shapes = [
        box({ left: 2 * u, top: 3.5 * u, width: 16 * u, height: 13 * u, borderWidth: stroke, borderRadius: 2.5 * u }),
        bar({ left: 6 * u, top: 7 * u, width: 3.5 * u, height: 1.4 * u, transform: "rotate(45deg)" }),
        bar({ left: 6 * u, top: 11 * u, width: 3.5 * u, height: 1.4 * u, transform: "rotate(-45deg)" }),
        bar({ left: 10.5 * u, top: 11.5 * u, width: 4 * u, height: 1.4 * u }),
      ];
      break;
    case "git":
      shapes = [
        box({ left: 3 * u, top: 2 * u, width: 5 * u, height: 5 * u, borderWidth: stroke, borderRadius: 2.5 * u }),
        box({ left: 12 * u, top: 2 * u, width: 5 * u, height: 5 * u, borderWidth: stroke, borderRadius: 2.5 * u }),
        box({ left: 7.5 * u, top: 13 * u, width: 5 * u, height: 5 * u, borderWidth: stroke, borderRadius: 2.5 * u }),
        bar({ left: 5.2 * u, top: 6 * u, width: stroke, height: 3 * u }),
        bar({ left: 5.2 * u, top: 8 * u, width: 4.8 * u, height: stroke }),
        bar({ left: 9.8 * u, top: 3.8 * u, width: stroke, height: 4.2 * u }),
        bar({ left: 9.8 * u, top: 8 * u, width: 1.4 * u, height: stroke }),
      ];
      break;
    case "doc":
      shapes = [
        box({ left: 4 * u, top: 2 * u, width: 12 * u, height: 16 * u, borderWidth: stroke, borderRadius: 2 * u }),
        bar({ left: 7 * u, top: 7 * u, width: 6 * u, height: 1.3 * u }),
        bar({ left: 7 * u, top: 10 * u, width: 6 * u, height: 1.3 * u }),
        bar({ left: 7 * u, top: 13 * u, width: 4 * u, height: 1.3 * u }),
      ];
      break;
    case "check":
      shapes = [
        bar({ left: 5 * u, top: 10.5 * u, width: 4.2 * u, height: stroke, transform: "rotate(45deg)" }),
        bar({ left: 8 * u, top: 11.6 * u, width: 8 * u, height: stroke, transform: "rotate(-50deg)" }),
      ];
      break;
    case "alert":
      glyph = "!";
      break;
    case "clock":
      glyph = "◷";
      break;
    case "undo":
      glyph = "↺";
      break;
    case "refresh":
      glyph = "↻";
      break;
    case "plus":
      shapes = [
        bar({ left: 9.2 * u, top: 4 * u, width: stroke, height: 12 * u }),
        bar({ left: 4 * u, top: 9.2 * u, width: 12 * u, height: stroke }),
      ];
      break;
    case "chevron":
      glyph = "›";
      break;
    case "more":
      glyph = "⋯";
      break;
    case "stop":
      glyph = "■";
      break;
    case "play":
      glyph = "▶";
      break;
    case "spark":
      glyph = "✦";
      break;
    case "shield":
      glyph = "◇";
      break;
    case "close":
      glyph = "×";
      break;
    case "settings":
      glyph = "⚙";
      break;
    default:
      glyph = "·";
      break;
  }

  return (
    <View
      testID={props.testID}
      style={{ width: size, height: size, alignItems: "center", justifyContent: "center" }}
    >
      {glyph ? (
        <Text
          style={{
            fontSize: size * 0.92,
            lineHeight: size,
            fontWeight: 600,
            color: tint,
            textAlign: "center",
          }}
        >
          {glyph}
        </Text>
      ) : (
        shapes
      )}
    </View>
  );
}

export function BrandMark(props: { size?: number }) {
  const size = props.size ?? 30;
  return (
    <View
      style={{
        width: size,
        height: size,
        borderRadius: size * 0.3,
        backgroundColor: palette.accent,
        alignItems: "center",
        justifyContent: "center",
      }}
    >
      <View
        style={{
          width: size * 0.46,
          height: size * 0.46,
          borderRadius: size * 0.23,
          borderWidth: size * 0.1,
          borderColor: palette.bg,
        }}
      />
    </View>
  );
}

export function Dot(props: { color?: string; size?: number }) {
  return (
    <View
      style={{
        width: props.size ?? 7,
        height: props.size ?? 7,
        borderRadius: radius.pill,
        backgroundColor: props.color ?? palette.green,
      }}
    />
  );
}

export function Pressable(props: {
  onPress?: () => void;
  children?: JSX.Element;
  label?: string;
  testID?: string;
  role?: AccessibilityRole;
  disabled?: boolean;
  selected?: boolean;
  style?: ViewStyle;
}) {
  return (
    <View
      role={props.role ?? "button"}
      disabled={props.disabled}
      testID={props.testID}
      accessibilityLabel={props.label}
      accessibilityState={props.selected === undefined ? undefined : { selected: props.selected }}
      onPress={() => {
        if (!props.disabled && props.onPress) props.onPress();
      }}
      style={[
        { minHeight: touchTarget, minWidth: touchTarget, justifyContent: "center" },
        props.style ?? {},
      ]}
    >
      {props.children}
    </View>
  );
}

export type ButtonKind = "primary" | "secondary" | "danger" | "ghost" | "quiet";

export function Button(props: {
  label: string;
  onPress: () => void;
  kind?: ButtonKind;
  disabled?: boolean;
  testID?: string;
  compact?: boolean;
}) {
  const kind = props.kind ?? "secondary";
  const wide = isWide();
  const background =
    kind === "primary"
      ? palette.accent
      : kind === "danger"
        ? color.redSurface
        : kind === "ghost" || kind === "quiet"
          ? "transparent"
          : palette.surface3;
  const borderColor =
    kind === "danger"
      ? "rgba(242,114,106,0.55)"
      : kind === "ghost"
        ? "transparent"
        : kind === "quiet"
          ? palette.line
          : kind === "primary"
            ? palette.accent
            : palette.line;
  const textColor =
    kind === "primary" ? "#17130A" : kind === "danger" ? palette.red : palette.text;
  return (
    <Pressable
      testID={props.testID}
      label={props.label}
      onPress={props.onPress}
      disabled={props.disabled}
      style={{
        height: props.compact ? (wide ? 32 : 38) : wide ? 38 : 48,
        minHeight: props.compact ? (wide ? 32 : 38) : wide ? 38 : 48,
        paddingHorizontal: props.compact ? (wide ? 12 : 14) : wide ? 16 : 20,
        borderRadius: wide ? radius.md : radius.lg,
        borderWidth: 1,
        borderColor,
        backgroundColor: background,
        alignItems: "center",
        justifyContent: "center",
        opacity: props.disabled ? 0.45 : 1,
      }}
    >
      <Text
        style={{
          fontSize: props.compact ? smallSize(wide) : bodySize(wide),
          lineHeight: props.compact ? smallSize(wide) + 4 : bodySize(wide) + 6,
          fontWeight: 600,
          color: textColor,
          textAlign: "center",
        }}
      >
        {props.label}
      </Text>
    </Pressable>
  );
}

export function Card(props: {
  children?: JSX.Element;
  testID?: string;
  style?: ViewStyle;
  tone?: "default" | "accent" | "danger" | "green" | "quiet";
}) {
  const wide = isWide();
  const tone = props.tone ?? "default";
  const background =
    tone === "accent"
      ? color.accentSurface
      : tone === "danger"
        ? color.redSurface
        : tone === "green"
          ? color.greenSurface
          : tone === "quiet"
            ? color.overlay
            : palette.surface;
  const border =
    tone === "accent"
      ? color.accentLine
      : tone === "danger"
        ? "rgba(242,114,106,0.5)"
        : tone === "green"
          ? "rgba(95,217,168,0.35)"
          : palette.line;
  return (
    <View
      testID={props.testID}
      style={[
        {
          backgroundColor: background,
          borderWidth: 1,
          borderColor: border,
          borderRadius: wide ? radius.lg : radius.xl,
          padding: wide ? space.md : space.lg,
          gap: wide ? space.sm : space.md,
        },
        props.style ?? {},
      ]}
    >
      {props.children}
    </View>
  );
}

export function Badge(props: {
  text: string;
  color?: string;
  background?: string;
  testID?: string;
}) {
  const wide = isWide();
  return (
    <View
      testID={props.testID}
      style={{
        alignSelf: "flex-start",
        paddingHorizontal: wide ? 7 : 9,
        paddingVertical: wide ? 2 : 3,
        borderRadius: radius.sm,
        backgroundColor: props.background ?? palette.surface3,
      }}
    >
      <Text
        style={{
          fontSize: captionSize(wide),
          lineHeight: captionSize(wide) + 3,
          fontWeight: 600,
          color: props.color ?? palette.text2,
        }}
      >
        {props.text}
      </Text>
    </View>
  );
}

export function Chip(props: {
  label: string;
  count?: number;
  selected?: boolean;
  onPress?: () => void;
  testID?: string;
  tone?: "default" | "accent";
}) {
  const wide = isWide();
  const selected = props.selected ?? false;
  return (
    <Pressable
      testID={props.testID}
      label={props.label}
      selected={selected}
      onPress={props.onPress}
      style={{
        height: wide ? 30 : 38,
        minHeight: wide ? 30 : 38,
        paddingHorizontal: wide ? 11 : 14,
        borderRadius: radius.md,
        borderWidth: 1,
        borderColor: selected ? color.accentLine : palette.line,
        backgroundColor: selected ? color.accentSurface : "transparent",
        flexDirection: "row",
        alignItems: "center",
        justifyContent: "center",
        gap: 6,
      }}
    >
      <Text
        style={{
          fontSize: smallSize(wide),
          fontWeight: selected ? 600 : 500,
          color: selected ? palette.accent : palette.text2,
        }}
      >
        {props.label}
      </Text>
      {props.count !== undefined ? (
        <Text
          style={{
            fontSize: captionSize(wide),
            fontWeight: 600,
            color: selected ? palette.accent : palette.text3,
          }}
        >
          {props.count}
        </Text>
      ) : null}
    </Pressable>
  );
}

/** One row of filter chips: horizontally scrollable on phones, wrapped on
 * desktop where the content column has room. */
export function FilterBar(props: { children: JSX.Element }) {
  const wide = isWide();
  if (wide) {
    return (
      <View style={{ flexDirection: "row", alignItems: "center", gap: 6, flexWrap: "wrap" }}>
        {props.children}
      </View>
    );
  }
  return (
    <Scroll
      horizontal
      scrollbar={false}
      style={{ height: 42, flexGrow: 0 }}
      contentStyle={{ flexDirection: "row", gap: 6, alignItems: "center", paddingRight: 4 }}
    >
      {props.children}
    </Scroll>
  );
}

export function SectionTitle(props: { title: string; count?: number; right?: JSX.Element }) {
  const wide = isWide();
  return (
    <View
      style={{
        flexDirection: "row",
        alignItems: "center",
        justifyContent: "space-between",
        gap: space.sm,
        marginTop: wide ? space.md : space.lg,
        marginBottom: wide ? 6 : space.sm,
      }}
    >
      <View style={{ flexDirection: "row", alignItems: "center", gap: space.sm }}>
        <Text
          role="header"
          style={{
            fontSize: sectionSize(wide),
            fontWeight: 600,
            color: palette.text,
            letterSpacing: wide ? 0.2 : 0.1,
          }}
        >
          {props.title}
        </Text>
        {props.count !== undefined ? (
          <Badge
            text={String(props.count)}
            color={props.count > 0 ? "#17130A" : palette.text2}
            background={props.count > 0 ? palette.accent : palette.surface3}
          />
        ) : null}
      </View>
      {props.right}
    </View>
  );
}

/**
 * A group heading with the amber label, count and a rule to the right, as in
 * the inbox design.
 */
export function GroupHeader(props: {
  title: string;
  count?: number;
  color?: string;
  right?: JSX.Element;
  testID?: string;
}) {
  const wide = isWide();
  return (
    <View
      testID={props.testID}
      style={{
        flexDirection: "row",
        alignItems: "center",
        gap: space.sm,
        marginTop: wide ? space.md : space.lg,
        marginBottom: wide ? 6 : space.sm,
      }}
    >
      <Text
        role="header"
        style={{
          fontSize: smallSize(wide),
          fontWeight: 600,
          color: props.color ?? palette.accent,
        }}
      >
        {props.title}
      </Text>
      {props.count !== undefined ? (
        <View
          style={{
            minWidth: 18,
            height: 18,
            paddingHorizontal: 5,
            borderRadius: 5,
            backgroundColor: palette.surface3,
            alignItems: "center",
            justifyContent: "center",
          }}
        >
          <Text style={{ fontSize: captionSize(wide), fontWeight: 600, color: palette.text2 }}>
            {String(props.count)}
          </Text>
        </View>
      ) : null}
      <View style={{ flex: 1, height: 1, backgroundColor: palette.line }} />
      {props.right}
    </View>
  );
}

export function ProgressBar(props: {
  value: number;
  color?: string;
  track?: string;
  height?: number;
  testID?: string;
}) {
  const clamped = Math.max(0, Math.min(1, props.value));
  return (
    <View
      testID={props.testID}
      style={{
        height: props.height ?? 4,
        borderRadius: radius.pill,
        backgroundColor: props.track ?? palette.surface3,
        overflow: "hidden",
      }}
    >
      <View
        style={{
          width: `${Math.round(clamped * 100)}%`,
          height: "100%",
          borderRadius: radius.pill,
          backgroundColor: props.color ?? palette.accent,
        }}
      />
    </View>
  );
}

export function StatCard(props: {
  value: string | number;
  label: string;
  tone?: string;
  testID?: string;
}) {
  const wide = isWide();
  return (
    <View
      testID={props.testID}
      style={{
        flex: 1,
        minWidth: 0,
        paddingVertical: wide ? 10 : 14,
        paddingHorizontal: wide ? 12 : 16,
        borderRadius: wide ? radius.md : radius.lg,
        borderWidth: 1,
        borderColor: palette.line,
        backgroundColor: palette.surface,
        gap: 3,
      }}
    >
      <Text
        style={{
          fontSize: wide ? 20 : 26,
          lineHeight: wide ? 24 : 32,
          fontWeight: 600,
          color: props.tone ?? palette.text,
        }}
      >
        {String(props.value)}
      </Text>
      <Text style={{ fontSize: captionSize(wide), color: palette.text3 }}>{props.label}</Text>
    </View>
  );
}

export function IconTile(props: {
  icon: IconName;
  color?: string;
  background?: string;
  size?: number;
}) {
  const size = props.size ?? 36;
  return (
    <View
      style={{
        width: size,
        height: size,
        borderRadius: size * 0.3,
        backgroundColor: props.background ?? palette.surface3,
        alignItems: "center",
        justifyContent: "center",
      }}
    >
      <Icon name={props.icon} size={size * 0.55} color={props.color ?? palette.text2} />
    </View>
  );
}

export function PageHeader(props: {
  title: string;
  subtitle?: string;
  eyebrow?: string;
  actions?: JSX.Element;
  testID?: string;
  back?: () => void;
  live?: boolean;
  compact?: boolean;
}) {
  const wide = isWide();
  const heading = props.compact ? (wide ? 17 : 21) : displaySize(wide);
  return (
    <View
      testID={props.testID ?? "page-header"}
      style={{
        paddingHorizontal: pagePadding(wide),
        paddingTop: wide ? space.lg : space.md,
        paddingBottom: wide ? space.md : space.sm,
        gap: wide ? 4 : 6,
      }}
    >
      {props.eyebrow ? (
        <Text
          style={{
            fontSize: captionSize(wide),
            color: palette.text3,
            letterSpacing: 1.2,
            fontWeight: 600,
          }}
        >
          {props.eyebrow}
        </Text>
      ) : null}
      <View style={{ flexDirection: "row", alignItems: "center", gap: space.sm }}>
        {props.back ? (
          <Pressable
            testID="header-back"
            label="返回"
            onPress={props.back}
            style={{
              width: wide ? 32 : 44,
              height: wide ? 32 : 44,
              borderRadius: wide ? radius.md : radius.lg,
              alignItems: "center",
              justifyContent: "center",
              backgroundColor: palette.surface2,
              borderWidth: 1,
              borderColor: palette.line,
            }}
          >
            <Text style={{ fontSize: wide ? 20 : 24, color: palette.text, lineHeight: wide ? 22 : 26 }}>
              ‹
            </Text>
          </Pressable>
        ) : null}
        <View style={{ flex: 1, minWidth: 0, gap: 2 }}>
          <Text
            role="header"
            style={{
              fontSize: heading,
              lineHeight: heading + 6,
              fontWeight: 600,
              color: palette.text,
              letterSpacing: wide ? -0.2 : -0.6,
            }}
          >
            {props.title}
          </Text>
          {props.subtitle ? (
            <View style={{ flexDirection: "row", alignItems: "center", gap: 6 }}>
              {props.live ? <Dot size={wide ? 6 : 7} /> : null}
              <Text
                style={{
                  flex: 1,
                  fontSize: smallSize(wide),
                  lineHeight: smallSize(wide) + 5,
                  color: palette.text2,
                }}
              >
                {props.subtitle}
              </Text>
            </View>
          ) : null}
        </View>
        {props.actions ? <View style={{ flexDirection: "row", gap: space.sm }}>{props.actions}</View> : null}
      </View>
    </View>
  );
}

/** Legacy alias kept while screens migrate to PageHeader. */
export function ScreenHeader(props: {
  title: string;
  subtitle?: string;
  onBack?: () => void;
  right?: JSX.Element;
  testID?: string;
}) {
  return (
    <PageHeader
      title={props.title}
      subtitle={props.subtitle}
      back={props.onBack}
      actions={props.right}
      testID={props.testID}
    />
  );
}

export function BrandHeader(props: {
  device?: string;
  onDevices?: () => void;
  onBell?: () => void;
  testID?: string;
}) {
  const wide = isWide();
  if (wide) return null;
  return (
    <View
      testID={props.testID ?? "brand-header"}
      style={{ paddingTop: "env(safe-area-inset-top, 0px)" }}
    >
      <View
        style={{
          height: 56,
          paddingHorizontal: pagePadding(false),
          flexDirection: "row",
          alignItems: "center",
          gap: space.sm,
        }}
      >
        <BrandMark size={34} />
        <Text style={{ fontSize: 20, fontWeight: 700, color: palette.text, letterSpacing: -0.4 }}>
          SBOT
        </Text>
        <View style={{ flex: 1 }} />
        <Pressable
          label={`当前设备 ${props.device ?? "本机"}`}
          onPress={props.onDevices}
          style={{
            height: 34,
            flexDirection: "row",
            alignItems: "center",
            gap: 7,
            paddingHorizontal: 12,
            borderRadius: radius.md,
            borderWidth: 1,
            borderColor: palette.line,
            backgroundColor: palette.surface2,
          }}
        >
          <Icon name="monitor" size={15} color={palette.text2} />
          <Text style={{ fontSize: 13, fontWeight: 500, color: palette.text }}>
            {props.device ?? "本机"}
          </Text>
          <Icon name="chevron" size={13} color={palette.text3} />
        </Pressable>
        <Pressable
          label="通知"
          onPress={props.onBell}
          style={{ width: 40, height: 40, alignItems: "center", justifyContent: "center" }}
        >
          <Icon name="bell" size={21} color={palette.text2} />
          <View
            style={{
              position: "absolute",
              top: 8,
              right: 8,
              width: 6,
              height: 6,
              borderRadius: radius.pill,
              backgroundColor: palette.accent,
            }}
          />
        </Pressable>
      </View>
    </View>
  );
}

export function DesktopTopBar(props: {
  activeTasks: number;
  onSearch?: () => void;
  onSettings?: () => void;
  onNotifications?: () => void;
  onRemote?: () => void;
  onProfile?: () => void;
}) {
  return (
    <View
      testID="desktop-topbar"
      style={{
        height: 56,
        flexDirection: "row",
        alignItems: "center",
        gap: space.md,
        paddingHorizontal: 18,
        borderBottomWidth: 1,
        borderBottomColor: palette.line,
        backgroundColor: color.overlay,
      }}
    >
      <View style={{ width: 200, flexDirection: "row", alignItems: "center", gap: 10 }}>
        <BrandMark size={28} />
        <Text style={{ fontSize: 16, fontWeight: 700, color: palette.text }}>SBOT</Text>
      </View>
      <View
        style={{
          height: 32,
          flexDirection: "row",
          alignItems: "center",
          gap: 7,
          paddingHorizontal: 11,
          borderRadius: radius.md,
          borderWidth: 1,
          borderColor: palette.line,
          backgroundColor: palette.surface,
        }}
      >
        <Text style={{ fontSize: 12.5, color: palette.text }}>个人工作区</Text>
        <Icon name="chevron" size={12} color={palette.text3} />
      </View>
      <View
        style={{
          height: 30,
          flexDirection: "row",
          alignItems: "center",
          gap: 7,
          paddingHorizontal: 11,
          borderRadius: radius.pill,
          borderWidth: 1,
          borderColor: "rgba(95,217,168,0.35)",
          backgroundColor: color.greenSurface,
        }}
      >
        <Dot size={6} />
        <Text style={{ fontSize: 11.5, color: palette.green, fontWeight: 500 }}>
          Agent 在线 · {props.activeTasks} 运行中
        </Text>
      </View>
      <View style={{ flex: 1 }} />
      <Pressable
        label="搜索任务"
        onPress={props.onSearch}
        style={{
          width: 250,
          height: 32,
          flexDirection: "row",
          alignItems: "center",
          gap: 8,
          paddingHorizontal: 11,
          borderRadius: radius.md,
          borderWidth: 1,
          borderColor: palette.line,
          backgroundColor: palette.surface,
        }}
      >
        <Icon name="search" size={14} color={palette.text3} />
        <Text style={{ flex: 1, fontSize: 12, color: palette.text3 }}>搜索任务、审批或设备…</Text>
        <Text style={{ fontSize: 10, color: palette.text3 }}>⌘K</Text>
      </Pressable>
      <Pressable
        label="远程控制"
        onPress={props.onRemote}
        style={{
          height: 32,
          flexDirection: "row",
          alignItems: "center",
          gap: 7,
          paddingHorizontal: 11,
          borderRadius: radius.md,
          borderWidth: 1,
          borderColor: color.accentLine,
          backgroundColor: "transparent",
        }}
      >
        <Icon name="shield" size={14} color={palette.accent} />
        <Text style={{ fontSize: 12, color: palette.accent, fontWeight: 600 }}>远程控制</Text>
        <Dot size={5} />
      </Pressable>
      <Pressable
        label="通知"
        onPress={props.onNotifications}
        style={{ width: 32, height: 32, alignItems: "center", justifyContent: "center" }}
      >
        <Icon name="bell" size={18} color={palette.text2} />
      </Pressable>
      <Pressable
        label="设置"
        onPress={props.onSettings}
        style={{ width: 32, height: 32, alignItems: "center", justifyContent: "center" }}
      >
        <Icon name="settings" size={18} color={palette.text2} />
      </Pressable>
      <Pressable
        label="个人工作区"
        onPress={props.onProfile}
        style={{
          width: 30,
          height: 30,
          minWidth: 30,
          minHeight: 30,
          borderRadius: radius.pill,
          backgroundColor: palette.surface3,
          borderWidth: 1,
          borderColor: palette.line,
          alignItems: "center",
          justifyContent: "center",
        }}
      >
        <Text style={{ fontSize: 12, fontWeight: 600, color: palette.text }}>M</Text>
      </Pressable>
    </View>
  );
}

export function DesktopSidebar(props: {
  active: NavKey;
  onSelect: (key: NavKey) => void;
  inboxCount: number;
  taskCount: number;
  interruptions: number;
  budget: number;
  device?: string;
}) {
  return (
    <View
      testID="desktop-sidebar"
      style={{
        width: 224,
        borderRightWidth: 1,
        borderRightColor: palette.line,
        backgroundColor: color.overlay,
        paddingHorizontal: 12,
        paddingTop: 14,
        paddingBottom: 12,
        gap: 2,
      }}
    >
      {SIDEBAR_ITEMS.map((item) => {
        const selected = props.active === item.key;
        const badge =
          item.key === "inbox"
            ? props.inboxCount
            : item.key === "tasks"
              ? props.taskCount
              : 0;
        return (
          <View
            role="button"
            accessibilityLabel={item.label}
            accessibilityState={{ selected }}
            onPress={() => props.onSelect(item.key)}
            style={{
              height: 38,
              flexDirection: "row",
              alignItems: "center",
              gap: 10,
              paddingHorizontal: 11,
              borderRadius: radius.md,
              backgroundColor: selected ? palette.surface3 : "transparent",
            }}
          >
            <Icon
              name={item.icon}
              size={17}
              color={selected ? palette.accent : palette.text2}
            />
            <Text
              style={{
                flex: 1,
                fontSize: 12.5,
                fontWeight: selected ? 600 : 500,
                color: selected ? palette.text : palette.text2,
              }}
            >
              {item.label}
            </Text>
            {item.m2 ? (
              <Text style={{ fontSize: 9, color: palette.text3, fontWeight: 600 }}>M2</Text>
            ) : badge > 0 ? (
              <View
                style={{
                  minWidth: 18,
                  height: 18,
                  paddingHorizontal: 5,
                  borderRadius: 5,
                  backgroundColor: palette.accent,
                  alignItems: "center",
                  justifyContent: "center",
                }}
              >
                <Text style={{ fontSize: 10, fontWeight: 700, color: "#17130A" }}>{badge}</Text>
              </View>
            ) : null}
          </View>
        );
      })}
      <View style={{ flex: 1 }} />
      <View
        style={{
          padding: 11,
          borderRadius: radius.lg,
          borderWidth: 1,
          borderColor: palette.line,
          backgroundColor: palette.surface,
          gap: 8,
        }}
      >
        <View style={{ flexDirection: "row", alignItems: "center" }}>
          <Text style={{ flex: 1, fontSize: 11.5, color: palette.text2 }}>今日打断</Text>
          <Text style={{ fontSize: 11.5, fontWeight: 600, color: palette.text }}>
            {props.interruptions} / {props.budget}
          </Text>
        </View>
        <ProgressBar value={props.budget ? props.interruptions / props.budget : 0} height={3} />
        <Text style={{ fontSize: 10.5, color: palette.text3 }}>免打扰 22:00–08:00</Text>
      </View>
      <View style={{ flexDirection: "row", alignItems: "center", gap: 7, paddingTop: 10 }}>
        <Dot size={6} />
        <Text style={{ fontSize: 10.5, color: palette.text3 }}>
          {props.device ?? "本机"} · sbotd
        </Text>
      </View>
    </View>
  );
}

export function DesktopStatusBar(props: {
  activeTasks: number;
  pendingApprovals: number;
  interruptions: number;
  budget: number;
  devicesOnline: number;
  cost: string;
  connected?: boolean;
}) {
  return (
    <View
      testID="desktop-statusbar"
      style={{
        height: 28,
        flexDirection: "row",
        alignItems: "center",
        gap: 18,
        paddingHorizontal: 18,
        borderTopWidth: 1,
        borderTopColor: palette.line,
        backgroundColor: color.overlay,
      }}
    >
      <Text style={{ fontSize: 10.5, color: palette.text2 }}>
        运行中 <Text style={{ color: palette.green }}>{props.activeTasks}</Text>
      </Text>
      <Text style={{ fontSize: 10.5, color: palette.text2 }}>
        待审批 <Text style={{ color: palette.accent }}>{props.pendingApprovals}</Text>
      </Text>
      <Text style={{ fontSize: 10.5, color: palette.text2 }}>
        今日打断 {props.interruptions}/{props.budget}
      </Text>
      <Text style={{ fontSize: 10.5, color: palette.text2 }}>
        设备 {props.devicesOnline} 在线
      </Text>
      <Text style={{ fontSize: 10.5, color: palette.text2 }}>今日成本 {props.cost}</Text>
      <View style={{ flex: 1 }} />
      <Dot size={6} color={props.connected === false ? palette.red : palette.green} />
      <Text style={{ fontSize: 10.5, color: palette.text3 }}>
        {props.connected === false ? "离线" : "TLS 已连接 · Watchdog 正常"}
      </Text>
    </View>
  );
}

export function MobileTabBar(props: {
  active: MobileTab;
  onSelect: (tab: MobileTab) => void;
  inboxBadge: number;
  taskBadge: number;
}) {
  const widest = isWide();
  if (widest) return null;
  return (
    <View
      testID="tab-bar"
      role="tablist"
      style={{
        position: "absolute",
        left: 14,
        right: 14,
        bottom: 12,
        height: 66,
        flexDirection: "row",
        alignItems: "center",
        paddingHorizontal: 6,
        borderRadius: 24,
        borderWidth: 1,
        borderColor: palette.line,
        backgroundColor: "rgba(18,20,23,0.96)",
      }}
    >
      {MOBILE_TABS.map((item) => {
        const active = props.active === item.key;
        const badge =
          item.key === "inbox" ? props.inboxBadge : item.key === "tasks" ? props.taskBadge : 0;
        return (
          <View
            testID={`tab-${item.key}`}
            role="tab"
            accessibilityLabel={item.label}
            accessibilityState={{ selected: active }}
            onPress={() => props.onSelect(item.key)}
            style={{
              flex: 1,
              height: 54,
              borderRadius: 18,
              alignItems: "center",
              justifyContent: "center",
              gap: 3,
              backgroundColor: active ? palette.surface3 : "transparent",
            }}
          >
            <View style={{ position: "relative" }}>
              <Icon
                name={item.icon}
                size={21}
                color={active ? palette.accent : palette.text2}
                stroke={active ? 1.8 : 1.5}
              />
              {badge > 0 ? (
                <View
                  style={{
                    position: "absolute",
                    top: -5,
                    right: -9,
                    minWidth: 15,
                    height: 15,
                    paddingHorizontal: 4,
                    borderRadius: radius.pill,
                    backgroundColor: palette.accent,
                    alignItems: "center",
                    justifyContent: "center",
                  }}
                >
                  <Text style={{ fontSize: 9, fontWeight: 700, color: "#17130A" }}>
                    {badge > 99 ? "99+" : String(badge)}
                  </Text>
                </View>
              ) : null}
            </View>
            <Text
              style={{
                fontSize: 11,
                fontWeight: active ? 600 : 500,
                color: active ? palette.accent : palette.text2,
              }}
            >
              {item.label}
            </Text>
          </View>
        );
      })}
    </View>
  );
}

export function EmptyState(props: { title: string; detail?: string; action?: JSX.Element }) {
  const wide = isWide();
  return (
    <View
      testID="empty-state"
      style={{
        alignItems: "center",
        justifyContent: "center",
        paddingVertical: wide ? space.xl : 48,
        paddingHorizontal: space.lg,
        gap: space.sm,
        borderRadius: wide ? radius.lg : radius.xl,
        borderWidth: 1,
        borderColor: palette.line,
        backgroundColor: palette.surface,
      }}
    >
      <Icon name="inbox" size={30} color={palette.text3} />
      <Text style={{ fontSize: bodySize(wide) + 1, fontWeight: 600, color: palette.text }}>
        {props.title}
      </Text>
      {props.detail ? (
        <Text
          style={{
            fontSize: smallSize(wide),
            color: palette.text2,
            textAlign: "center",
            lineHeight: smallSize(wide) + 6,
          }}
        >
          {props.detail}
        </Text>
      ) : null}
      {props.action}
    </View>
  );
}

export function LoadingState(props: { label?: string }) {
  const wide = isWide();
  return (
    <View
      testID="loading-state"
      style={{ paddingVertical: space.xl, alignItems: "center", justifyContent: "center", gap: space.sm }}
    >
      <Text style={{ fontSize: bodySize(wide), color: palette.text2 }}>{props.label ?? "加载中…"}</Text>
    </View>
  );
}

export function ErrorState(props: { message: string; onRetry?: () => void; testID?: string }) {
  const wide = isWide();
  return (
    <View
      testID={props.testID ?? "error-state"}
      style={{
        padding: space.lg,
        borderRadius: wide ? radius.lg : radius.xl,
        borderWidth: 1,
        borderColor: "rgba(242,114,106,0.5)",
        backgroundColor: color.redSurface,
        gap: space.sm,
      }}
    >
      <Text style={{ fontSize: bodySize(wide), fontWeight: 600, color: palette.red }}>请求失败</Text>
      <Text style={{ fontSize: smallSize(wide), color: palette.text2 }}>{props.message}</Text>
      {props.onRetry ? (
        <Button label="重试" onPress={props.onRetry} kind="secondary" testID="retry-button" />
      ) : null}
    </View>
  );
}

export function FieldLabel(props: { text: string; hint?: string }) {
  const wide = isWide();
  return (
    <View style={{ gap: 3 }}>
      <Text style={{ fontSize: smallSize(wide), fontWeight: 600, color: palette.text2 }}>
        {props.text}
      </Text>
      {props.hint ? (
        <Text style={{ fontSize: captionSize(wide), color: palette.text3, lineHeight: captionSize(wide) + 4 }}>
          {props.hint}
        </Text>
      ) : null}
    </View>
  );
}

export function TextField(props: {
  value: string;
  onChange: (value: string) => void;
  placeholder?: string;
  multiline?: boolean;
  keyboardType?: "default" | "number-pad" | "numeric" | "decimal-pad" | "email-address" | "phone-pad";
  maxLength?: number;
  testID?: string;
  accessibilityLabel?: string;
  autoFocus?: boolean;
  masked?: boolean;
}) {
  const wide = isWide();
  return (
    <Input
      testID={props.testID}
      value={props.value}
      onChange={(event) => props.onChange(event.value)}
      placeholder={props.placeholder}
      accessibilityLabel={props.accessibilityLabel}
      multiline={props.multiline}
      maxLength={props.maxLength}
      keyboardType={props.keyboardType}
      autoFocus={props.autoFocus}
      masked={props.masked}
      style={{
        minHeight: props.multiline ? (wide ? 120 : 150) : wide ? 38 : 50,
        backgroundColor: palette.surface2,
        borderWidth: 1,
        borderColor: palette.line,
        borderRadius: wide ? radius.md : radius.lg,
        color: palette.text,
        fontSize: wide ? 12.5 : 15,
        lineHeight: wide ? 18 : 22,
        paddingHorizontal: space.md,
        paddingVertical: space.sm,
        textAlignVertical: props.multiline ? "top" : "center",
        placeholderColor: palette.text3,
        caretColor: palette.accent,
      }}
    />
  );
}

export function KeyValueRow(props: { label: string; value: string; mono?: boolean }) {
  const wide = isWide();
  return (
    <View style={{ flexDirection: "row", alignItems: "flex-start", gap: space.md }}>
      <Text style={{ width: wide ? 88 : 104, fontSize: smallSize(wide), color: palette.text3 }}>
        {props.label}
      </Text>
      <Text
        style={{
          flex: 1,
          fontSize: smallSize(wide),
          color: palette.text,
          fontFamily: props.mono ? monoFamily : undefined,
        }}
      >
        {props.value}
      </Text>
    </View>
  );
}

export function Divider() {
  return <View style={{ height: 1, backgroundColor: palette.line, marginVertical: space.sm }} />;
}

/** A settings-style row: icon, label, value and a chevron. */
export function SettingRow(props: {
  icon: IconName;
  label: string;
  value?: string;
  onPress?: () => void;
  testID?: string;
  danger?: boolean;
}) {
  const wide = isWide();
  return (
    <Pressable
      testID={props.testID}
      label={props.label}
      onPress={props.onPress}
      style={{
        height: wide ? 42 : 54,
        flexDirection: "row",
        alignItems: "center",
        gap: 10,
        paddingHorizontal: wide ? 12 : 16,
        borderRadius: wide ? radius.md : radius.lg,
        borderWidth: 1,
        borderColor: props.danger ? "rgba(242,114,106,0.45)" : palette.line,
        backgroundColor: props.danger ? color.redSurface : palette.surface,
      }}
    >
      <Icon name={props.icon} size={wide ? 16 : 18} color={props.danger ? palette.red : palette.text2} />
      <Text
        style={{
          flex: 1,
          fontSize: smallSize(wide),
          fontWeight: 500,
          color: props.danger ? palette.red : palette.text,
        }}
      >
        {props.label}
      </Text>
      {props.value ? (
        <Text style={{ fontSize: captionSize(wide), color: palette.text3 }}>{props.value}</Text>
      ) : null}
      {!props.danger ? <Icon name="chevron" size={14} color={palette.text3} /> : null}
    </Pressable>
  );
}
