// Inbox-specific cards: approval requests, tasks that need input, completed
// work and anomalies. They mirror the hierarchy in design/preview/05.

import { Text, View, signal } from "nsh";
import { RpcError, type RpcClient } from "../lib/rpc";
import type { Approval, Task } from "../lib/types";
import { formatAgo, formatExpiry, riskColor, riskRequiresSecondCode } from "../lib/labels";
import {
  Badge,
  Button,
  Dot,
  Icon,
  IconTile,
  Pressable,
  bodySize,
  captionSize,
  color,
  isWide,
  palette,
  radius,
  smallSize,
  space,
} from "./ui";

function toolIcon(tool: string | undefined): "mail" | "git" | "terminal" | "doc" {
  const value = String(tool ?? "").toLowerCase();
  if (value.includes("mail") || value.includes("email") || value.includes("im.")) return "mail";
  if (value.includes("git") || value.includes("pr") || value.includes("github")) return "git";
  if (value.includes("shell") || value.includes("exec") || value.includes("terminal")) return "terminal";
  return "doc";
}

function riskShort(risk: string | undefined): string {
  return String(risk ?? "R2").toUpperCase();
}

export function ApprovalInboxCard(props: {
  approval: Approval;
  taskTitle?: string;
  rpc: RpcClient;
  onOpen: () => void;
  onChanged: () => void;
  onAuthRequired: () => void;
  testID?: string;
}) {
  const wide = isWide();
  const busy = signal(false);
  const done = signal(false);
  const error = signal<string | null>(null);
  const action = () => props.approval.action ?? {};
  const title = () =>
    action().summary || action().tool || props.taskTitle || "待审批动作";
  const requiresCode = () => riskRequiresSecondCode(props.approval.risk);

  async function approve() {
    if (busy() || requiresCode()) {
      props.onOpen();
      return;
    }
    busy.set(true);
    error.set(null);
    try {
      await props.rpc.call("approval.respond", {
        approval_id: props.approval.id,
        decision: { kind: "approve" },
        decided_by: "mobile-web",
      });
      done.set(true);
      props.onChanged();
    } catch (caught) {
      if (caught instanceof RpcError && caught.authRequired) {
        props.onAuthRequired();
        return;
      }
      error.set(caught instanceof Error ? caught.message : String(caught));
    } finally {
      busy.set(false);
    }
  }

  return (
    <View
      testID={props.testID ?? `inbox-approval-${props.approval.id}`}
      style={{
        borderRadius: wide ? radius.lg : radius.xl,
        borderWidth: 1,
        borderColor: color.accentLine,
        backgroundColor: palette.surface,
        padding: wide ? space.md : space.lg,
        gap: wide ? 6 : 10,
      }}
    >
      <View style={{ flexDirection: "row", alignItems: "flex-start", gap: wide ? 10 : 12 }}>
        <IconTile
          icon={toolIcon(action().tool)}
          color={palette.accent}
          background={color.accentSurface}
          size={wide ? 30 : 42}
        />
        <View style={{ flex: 1, minWidth: 0, gap: 3 }}>
          <Text
            style={{
              fontSize: wide ? 14 : 17,
              lineHeight: wide ? 19 : 23,
              fontWeight: 600,
              color: palette.text,
              numberOfLines: 2,
            }}
          >
            {title()}
          </Text>
          <Text style={{ fontSize: captionSize(wide), color: palette.text2 }}>
            {props.taskTitle ? `${props.taskTitle} · ` : ""}
            {formatAgo(props.approval.requested_at)}
          </Text>
        </View>
        <Badge
          text={riskShort(props.approval.risk)}
          color={riskColor(props.approval.risk)}
          background={color.accentSurface}
        />
      </View>

      {action().preview || action().summary ? (
        <Text
          style={{
            fontSize: smallSize(wide),
            lineHeight: smallSize(wide) + 7,
            color: palette.text2,
            numberOfLines: 3,
          }}
        >
          {String(action().preview || action().summary || "")}
        </Text>
      ) : null}

      {action().impact ? (
        <Text style={{ fontSize: captionSize(wide), color: palette.text3, numberOfLines: 2 }}>
          影响：{String(action().impact)}
        </Text>
      ) : null}

      {error() ? (
        <Text style={{ fontSize: captionSize(wide), color: palette.red }}>{error()}</Text>
      ) : null}

      <View style={{ flexDirection: "row", alignItems: "center", gap: wide ? 6 : 8 }}>
        <Text
          style={{
            flex: 1,
            fontSize: captionSize(wide),
            color: palette.red,
            fontWeight: 500,
          }}
        >
          {done() ? "已批准" : formatExpiry(props.approval.expires_at)}
        </Text>
        <Button
          label="查看"
          compact
          kind="quiet"
          onPress={props.onOpen}
          testID={`inbox-approval-open-${props.approval.id}`}
        />
        <Button
          label={busy() ? "处理中…" : requiresCode() ? "去审批" : done() ? "已批准" : "批准"}
          compact
          kind="primary"
          onPress={() => void approve()}
          disabled={busy() || done()}
          testID={`inbox-approval-approve-${props.approval.id}`}
        />
      </View>
    </View>
  );
}

export function NeedsInputCard(props: {
  task: Task;
  onOpen: () => void;
  testID?: string;
}) {
  const wide = isWide();
  return (
    <Pressable
      testID={props.testID ?? `inbox-input-${props.task.id}`}
      label={`查看需要补充的任务：${props.task.title}`}
      onPress={props.onOpen}
      style={{
        flexDirection: "row",
        alignItems: "center",
        gap: wide ? 10 : 12,
        padding: wide ? space.md : space.lg,
        borderRadius: wide ? radius.lg : radius.xl,
        borderWidth: 1,
        borderColor: color.accentLine,
        backgroundColor: palette.surface,
      }}
    >
      <IconTile
        icon="alert"
        color={palette.accent}
        background={color.accentSurface}
        size={wide ? 30 : 38}
      />
      <View style={{ flex: 1, minWidth: 0, gap: 2 }}>
        <Text
          style={{
            fontSize: wide ? 13.5 : 16,
            fontWeight: 600,
            color: palette.text,
            numberOfLines: 2,
          }}
        >
          {props.task.title}
        </Text>
        <Text style={{ fontSize: captionSize(wide), color: palette.text2 }}>
          等待你的补充 · {formatAgo(props.task.created_at)}
        </Text>
      </View>
      <Button label="回答" compact kind="quiet" onPress={props.onOpen} />
    </Pressable>
  );
}

export function SilentRow(props: {
  icon?: "channel" | "inbox" | "clock";
  title: string;
  meta?: string;
  onPress?: () => void;
  testID?: string;
}) {
  const wide = isWide();
  return (
    <Pressable
      testID={props.testID}
      label={props.title}
      onPress={props.onPress}
      style={{
        flexDirection: "row",
        alignItems: "center",
        gap: 10,
        paddingVertical: wide ? 8 : 12,
        borderBottomWidth: 1,
        borderBottomColor: palette.lineSoft,
      }}
    >
      <Icon name={props.icon ?? "channel"} size={wide ? 15 : 18} color={palette.text3} />
      <Text
        style={{ flex: 1, fontSize: smallSize(wide), color: palette.text2, numberOfLines: 1 }}
      >
        {props.title}
      </Text>
      {props.meta ? (
        <Text style={{ fontSize: captionSize(wide), color: palette.text3 }}>{props.meta}</Text>
      ) : null}
    </Pressable>
  );
}

export function CompletedRow(props: {
  task: Task;
  onOpen: () => void;
  testID?: string;
}) {
  const wide = isWide();
  return (
    <Pressable
      testID={props.testID ?? `inbox-completed-${props.task.id}`}
      label={`查看回执：${props.task.title}`}
      onPress={props.onOpen}
      style={{
        flexDirection: "row",
        alignItems: "center",
        gap: 10,
        paddingVertical: wide ? 8 : 12,
        borderBottomWidth: 1,
        borderBottomColor: palette.lineSoft,
      }}
    >
      <View
        style={{
          width: wide ? 18 : 22,
          height: wide ? 18 : 22,
          borderRadius: radius.pill,
          borderWidth: 1.4,
          borderColor: "rgba(95,217,168,0.55)",
          alignItems: "center",
          justifyContent: "center",
        }}
      >
        <Icon name="check" size={wide ? 11 : 13} color={palette.green} stroke={1.8} />
      </View>
      <View style={{ flex: 1, minWidth: 0, gap: 1 }}>
        <Text
          style={{ fontSize: smallSize(wide), color: palette.text2, numberOfLines: 1 }}
        >
          {props.task.title}
        </Text>
        <Text style={{ fontSize: captionSize(wide), color: palette.text3 }}>
          {formatAgo(props.task.ended_at || props.task.created_at)}
        </Text>
      </View>
      <Text style={{ fontSize: captionSize(wide), color: palette.text3 }}>查看回执</Text>
    </Pressable>
  );
}

export function AnomalyCard(props: {
  title: string;
  detail: string;
  action?: string;
  onPress?: () => void;
  testID?: string;
}) {
  const wide = isWide();
  return (
    <View
      testID={props.testID}
      style={{
        flexDirection: "row",
        alignItems: "center",
        gap: 10,
        padding: wide ? space.md : space.lg,
        borderRadius: wide ? radius.md : radius.lg,
        borderWidth: 1,
        borderColor: "rgba(242,114,106,0.55)",
        backgroundColor: color.redSurface,
      }}
    >
      <View
        style={{
          width: 24,
          height: 24,
          borderRadius: radius.pill,
          borderWidth: 1.5,
          borderColor: palette.red,
          alignItems: "center",
          justifyContent: "center",
        }}
      >
        <Text style={{ fontSize: 13, fontWeight: 700, color: palette.red }}>!</Text>
      </View>
      <View style={{ flex: 1, gap: 2 }}>
        <Text style={{ fontSize: smallSize(wide), fontWeight: 600, color: palette.text }}>
          {props.title}
        </Text>
        <Text style={{ fontSize: captionSize(wide), color: palette.text2 }}>{props.detail}</Text>
      </View>
      {props.action ? (
        <Button label={props.action} compact kind="quiet" onPress={props.onPress} />
      ) : null}
    </View>
  );
}

export function QuietHoursBar(props: {
  interruptions: number;
  budget: number;
  onPress?: () => void;
}) {
  const wide = isWide();
  const ratio = props.budget > 0 ? Math.min(1, props.interruptions / props.budget) : 0;
  const slots = Math.max(1, Math.min(8, props.budget));
  return (
    <Pressable
      testID="inbox-quiet-hours"
      label="打开今日简报"
      onPress={props.onPress}
      style={{
        minHeight: wide ? 44 : 54,
        flexDirection: "row",
        alignItems: "center",
        gap: 10,
        paddingHorizontal: wide ? 12 : 14,
        borderRadius: wide ? radius.md : radius.lg,
        borderWidth: 1,
        borderColor: palette.line,
        backgroundColor: palette.surface,
      }}
    >
      <Text style={{ fontSize: smallSize(wide), color: palette.text2 }}>今日打断</Text>
      <View style={{ flex: 1, flexDirection: "row", gap: 3 }}>
        {Array.from({ length: slots }).map((_, index) => (
          <View
            style={{
              flex: 1,
              height: 4,
              borderRadius: radius.pill,
              backgroundColor:
                index < Math.round(ratio * slots) ? palette.accent : palette.surface3,
            }}
          />
        ))}
      </View>
      <Text style={{ fontSize: smallSize(wide), fontWeight: 600, color: palette.accent }}>
        {props.interruptions} / {props.budget}
      </Text>
      <Text style={{ fontSize: captionSize(wide), color: palette.text3 }}>免打扰 22:00</Text>
      <Icon name="chevron" size={13} color={palette.text3} />
    </Pressable>
  );
}

export function LiveDotText(props: { children: string; color?: string }) {
  return (
    <View style={{ flexDirection: "row", alignItems: "center", gap: 6 }}>
      <Dot size={6} color={props.color} />
      <Text style={{ fontSize: smallSize(), color: palette.text2 }}>{props.children}</Text>
    </View>
  );
}

export function DueBadge(props: { expires?: string | null }) {
  return (
    <Text style={{ fontSize: bodySize(), color: palette.red }}>{formatExpiry(props.expires)}</Text>
  );
}
