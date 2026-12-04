// New task composer for the phone. The default mandate is L2 with an R2 risk
// ceiling, matching the design's autonomy defaults.

import { Input } from "nsh/base";
import { Scroll, View, signal } from "nsh";
import { Icon } from "../components/icons";
import {
  Button,
  Chip,
  ErrorBanner,
  Mono,
  Pressable,
  StatusDot,
  T,
} from "../components/design";
import { MobileHeaderBar } from "../components/shell";
import { RpcError, type RpcClient } from "../lib/rpc";
import type { TaskCreateResult } from "../lib/types";
import { fontSize, monoFamily, palette, radius } from "../theme";

const SUGGESTIONS = [
  "整理本周发布说明并列出待确认事项",
  "汇总竞品定价变化，生成简报",
  "检查 CI 失败原因并起草修复方案",
];

export function NewTaskScreen(props: {
  rpc: RpcClient;
  onBack: () => void;
  onOpenTask: (taskId: string) => void;
  onAuthRequired: () => void;
}) {
  const prompt = signal("");
  const busy = signal(false);
  const error = signal<string | null>(null);
  const autonomy = signal("L2");
  const risk = signal("R2");

  async function submit() {
    const value = prompt().trim();
    if (!value) {
      error.set("请输入任务内容。");
      return;
    }
    if (busy()) return;
    busy.set(true);
    error.set(null);
    try {
      const firstLine = value.split("\n")[0]?.trim() || "移动端任务";
      const title = firstLine.length > 60 ? `${firstLine.slice(0, 60)}…` : firstLine;
      const result = await props.rpc.call<TaskCreateResult>("task.create", {
        title,
        input: value,
        autonomy: autonomy(),
        risk_ceiling: risk(),
      });
      prompt.set("");
      props.onOpenTask(result.task.id);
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
    <View testID="new-task-screen" style={{ flex: 1, backgroundColor: palette.bg }}>
      <MobileHeaderBar title="新建任务" onBack={props.onBack} />
      <Scroll style={{ flex: 1 }}>
        <View style={{ paddingHorizontal: 20, paddingTop: 6, paddingBottom: 12, gap: 12 }}>
          <T style={{ fontSize: fontSize.screen, fontWeight: 600, letterSpacing: -0.5 }}>
            要 Agent 做什么？
          </T>
          <View style={{ flexDirection: "row", alignItems: "center", gap: 6 }}>
            <StatusDot color={palette.green} />
            <T style={{ fontSize: fontSize.body, color: palette.text2 }}>
              {`${autonomy()} 审批执行 · 风险上限 ${risk()} · 高风险动作仍会请求审批`}
            </T>
          </View>

          <View
            style={{
              backgroundColor: palette.surface,
              borderWidth: 1,
              borderColor: palette.line,
              borderRadius: radius.lg,
              padding: 12,
              gap: 8,
            }}
          >
            <Input
              testID="new-task-prompt"
              value={prompt()}
              onChange={(event) => prompt.set(event.value.slice(0, 4000))}
              placeholder="例如：整理本周的发布说明，生成摘要并列出待确认事项…"
              multiline
              maxLength={4000}
              accessibilityLabel="任务内容"
              style={{
                minHeight: 150,
                backgroundColor: palette.surface2,
                borderWidth: 1,
                borderColor: palette.line,
                borderRadius: radius.md,
                color: palette.text,
                fontSize: fontSize.body + 1,
                paddingHorizontal: 10,
                paddingVertical: 9,
                textAlignVertical: "top",
                placeholderColor: palette.text3,
                caretColor: palette.accent,
              }}
            />
            <View style={{ flexDirection: "row", alignItems: "center", justifyContent: "space-between" }}>
              <View style={{ flexDirection: "row", alignItems: "center", gap: 6 }}>
                <Icon name="paperclip" size={12} color={palette.text3} />
                <T style={{ fontSize: fontSize.micro, color: palette.text3 }}>附件与 @设备 在 M2 开放</T>
              </View>
              <Mono style={{ fontSize: fontSize.micro, color: palette.text3 }}>
                {`${prompt().length} / 4000`}
              </Mono>
            </View>
          </View>

          <View style={{ flexDirection: "row", gap: 6 }}>
            {["L1", "L2", "L3"].map((level) => (
              <Chip
                label={level}
                active={autonomy() === level}
                onPress={() => autonomy.set(level)}
              />
            ))}
            <View style={{ flex: 1 }} />
            {["R1", "R2", "R3"].map((level) => (
              <Chip label={level} active={risk() === level} onPress={() => risk.set(level)} />
            ))}
          </View>

          {error() ? <ErrorBanner message={error()!} /> : null}

          <Button
            label={busy() ? "正在创建任务…" : "发给 Agent"}
            kind="primary"
            size="lg"
            icon="send"
            onPress={submit}
            disabled={busy()}
            testID="new-task-submit"
            style={{ width: "100%" }}
          />

          <View style={{ gap: 6, paddingTop: 4 }}>
            <T style={{ fontSize: fontSize.caption, color: palette.text3 }}>试试这些</T>
            {SUGGESTIONS.map((text) => (
              <Pressable
                key={text}
                label={text}
                onPress={() => prompt.set(text)}
                style={{
                  minHeight: 0,
                  minWidth: 0,
                  flexDirection: "row",
                  alignItems: "center",
                  gap: 7,
                  backgroundColor: palette.surface,
                  borderWidth: 1,
                  borderColor: palette.line,
                  borderRadius: radius.md,
                  paddingHorizontal: 10,
                  paddingVertical: 8,
                }}
              >
                <Icon name="sparkles" size={12} color={palette.text3} />
                <T style={{ flex: 1, fontSize: fontSize.caption, color: palette.text2 }}>{text}</T>
                <Icon name="chevron-right" size={11} color={palette.text3} />
              </Pressable>
            ))}
          </View>
        </View>
      </Scroll>
    </View>
  );
}
