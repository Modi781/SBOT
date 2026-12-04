// Small, unstyled-by-default building blocks shared by the mobile screens.
// Every pressable view keeps a 44pt minimum target (touchTarget) and reports
// role/accessibility metadata so `nsh test` and screen readers can find it.

import { Text, View } from "nsh";
import type { AccessibilityRole, JSX, ViewStyle } from "nsh";
import { Input } from "nsh/base";
import { fontSize, palette, radius, space, touchTarget } from "../theme";

export function ScreenHeader(props: {
  title: string;
  subtitle?: string;
  onBack?: () => void;
  right?: JSX.Element;
  testID?: string;
}) {
  return (
    <View
      testID={props.testID ?? "screen-header"}
      style={{
        paddingTop: "env(safe-area-inset-top, 0px)",
        paddingHorizontal: space.lg,
        paddingBottom: space.md,
        borderBottomWidth: 1,
        borderBottomColor: palette.line,
        backgroundColor: palette.bg,
        gap: space.sm,
      }}
    >
      <View style={{ flexDirection: "row", alignItems: "center", gap: space.sm }}>
        {props.onBack ? (
          <Pressable
            testID="header-back"
            label="返回"
            onPress={props.onBack}
            style={{
              width: touchTarget,
              height: touchTarget,
              borderRadius: radius.md,
              alignItems: "center",
              justifyContent: "center",
              backgroundColor: palette.surface2,
            }}
          >
            <Text style={{ fontSize: 20, color: palette.text, fontWeight: 600 }}>‹</Text>
          </Pressable>
        ) : null}
        <View style={{ flex: 1, minWidth: 0 }}>
          <Text
            role="header"
            style={{ fontSize: fontSize.title, fontWeight: 600, color: palette.text }}
          >
            {props.title}
          </Text>
          {props.subtitle ? (
            <Text style={{ fontSize: fontSize.caption, color: palette.text2, marginTop: 2 }}>
              {props.subtitle}
            </Text>
          ) : null}
        </View>
        {props.right}
      </View>
    </View>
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

export type ButtonKind = "primary" | "secondary" | "danger" | "ghost";

export function Button(props: {
  label: string;
  onPress: () => void;
  kind?: ButtonKind;
  disabled?: boolean;
  testID?: string;
  compact?: boolean;
}) {
  const kind = props.kind ?? "secondary";
  const background =
    kind === "primary"
      ? palette.accent
      : kind === "danger"
        ? palette.surface2
        : kind === "ghost"
          ? "transparent"
          : palette.surface3;
  const borderColor = kind === "danger" ? palette.red : kind === "ghost" ? palette.line : background;
  const textColor =
    kind === "primary" ? palette.bg : kind === "danger" ? palette.red : palette.text;
  return (
    <Pressable
      testID={props.testID}
      label={props.label}
      onPress={props.onPress}
      disabled={props.disabled}
      style={{
        height: props.compact ? 36 : touchTarget,
        minHeight: props.compact ? 36 : touchTarget,
        paddingHorizontal: props.compact ? space.md : space.lg,
        borderRadius: radius.md,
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
          fontSize: props.compact ? fontSize.caption + 1 : fontSize.body + 1,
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

export function Card(props: { children?: JSX.Element; testID?: string }) {
  return (
    <View
      testID={props.testID}
      style={{
        backgroundColor: palette.surface,
        borderWidth: 1,
        borderColor: palette.line,
        borderRadius: radius.lg,
        padding: space.lg,
        gap: space.sm,
      }}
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
  return (
    <View
      testID={props.testID}
      style={{
        alignSelf: "flex-start",
        paddingHorizontal: space.sm,
        paddingVertical: 3,
        borderRadius: radius.pill,
        backgroundColor: props.background ?? palette.surface3,
      }}
    >
      <Text style={{ fontSize: fontSize.caption, fontWeight: 600, color: props.color ?? palette.text2 }}>
        {props.text}
      </Text>
    </View>
  );
}

export function SectionTitle(props: { title: string; count?: number; right?: JSX.Element }) {
  return (
    <View
      style={{
        flexDirection: "row",
        alignItems: "center",
        justifyContent: "space-between",
        gap: space.sm,
        marginTop: space.lg,
        marginBottom: space.sm,
      }}
    >
      <View style={{ flexDirection: "row", alignItems: "center", gap: space.sm }}>
        <Text role="header" style={{ fontSize: fontSize.body + 2, fontWeight: 600, color: palette.text }}>
          {props.title}
        </Text>
        {props.count !== undefined ? (
          <Badge
            text={String(props.count)}
            color={props.count > 0 ? palette.bg : palette.text2}
            background={props.count > 0 ? palette.accent : palette.surface3}
          />
        ) : null}
      </View>
      {props.right}
    </View>
  );
}

export function EmptyState(props: { title: string; detail?: string; action?: JSX.Element }) {
  return (
    <View
      testID="empty-state"
      style={{
        alignItems: "center",
        justifyContent: "center",
        paddingVertical: space.xxl,
        paddingHorizontal: space.lg,
        gap: space.sm,
        borderRadius: radius.lg,
        borderWidth: 1,
        borderColor: palette.line,
        borderStyle: "dashed",
      }}
    >
      <Text style={{ fontSize: fontSize.body + 2, fontWeight: 600, color: palette.text }}>
        {props.title}
      </Text>
      {props.detail ? (
        <Text style={{ fontSize: fontSize.caption + 1, color: palette.text2, textAlign: "center" }}>
          {props.detail}
        </Text>
      ) : null}
      {props.action}
    </View>
  );
}

export function LoadingState(props: { label?: string }) {
  return (
    <View
      testID="loading-state"
      style={{ paddingVertical: space.xl, alignItems: "center", justifyContent: "center", gap: space.sm }}
    >
      <Text style={{ fontSize: fontSize.body, color: palette.text2 }}>{props.label ?? "加载中…"}</Text>
    </View>
  );
}

export function ErrorState(props: { message: string; onRetry?: () => void; testID?: string }) {
  return (
    <View
      testID={props.testID ?? "error-state"}
      style={{
        padding: space.lg,
        borderRadius: radius.lg,
        borderWidth: 1,
        borderColor: palette.red,
        backgroundColor: palette.surface,
        gap: space.sm,
      }}
    >
      <Text style={{ fontSize: fontSize.body, fontWeight: 600, color: palette.red }}>请求失败</Text>
      <Text style={{ fontSize: fontSize.caption + 1, color: palette.text2 }}>{props.message}</Text>
      {props.onRetry ? (
        <Button label="重试" onPress={props.onRetry} kind="secondary" testID="retry-button" />
      ) : null}
    </View>
  );
}

export function FieldLabel(props: { text: string; hint?: string }) {
  return (
    <View style={{ gap: 2 }}>
      <Text style={{ fontSize: fontSize.caption + 1, fontWeight: 600, color: palette.text2 }}>
        {props.text}
      </Text>
      {props.hint ? (
        <Text style={{ fontSize: fontSize.caption, color: palette.text3 }}>{props.hint}</Text>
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
        minHeight: props.multiline ? 120 : touchTarget,
        backgroundColor: palette.surface2,
        borderWidth: 1,
        borderColor: palette.line,
        borderRadius: radius.md,
        color: palette.text,
        fontSize: fontSize.body + 1,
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
  return (
    <View style={{ flexDirection: "row", alignItems: "flex-start", gap: space.md }}>
      <Text style={{ width: 96, fontSize: fontSize.caption + 1, color: palette.text3 }}>
        {props.label}
      </Text>
      <Text
        style={{
          flex: 1,
          fontSize: fontSize.caption + 1,
          color: palette.text,
          fontFamily: props.mono ? "monospace" : undefined,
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
