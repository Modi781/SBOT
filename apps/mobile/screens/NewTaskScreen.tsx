import { Scroll, Text, View, signal } from "nsh";
import { Button, Card, FieldLabel, KeyValueRow, ScreenHeader, TextField } from "../components/ui";
import { RpcError, type RpcClient } from "../lib/rpc";
import { usePolling } from "../lib/poll";
import type { Task, TaskCreateResult, TaskGetResult } from "../lib/types";
import { formatAgo, stateColor, stateLabel } from "../lib/labels";
import { fontSize, palette, radius, space } from "../theme";

export function NewTaskScreen(props: {
  rpc: RpcClient;
  onBack: () => void;
  onOpenTask: (taskId: string) => void;
  onAuthRequired: () => void;
}) {
  const prompt = signal("");
  const busy = signal(false);
  const error = signal<string | null>(null);
  const created = signal<Task | null>(null);
  const createdError = signal<string | null>(null);
  const createdLoading = signal(false);

  async function followStatus() {
    const task = created();
    if (!task) return;
    createdLoading.set(true);
    try {
      const result = await props.rpc.call<TaskGetResult>("task.get", { task_id: task.id });
      created.set(result.task);
      createdError.set(null);
    } catch (caught) {
      if (caught instanceof RpcError && caught.authRequired) {
        props.onAuthRequired();
        return;
      }
      createdError.set(caught instanceof Error ? caught.message : String(caught));
    } finally {
      createdLoading.set(false);
    }
  }

  usePolling(followStatus);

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
        autonomy: "L2",
        risk_ceiling: "R2",
      });
      created.set(result.task);
      createdError.set(null);
      prompt.set("");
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
      <ScreenHeader
        title="新建任务"
        subtitle="默认自主级别 L2 · 风险上限 R2"
        onBack={props.onBack}
      />
      <Scroll style={{ flex: 1 }}>
        <View style={{ padding: space.lg, gap: space.md }}>
          <Card>
            <FieldLabel
              text="任务内容"
              hint="描述目标、范围和验收标准。高风险动作仍会在执行前请求审批。"
            />
            <TextField
              testID="new-task-prompt"
              value={prompt()}
              onChange={(value) => prompt.set(value)}
              placeholder="例如：整理本周的发布说明，生成摘要并列出待确认事项…"
              multiline
              maxLength={4000}
              accessibilityLabel="任务内容"
            />
            <Text style={{ fontSize: fontSize.caption, color: palette.text3, textAlign: "right" }}>
              {prompt().length} / 4000
            </Text>
            {error() ? (
              <Text testID="new-task-error" style={{ fontSize: fontSize.caption + 1, color: palette.red }}>
                {error()}
              </Text>
            ) : null}
            <Button
              testID="new-task-submit"
              label={busy() ? "正在创建…" : "创建任务"}
              kind="primary"
              onPress={() => void submit()}
              disabled={busy()}
            />
          </Card>

          {created() ? (
            <Card testID="new-task-status">
              <View style={{ flexDirection: "row", alignItems: "center", gap: space.sm }}>
                <View
                  style={{
                    width: 8,
                    height: 8,
                    borderRadius: radius.pill,
                    backgroundColor: stateColor(created()!.state),
                  }}
                />
                <Text style={{ flex: 1, fontSize: fontSize.body + 1, fontWeight: 600, color: palette.text }}>
                  {created()!.title}
                </Text>
                <Text style={{ fontSize: fontSize.caption, color: stateColor(created()!.state) }}>
                  {stateLabel(created()!.state)}
                </Text>
              </View>
              <KeyValueRow label="任务 ID" value={created()!.id} mono />
              <KeyValueRow label="创建" value={formatAgo(created()!.created_at)} />
              <Text style={{ fontSize: fontSize.caption, color: palette.text3 }}>
                {createdLoading()
                  ? "正在刷新执行状态…"
                  : "每 3 秒自动刷新；执行中的进展会出现在收件箱和任务时间线。"}
              </Text>
              {createdError() ? (
                <Text style={{ fontSize: fontSize.caption + 1, color: palette.red }}>
                  {createdError()}
                </Text>
              ) : null}
              <Button
                testID="new-task-open"
                label="查看任务详情"
                onPress={() => props.onOpenTask(created()!.id)}
                kind="secondary"
              />
            </Card>
          ) : null}
        </View>
      </Scroll>
    </View>
  );
}
