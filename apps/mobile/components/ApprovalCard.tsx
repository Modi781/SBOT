import { Text, View, signal } from "nsh";
import { Button, Card, FieldLabel, TextField } from "./ui";
import type { Approval, ApprovalRespondResult } from "../lib/types";
import { RpcError, type RpcClient } from "../lib/rpc";
import { formatExpiry, riskColor, riskLabel, riskRequiresSecondCode } from "../lib/labels";
import { fontSize, monoFamily, palette, radius, space } from "../theme";

export function ApprovalCard(props: {
  approval: Approval;
  rpc: RpcClient;
  onChanged: () => void;
  onAuthRequired: () => void;
  showTaskLink?: boolean;
}) {
  const code = signal("");
  const busy = signal(false);
  const error = signal<string | null>(null);
  const requiresCode = () => riskRequiresSecondCode(props.approval.risk);
  const actionLabel = () =>
    props.approval.action?.summary || props.approval.action?.tool || "未命名动作";

  async function respond(kind: "approve" | "reject") {
    if (busy()) return;
    const second = code().replace(/\D/g, "");
    if (requiresCode() && second.length !== 6) {
      error.set("R3 审批需要输入 6 位二次确认码。");
      return;
    }
    busy.set(true);
    error.set(null);
    try {
      const result = await props.rpc.call<ApprovalRespondResult>("approval.respond", {
        approval_id: props.approval.id,
        decision: kind === "approve" ? { kind: "approve" } : { kind: "reject", reason: null },
        decided_by: "mobile-web",
        ...(requiresCode() ? { second_code: second } : {}),
      });
      code.set("");
      if (result?.approval?.id) {
        // The parent reloads task.get/approval.list; no local merge needed.
      }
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
    <Card testID={`approval-card-${props.approval.id}`}>
      <View style={{ flexDirection: "row", alignItems: "center", gap: space.sm }}>
        <View
          style={{
            paddingHorizontal: space.sm,
            paddingVertical: 3,
            borderRadius: radius.pill,
            backgroundColor: palette.surface3,
          }}
        >
          <Text style={{ fontSize: fontSize.caption, fontWeight: 600, color: riskColor(props.approval.risk) }}>
            {riskLabel(props.approval.risk)}
          </Text>
        </View>
        <Text style={{ flex: 1, fontSize: fontSize.caption, color: palette.text3 }}>
          {formatExpiry(props.approval.expires_at)}
        </Text>
      </View>
      <Text style={{ fontSize: fontSize.body + 1, fontWeight: 600, color: palette.text }}>
        {actionLabel()}
      </Text>
      {props.approval.action?.tool ? (
        <Text style={{ fontSize: fontSize.caption, color: palette.text3, fontFamily: monoFamily }}>
          {props.approval.action.tool}
        </Text>
      ) : null}
      {props.approval.action?.impact ? (
        <Text style={{ fontSize: fontSize.caption + 1, color: palette.text2 }}>
          影响：{props.approval.action.impact}
        </Text>
      ) : null}
      {props.approval.action?.preview ? (
        <View
          style={{
            backgroundColor: palette.surface2,
            borderRadius: radius.sm,
            padding: space.sm,
            borderWidth: 1,
            borderColor: palette.line,
          }}
        >
          <Text
            style={{
              fontSize: fontSize.caption,
              color: palette.text2,
              fontFamily: monoFamily,
              numberOfLines: 6,
            }}
          >
            {props.approval.action.preview}
          </Text>
        </View>
      ) : null}
      {props.showTaskLink ? (
        <Text style={{ fontSize: fontSize.caption, color: palette.text3 }}>
          任务 {props.approval.task_id}
        </Text>
      ) : null}

      {requiresCode() ? (
        <View style={{ gap: space.xs }}>
          <FieldLabel
            text="6 位二次确认码（R3）"
            hint="由本机桌面控制台显示；输入后批准或拒绝。"
          />
          <TextField
            testID={`approval-code-${props.approval.id}`}
            value={code()}
            onChange={(value) => code.set(value.replace(/\D/g, "").slice(0, 6))}
            placeholder="000000"
            keyboardType="number-pad"
            maxLength={6}
            accessibilityLabel="R3 六位二次确认码"
          />
        </View>
      ) : null}

      {error() ? (
        <Text
          testID={`approval-error-${props.approval.id}`}
          style={{ fontSize: fontSize.caption + 1, color: palette.red }}
        >
          {error()}
        </Text>
      ) : null}

      <View style={{ flexDirection: "row", gap: space.sm, marginTop: space.xs }}>
        <View style={{ flex: 1 }}>
          <Button
            testID={`approval-approve-${props.approval.id}`}
            label={busy() ? "处理中…" : requiresCode() && code().length !== 6 ? "输入确认码后批准" : "批准"}
            onPress={() => respond("approve")}
            kind="primary"
            disabled={busy() || (requiresCode() && code().length !== 6)}
          />
        </View>
        <View style={{ flex: 1 }}>
          <Button
            testID={`approval-reject-${props.approval.id}`}
            label="拒绝"
            onPress={() => respond("reject")}
            kind="danger"
            disabled={busy() || (requiresCode() && code().length !== 6)}
          />
        </View>
      </View>
    </Card>
  );
}
