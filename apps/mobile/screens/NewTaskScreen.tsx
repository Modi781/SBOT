import { Scroll, Text, View, signal } from "nsh";
import {
  Button,
  Card,
  Chip,
  FieldLabel,
  Icon,
  KeyValueRow,
  PageHeader,
  TextField,
  captionSize,
  color,
  isWide,
  pagePadding,
  palette,
  radius,
  smallSize,
  space,
} from "../components/ui";
import { RpcError, type RpcClient } from "../lib/rpc";
import { usePolling } from "../lib/poll";
import type { Task, TaskCreateResult, TaskGetResult } from "../lib/types";
import { formatAgo, stateColor, stateLabel } from "../lib/labels";

const SUGGESTIONS = [
  "整理今天的邮件并起草回复",
  "汇总本周发布说明，列出待确认事项",
  "检查 CI 失败原因并给出修复计划",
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
  const created = signal<Task | null>(null);
  const createdError = signal<string | null>(null);
  const createdLoading = signal(false);
  const wide = isWide();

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
      <PageHeader
        compact
        title="新建任务"
        subtitle="默认自主级别 L2 · 风险上限 R2"
        back={props.onBack}
      />
      <Scroll style={{ flex: 1 }}>
        <View
          style={{
            width: "100%",
            maxWidth: wide ? 720 : undefined,
            alignSelf: "center",
            paddingHorizontal: pagePadding(wide),
            paddingBottom: wide ? 30 : 40,
            gap: wide ? space.sm : space.md,
          }}
        >
          <Card>
            <FieldLabel
              text="任务内容"
              hint="描述目标、范围和验收标准。R2/R3 动作仍会在执行前请求审批。"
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
            <View style={{ flexDirection: "row", alignItems: "center" }}>
              <Text style={{ flex: 1, fontSize: captionSize(wide), color: palette.text3 }}>
                第一行会作为任务标题
              </Text>
              <Text style={{ fontSize: captionSize(wide), color: palette.text3 }}>
                {prompt().length} / 4000
              </Text>
            </View>
            {error() ? (
              <Text testID="new-task-error" style={{ fontSize: smallSize(wide), color: palette.red }}>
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

          <View style={{ gap: space.sm }}>
            <Text style={{ fontSize: captionSize(wide), color: palette.text3 }}>快速开始</Text>
            <View style={{ flexDirection: "row", gap: 6, flexWrap: "wrap" }}>
              {SUGGESTIONS.map((item) => (
                <Chip label={item} onPress={() => prompt.set(item)} />
              ))}
            </View>
          </View>

          <Card tone="quiet">
            <View style={{ flexDirection: "row", alignItems: "center", gap: 8 }}>
              <Icon name="shield" size={wide ? 14 : 17} color={palette.accent} />
              <Text style={{ flex: 1, fontSize: smallSize(wide), fontWeight: 600, color: palette.text }}>
                执行边界
              </Text>
            </View>
            <Text style={{ fontSize: captionSize(wide), lineHeight: captionSize(wide) + 6, color: palette.text2 }}>
              SBOT 在工作区内执行；只读与可逆动作可直接运行，外部副作用需 R2 审批，破坏性动作需
              R3 二次确认码。所有工具调用都会进入回执与审计。
            </Text>
          </Card>

          {created() ? (
            <Card testID="new-task-status" tone="green">
              <View style={{ flexDirection: "row", alignItems: "center", gap: space.sm }}>
                <View
                  style={{
                    width: 9,
                    height: 9,
                    borderRadius: radius.pill,
                    backgroundColor: stateColor(created()!.state),
                  }}
                />
                <Text style={{ flex: 1, fontSize: smallSize(wide) + 1, fontWeight: 600, color: palette.text }}>
                  {created()!.title}
                </Text>
                <Text style={{ fontSize: captionSize(wide), color: stateColor(created()!.state) }}>
                  {stateLabel(created()!.state)}
                </Text>
              </View>
              <KeyValueRow label="任务 ID" value={created()!.id} mono />
              <KeyValueRow label="创建" value={formatAgo(created()!.created_at)} />
              <Text style={{ fontSize: captionSize(wide), color: palette.text3 }}>
                {createdLoading()
                  ? "正在刷新执行状态…"
                  : "每 3 秒自动刷新；执行中的进展会出现在收件箱和任务时间线。"}
              </Text>
              {createdError() ? (
                <Text style={{ fontSize: smallSize(wide), color: palette.red }}>{createdError()}</Text>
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
