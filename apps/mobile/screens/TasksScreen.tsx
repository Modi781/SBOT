import { List, Text, View, signal } from "nsh";
import { Button, EmptyState, ErrorState, LoadingState, Pressable, ScreenHeader } from "../components/ui";
import { TaskRow } from "../components/TaskRow";
import { RpcError, type RpcClient } from "../lib/rpc";
import { usePolling } from "../lib/poll";
import type { Task, TaskListResult } from "../lib/types";
import { isActiveState, isDoneState } from "../lib/labels";
import { fontSize, palette, radius, space, touchTarget } from "../theme";

type Filter = "all" | "active" | "done";

export function TasksScreen(props: {
  rpc: RpcClient;
  onOpenTask: (taskId: string) => void;
  onNewTask: () => void;
  onAuthRequired: () => void;
}) {
  const tasks = signal<Task[]>([]);
  const loading = signal(true);
  const loaded = signal(false);
  const refreshing = signal(false);
  const error = signal<string | null>(null);
  const filter = signal<Filter>("all");
  let inFlight = false;

  async function load() {
    if (inFlight) return;
    inFlight = true;
    if (!loaded()) loading.set(true);
    refreshing.set(true);
    try {
      const result = await props.rpc.call<TaskListResult>("task.list", { limit: 100 });
      tasks.set(result.tasks ?? []);
      error.set(null);
      loaded.set(true);
    } catch (caught) {
      if (caught instanceof RpcError && caught.authRequired) {
        props.onAuthRequired();
        return;
      }
      error.set(caught instanceof Error ? caught.message : String(caught));
    } finally {
      inFlight = false;
      loading.set(false);
      refreshing.set(false);
    }
  }

  usePolling(load);

  const visible = () => {
    const all = tasks();
    switch (filter()) {
      case "active":
        return all.filter((task) => isActiveState(task.state));
      case "done":
        return all.filter((task) => isDoneState(task.state));
      default:
        return all;
    }
  };

  const filters: { key: Filter; label: string }[] = [
    { key: "all", label: "全部" },
    { key: "active", label: "进行中" },
    { key: "done", label: "已完成" },
  ];

  return (
    <View testID="tasks-screen" style={{ flex: 1, backgroundColor: palette.bg }}>
      <ScreenHeader
        title="任务"
        subtitle={`共 ${tasks().length} 个任务`}
        right={<Button label="新建" compact kind="primary" onPress={props.onNewTask} testID="tasks-new" />}
      />
      <View
        style={{
          flexDirection: "row",
          gap: space.xs,
          paddingHorizontal: space.lg,
          paddingVertical: space.sm,
          borderBottomWidth: 1,
          borderBottomColor: palette.line,
        }}
      >
        {filters.map((item) => (
          <Pressable
            testID={`tasks-filter-${item.key}`}
            label={`筛选：${item.label}`}
            selected={filter() === item.key}
            onPress={() => filter.set(item.key)}
            style={{
              flex: 1,
              height: touchTarget,
              borderRadius: radius.md,
              alignItems: "center",
              justifyContent: "center",
              backgroundColor: filter() === item.key ? palette.accent : palette.surface2,
            }}
          >
            <Text
              style={{
                fontSize: fontSize.body,
                fontWeight: 600,
                color: filter() === item.key ? palette.bg : palette.text2,
              }}
            >
              {item.label}
            </Text>
          </Pressable>
        ))}
      </View>

      {error() ? (
        <View style={{ padding: space.lg }}>
          <ErrorState message={error()!} onRetry={() => void load()} />
        </View>
      ) : null}

      {loading() && !loaded() ? (
        <LoadingState />
      ) : (
        <List
          testID="tasks-list"
          style={{ flex: 1 }}
          contentStyle={{ padding: space.lg, gap: space.sm }}
          each={visible()}
          keyExtractor={(task) => task.id}
          refreshing={refreshing()}
          onRefresh={() => void load()}
          empty={
            <View style={{ padding: space.lg }}>
              <EmptyState
                title={filter() === "all" ? "还没有任务" : "没有符合条件的任务"}
                detail={
                  filter() === "all"
                    ? "创建一个任务，SBOT 会在执行前向你确认高风险动作。"
                    : "切换筛选条件，或新建一个任务。"
                }
                action={<Button label="新建任务" onPress={props.onNewTask} testID="tasks-empty-new" />}
              />
            </View>
          }
        >
          {(task) => (
            <TaskRow
              task={task()}
              onPress={() => props.onOpenTask(task().id)}
              testID={`tasks-row-${task().id}`}
            />
          )}
        </List>
      )}
    </View>
  );
}
