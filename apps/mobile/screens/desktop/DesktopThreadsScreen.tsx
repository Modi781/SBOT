// 11 · 桌面 · 线程中心 — subscriptions and task-bound threads from
// subscriptions.list/threads.get, with the quote chain (source message,
// task, artifact, project) and unsubscribe/continue actions.

import { Input } from "nsh/base";
import { Scroll, View, signal, windowSize } from "nsh";
import { Icon, type IconName } from "../../components/icons";
import {
  Button,
  Chip,
  EmptyState,
  ErrorBanner,
  LoadingState,
  Mono,
  Pressable,
  StatusDot,
  T,
} from "../../components/design";
import { RpcClient, RpcError } from "../../lib/rpc";
import { usePolling } from "../../lib/poll";
import { formatAgo, shortId, stateLabel } from "../../lib/labels";
import { palette } from "../../theme";

type TaskRecord = {
  id: string;
  title: string;
  state: string;
  thread_id?: string | null;
  project_id?: string | null;
  created_at?: string;
  ended_at?: string | null;
};

interface TaskListResult {
  tasks: TaskRecord[];
}

interface SubscriptionRecord {
  id: string;
  kind: string;
  target: string;
  thread_id?: string | null;
  label?: string | null;
  state: string;
  created_by?: string;
  created_at?: string;
  updated_at?: string;
  last_activity_at?: string | null;
}

interface SubscriptionView extends SubscriptionRecord {
  direct_pass: boolean;
  task_id?: string | null;
}

interface SubscriptionListResult {
  subscriptions: SubscriptionView[];
}

interface SubscriptionResult {
  subscription: SubscriptionRecord;
}

interface NotificationRecord {
  id: string;
  category: string;
  state: string;
  title: string;
  body: string;
  payload?: Record<string, unknown>;
  created_at?: string;
  read_at?: string | null;
}

interface NotificationListResult {
  notifications: NotificationRecord[];
}

interface ProjectRecord {
  id: string;
  name: string;
}

interface ProjectListResult {
  projects: ProjectRecord[];
}

interface ThreadTrigger {
  id: string;
  external_id?: string | null;
  actor?: string | null;
  received_at: string;
  text: string;
  clipped: boolean;
}

interface ThreadTask {
  id: string;
  title: string;
  state: string;
  created_at: string;
  ended_at?: string | null;
}

interface ThreadDetail {
  thread: {
    id: string;
    channel_id: string;
    external_id: string;
    title?: string | null;
    state: string;
    created_at?: string;
  };
  channel?: { id: string; kind: string };
  triggers: ThreadTrigger[];
  tasks: ThreadTask[];
  subscriptions: SubscriptionRecord[];
  direct_pass_task?: string | null;
  project?: { id: string; name: string } | null;
  generated_at?: string;
}

interface ArtifactRecord {
  id: string;
  task_id?: string;
  kind: string;
  uri?: string;
  name?: string;
  metadata?: Record<string, unknown>;
  created_at?: string;
}

interface TaskDetail {
  artifacts: ArtifactRecord[];
}

type ThreadFilter = "all" | "unread" | "muted" | "archived";
type SortMode = "unread" | "recent";
type NewKind = "thread" | "pr" | "email_thread" | "group_topic";

interface ThreadRowModel {
  key: string;
  threadId?: string;
  icon: IconName;
  source: string;
  name: string;
  detail: string;
  link?: string;
  unread: number;
  state: string;
  taskId?: string;
  taskState?: string;
  subscriptionId?: string;
  sortAt: number;
}

const FILTERS: { key: ThreadFilter; label: string }[] = [
  { key: "all", label: "全部" },
  { key: "unread", label: "未读" },
  { key: "muted", label: "已静默" },
  { key: "archived", label: "已退订" },
];

const KIND_LABELS: Record<string, string> = {
  thread: "线程",
  pr: "GitHub PR",
  email_thread: "邮件",
  group_topic: "群聊",
};

const KIND_ICONS: Record<string, IconName> = {
  thread: "git-branch",
  pr: "git-pull-request",
  email_thread: "mail",
  group_topic: "message-square",
  task: "list-checks",
};

function errorText(caught: unknown): string {
  return caught instanceof Error ? caught.message : String(caught);
}

function fileName(uri: string): string {
  const clean = uri.split(/[?#]/)[0] ?? uri;
  const parts = clean.split(/[\\/]/);
  return parts[parts.length - 1] || uri;
}

function stateLabelForThread(state: string): string {
  switch (state) {
    case "active":
      return "已订阅";
    case "muted":
      return "已静默";
    case "archived":
      return "已退订";
    case "task":
      return "任务线程";
    case "closed":
      return "已关闭";
    default:
      return stateLabel(state);
  }
}

function kindIcon(kind: string): IconName {
  return KIND_ICONS[kind] ?? "git-branch";
}

function kindLabel(kind: string): string {
  return KIND_LABELS[kind] ?? kind;
}

function ThreadCard(props: {
  row: ThreadRowModel;
  selected: boolean;
  onPress: () => void;
}) {
  return (
    <Pressable
      label={`线程 ${props.row.name}`}
      onPress={props.onPress}
      style={{
        minHeight: 0,
        minWidth: 0,
        height: 57,
        flexDirection: "row",
        alignItems: "center",
        gap: 10,
        paddingHorizontal: 12,
        paddingVertical: 10,
        backgroundColor: props.selected ? palette.surface2 : palette.surface,
        borderWidth: 1,
        borderColor: props.selected ? palette.lineStrong : palette.line,
        borderRadius: 9,
      }}
      hoverStyle={{ backgroundColor: palette.surface2 }}
    >
      <View
        style={{
          width: 32,
          height: 32,
          borderRadius: 8,
          backgroundColor: palette.surface3,
          alignItems: "center",
          justifyContent: "center",
          flexShrink: 0,
        }}
      >
        <Icon name={props.row.icon} size={15} color={palette.text2} />
      </View>
      <View style={{ flex: 1, minWidth: 0, gap: 2 }}>
        <View style={{ flexDirection: "row", alignItems: "center", gap: 6 }}>
          <T style={{ fontSize: 8.5, color: palette.text3 }} numberOfLines={1}>
            {props.row.source}
          </T>
          <T style={{ flex: 1, fontSize: 10.5, fontWeight: 600 }} numberOfLines={1}>
            {props.row.name}
          </T>
        </View>
        <T style={{ fontSize: 8.5, color: palette.text3 }} numberOfLines={1}>
          {props.row.detail}
        </T>
        {props.row.link ? (
          <T style={{ fontSize: 8.5, color: palette.accent }} numberOfLines={1}>
            {props.row.link}
          </T>
        ) : null}
      </View>
      <View style={{ alignItems: "flex-end", gap: 3, flexShrink: 0 }}>
        {props.row.unread > 0 ? (
          <View
            style={{
              minWidth: 18,
              height: 16,
              borderRadius: 10,
              backgroundColor: palette.accent,
              alignItems: "center",
              justifyContent: "center",
              paddingHorizontal: 5,
            }}
          >
            <T style={{ fontSize: 8.5, fontWeight: 600, color: palette.accentInk }} numberOfLines={1}>
              {String(props.row.unread)}
            </T>
          </View>
        ) : (
          <View style={{ height: 16 }} />
        )}
        <T style={{ fontSize: 7.5, color: palette.text3 }} numberOfLines={1}>
          {stateLabelForThread(props.row.state)}
        </T>
      </View>
      <Icon name="chevron-right" size={12} color={palette.text3} />
    </Pressable>
  );
}

function HopCard(props: { index: number; label: string; title: string; meta: string; accent?: boolean }) {
  return (
    <View
      style={{
        flexDirection: "row",
        alignItems: "flex-start",
        gap: 8,
        backgroundColor: palette.surface2,
        borderWidth: 1,
        borderColor: props.accent ? "#4A3A1A" : palette.line,
        borderRadius: 8,
        padding: 9,
      }}
    >
      <View style={{ flex: 1, minWidth: 0, gap: 2 }}>
        <T style={{ fontSize: 8.5, color: palette.text3 }} numberOfLines={1}>
          {props.label}
        </T>
        <T style={{ fontSize: 9.5, fontWeight: props.accent ? 600 : 400, color: palette.text }} numberOfLines={2}>
          {props.title}
        </T>
        <T style={{ fontSize: 8, color: palette.text3 }} numberOfLines={1}>
          {props.meta}
        </T>
      </View>
      <Mono style={{ fontSize: 8, color: palette.text3 }}>{`0${props.index}`}</Mono>
    </View>
  );
}

function NewSubscriptionPanel(props: {
  kind: NewKind;
  target: string;
  label: string;
  busy: boolean;
  error: string | null;
  onKind: (kind: NewKind) => void;
  onTarget: (value: string) => void;
  onLabel: (value: string) => void;
  onCreate: () => void;
  onClose: () => void;
}) {
  const kinds: { key: NewKind; label: string }[] = [
    { key: "thread", label: "线程" },
    { key: "pr", label: "PR" },
    { key: "email_thread", label: "邮件" },
    { key: "group_topic", label: "群聊" },
  ];
  return (
    <View
      style={{
        backgroundColor: palette.surface,
        borderWidth: 1,
        borderColor: palette.lineStrong,
        borderRadius: 10,
        padding: 11,
        gap: 8,
      }}
    >
      <View style={{ flexDirection: "row", alignItems: "center", gap: 7 }}>
        <Icon name="plus" size={13} color={palette.accent} />
        <T style={{ flex: 1, fontSize: 10.5, fontWeight: 600 }}>新建订阅</T>
        <Pressable label="关闭" onPress={props.onClose} style={{ minHeight: 0, minWidth: 0 }}>
          <Icon name="x" size={12} color={palette.text3} />
        </Pressable>
      </View>
      <View style={{ flexDirection: "row", alignItems: "center", gap: 5 }}>
        {kinds.map((item) => (
          <Chip
            label={item.label}
            active={props.kind === item.key}
            onPress={() => props.onKind(item.key)}
          />
        ))}
      </View>
      <Input
        value={props.target}
        onChange={(event) => props.onTarget(event.value)}
        placeholder="外部线程标识、PR 链接或邮箱会话 ID"
        style={{
          height: 30,
          backgroundColor: palette.surface2,
          borderWidth: 1,
          borderColor: palette.line,
          borderRadius: 7,
          color: palette.text,
          fontSize: 10,
          paddingHorizontal: 9,
          placeholderColor: palette.text3,
          caretColor: palette.accent,
        }}
      />
      <Input
        value={props.label}
        onChange={(event) => props.onLabel(event.value)}
        placeholder="显示名称（可选）"
        style={{
          height: 30,
          backgroundColor: palette.surface2,
          borderWidth: 1,
          borderColor: palette.line,
          borderRadius: 7,
          color: palette.text,
          fontSize: 10,
          paddingHorizontal: 9,
          placeholderColor: palette.text3,
          caretColor: palette.accent,
        }}
      />
      <T style={{ fontSize: 8, color: palette.text3 }} numberOfLines={2}>
        绑定到已有线程由 daemon 在收到首条触发后完成；这里只登记关注目标。
      </T>
      {props.error ? <ErrorBanner message={props.error} /> : null}
      <View style={{ flexDirection: "row", justifyContent: "flex-end", gap: 6 }}>
        <Button label="取消" kind="quiet" size="sm" onPress={props.onClose} />
        <Button label="创建订阅" kind="primary" size="sm" disabled={props.busy} onPress={props.onCreate} />
      </View>
    </View>
  );
}

export function DesktopThreadsScreen(props: {
  rpc: RpcClient;
  onAuthRequired: () => void;
}) {
  const loading = signal(true);
  const loaded = signal(false);
  const error = signal<string | null>(null);
  const actionError = signal<string | null>(null);
  const rows = signal<ThreadRowModel[]>([]);
  const subscriptions = signal<SubscriptionRecord[]>([]);
  const selectedKey = signal<string | null>(null);
  const detail = signal<ThreadDetail | null>(null);
  const artifact = signal<ArtifactRecord | null>(null);
  const detailLoading = signal(false);
  const filter = signal<ThreadFilter>("all");
  const sortMode = signal<SortMode>("unread");
  const busy = signal(false);
  const unsubscribeArmed = signal(false);
  const rulesOpen = signal(false);
  const newSubOpen = signal(false);
  const newKind = signal<NewKind>("thread");
  const newTarget = signal("");
  const newLabel = signal("");
  const newError = signal<string | null>(null);
  const creating = signal(false);
  let inFlight = false;
  let detailThreadId = "";
  let lastDetailAt = 0;

  function buildRows(
    tasks: TaskRecord[],
    subscriptions: SubscriptionView[],
    notifications: NotificationRecord[],
    projects: ProjectRecord[],
  ): ThreadRowModel[] {
    const taskById = new Map(tasks.map((task) => [task.id, task]));
    const projectName = (id: string | null | undefined) =>
      projects.find((project) => project.id === id)?.name ?? "";
    const unreadFor = (related: TaskRecord[]) => {
      const ids = new Set(related.map((task) => task.id));
      return notifications.filter((item) => {
        if (item.read_at) return false;
        const taskId = item.payload?.task_id;
        return typeof taskId === "string" && ids.has(taskId);
      }).length;
    };
    const sortedTasks = tasks
      .slice()
      .sort((left, right) => {
        const leftAt = Date.parse(left.created_at ?? "") || 0;
        const rightAt = Date.parse(right.created_at ?? "") || 0;
        return rightAt - leftAt;
      });
    const built: ThreadRowModel[] = [];
    const covered = new Set<string>();

    const orderedSubscriptions = subscriptions.slice().sort((left, right) => {
      const rank = (state: string): number =>
        state === "active" ? 0 : state === "muted" ? 1 : state === "archived" ? 2 : 3;
      if (rank(left.state) !== rank(right.state)) return rank(left.state) - rank(right.state);
      return (
        (Date.parse(right.last_activity_at ?? right.updated_at ?? "") || 0) -
        (Date.parse(left.last_activity_at ?? left.updated_at ?? "") || 0)
      );
    });
    for (const subscription of orderedSubscriptions) {
      const threadId = subscription.thread_id ?? undefined;
      if (threadId) {
        if (covered.has(threadId)) continue;
        covered.add(threadId);
      }
      const related = threadId
        ? sortedTasks.filter((task) => task.thread_id === threadId)
        : subscription.task_id
          ? sortedTasks.filter((task) => task.id === subscription.task_id)
          : [];
      const latest = related[0];
      const unread = unreadFor(related);
      const name = subscription.label || subscription.target || (threadId ? shortId(threadId) : "未命名订阅");
      const detailParts = [
        subscription.target,
        related.length ? `${related.length} 个任务` : "暂无任务",
        formatAgo(subscription.last_activity_at),
      ].filter(Boolean);
      const project = latest ? projectName(latest.project_id) : "";
      built.push({
        key: threadId ? `thread:${threadId}` : `sub:${subscription.id}`,
        threadId,
        icon: kindIcon(subscription.kind),
        source: kindLabel(subscription.kind),
        name,
        detail: detailParts.join(" · "),
        link: latest
          ? `关联任务 ${shortId(latest.id)} · ${latest.title}`
          : project
            ? `项目 ${project}`
            : undefined,
        unread,
        state: subscription.state,
        taskId: subscription.task_id ?? latest?.id,
        taskState: latest?.state ?? (subscription.task_id ? taskById.get(subscription.task_id)?.state : undefined),
        subscriptionId: subscription.id,
        sortAt: Date.parse(subscription.last_activity_at ?? latest?.created_at ?? subscription.updated_at ?? "") || 0,
      });
    }

    for (const task of sortedTasks) {
      const threadId = task.thread_id;
      if (!threadId || covered.has(threadId)) continue;
      const group = sortedTasks.filter((item) => item.thread_id === threadId);
      covered.add(threadId);
      const latest = group[0] ?? task;
      const unread = unreadFor(group);
      const project = projectName(latest.project_id);
      built.push({
        key: `thread:${threadId}`,
        threadId,
        icon: "list-checks",
        source: "任务线程",
        name: latest.title,
        detail: `${group.length} 个任务 · ${stateLabel(latest.state)} · ${formatAgo(latest.created_at)}`,
        link: project ? `项目 ${project}` : undefined,
        unread,
        state: "task",
        taskId: latest.id,
        taskState: latest.state,
        sortAt: Date.parse(latest.created_at ?? "") || 0,
      });
    }

    return built;
  }

  async function loadThread(row: ThreadRowModel | undefined, force: boolean) {
    if (!row?.threadId) {
      detail.set(null);
      artifact.set(null);
      detailThreadId = "";
      lastDetailAt = 0;
      return;
    }
    const stale = Date.now() - lastDetailAt > 10_000;
    if (!force && detailThreadId === row.threadId && detail() && !stale) return;
    if (detailLoading()) return;
    detailLoading.set(true);
    if (detailThreadId !== row.threadId) {
      detail.set(null);
      artifact.set(null);
    }
    detailThreadId = row.threadId;
    try {
      const result = await props.rpc.call<ThreadDetail>("threads.get", {
        thread_id: row.threadId,
      });
      detail.set(result);
      lastDetailAt = Date.now();
      const latest = result.tasks?.[0];
      if (latest) {
        const taskResult = await props.rpc
          .call<TaskDetail>("task.get", { task_id: latest.id })
          .catch(() => null);
        artifact.set(taskResult?.artifacts?.[0] ?? null);
      } else {
        artifact.set(null);
      }
    } catch (caught) {
      if (caught instanceof RpcError && caught.authRequired) {
        props.onAuthRequired();
        return;
      }
      actionError.set(errorText(caught));
      detail.set(null);
      artifact.set(null);
    } finally {
      detailLoading.set(false);
    }
  }

  async function load() {
    if (inFlight) return;
    inFlight = true;
    if (!loaded()) loading.set(true);
    try {
      const [taskResult, subscriptionResult, notificationResult, projectResult] = await Promise.all([
        props.rpc.call<TaskListResult>("task.list", { limit: 100 }),
        props.rpc.call<SubscriptionListResult>("subscriptions.list", { limit: 100 }),
        props.rpc.call<NotificationListResult>("notification.list", {
          include_dismissed: false,
          limit: 150,
        }).catch(() => null),
        props.rpc.call<ProjectListResult>("projects.list", { limit: 50 }).catch(() => null),
      ]);
      const built = buildRows(
        taskResult.tasks ?? [],
        subscriptionResult.subscriptions ?? [],
        notificationResult?.notifications ?? [],
        projectResult?.projects ?? [],
      );
      rows.set(built);
      subscriptions.set(subscriptionResult.subscriptions ?? []);
      if (!built.some((row) => row.key === selectedKey())) {
        selectedKey.set(built[0]?.key ?? null);
        unsubscribeArmed.set(false);
        detailThreadId = "";
        lastDetailAt = 0;
      }
      error.set(null);
      loaded.set(true);
      const selected = built.find((row) => row.key === selectedKey());
      if (selected?.threadId) void loadThread(selected, false);
    } catch (caught) {
      if (caught instanceof RpcError && caught.authRequired) {
        props.onAuthRequired();
        return;
      }
      error.set(errorText(caught));
    } finally {
      inFlight = false;
      loading.set(false);
    }
  }

  usePolling(load);

  const visibleRows = () => {
    const list = rows().filter((row) => {
      switch (filter()) {
        case "unread":
          return row.unread > 0;
        case "muted":
          return row.state === "muted";
        case "archived":
          return row.state === "archived";
        default:
          return true;
      }
    });
    return list.slice().sort((left, right) => {
      if (sortMode() === "unread" && right.unread !== left.unread) {
        return right.unread - left.unread;
      }
      return right.sortAt - left.sortAt;
    });
  };
  const countFor = (key: ThreadFilter) => {
    switch (key) {
      case "unread":
        return rows().filter((row) => row.unread > 0).length;
      case "muted":
        return rows().filter((row) => row.state === "muted").length;
      case "archived":
        return rows().filter((row) => row.state === "archived").length;
      default:
        return rows().length;
    }
  };
  const selectedRow = () => rows().find((row) => row.key === selectedKey()) ?? null;
  const selectedDetail = () => detail();
  const latestTask = () => selectedDetail()?.tasks?.[0] ?? null;
  const targetTask = () => {
    const id = selectedDetail()?.direct_pass_task ?? selectedRow()?.taskId ?? undefined;
    if (!id) return null;
    const fromDetail = (selectedDetail()?.tasks ?? []).find((task) => task.id === id);
    if (fromDetail) return fromDetail;
    const fromRows = rows().find((row) => row.taskId === id);
    return fromRows
      ? {
          id: fromRows.taskId as string,
          title: fromRows.name,
          state: fromRows.taskState ?? "unknown",
          created_at: "",
        }
      : null;
  };

  function selectRow(row: ThreadRowModel) {
    if (selectedKey() !== row.key) {
      selectedKey.set(row.key);
      unsubscribeArmed.set(false);
      detailThreadId = "";
      lastDetailAt = 0;
      void loadThread(row, true);
    }
  }

  async function unsubscribe() {
    const row = selectedRow();
    const subscriptionId = row?.subscriptionId ?? selectedDetail()?.subscriptions?.[0]?.id;
    if (!subscriptionId || busy()) return;
    if (!unsubscribeArmed()) {
      unsubscribeArmed.set(true);
      return;
    }
    busy.set(true);
    actionError.set(null);
    try {
      await props.rpc.call<SubscriptionResult>("subscriptions.update", {
        subscription_id: subscriptionId,
        state: "archived",
      });
      unsubscribeArmed.set(false);
      await load();
      const current = selectedRow();
      if (current) await loadThread(current, true);
    } catch (caught) {
      if (caught instanceof RpcError && caught.authRequired) {
        props.onAuthRequired();
        return;
      }
      actionError.set(errorText(caught));
    } finally {
      busy.set(false);
    }
  }

  async function continueTask() {
    const task = targetTask();
    if (!task || busy()) {
      actionError.set("该线程还没有绑定任务。");
      return;
    }
    busy.set(true);
    actionError.set(null);
    try {
      if (task.state === "paused") {
        await props.rpc.call("task.resume", { task_id: task.id });
      } else if (task.state === "waiting_input") {
        await props.rpc.call("task.send", { task_id: task.id, message: "继续" });
      } else if (task.state === "unknown") {
        actionError.set("无法读取任务状态，请刷新后重试。");
        return;
      } else {
        actionError.set(
          task.state === "running"
            ? "任务正在运行，无需继续。"
            : "任务已结束，请在任务页重新发起或查看回执。",
        );
        return;
      }
      await load();
      const current = selectedRow();
      if (current) await loadThread(current, true);
    } catch (caught) {
      if (caught instanceof RpcError && caught.authRequired) {
        props.onAuthRequired();
        return;
      }
      actionError.set(errorText(caught));
    } finally {
      busy.set(false);
    }
  }

  async function createSubscription() {
    const target = newTarget().trim();
    if (!target) {
      newError.set("请填写外部线程标识。");
      return;
    }
    if (creating()) return;
    creating.set(true);
    newError.set(null);
    try {
      await props.rpc.call<SubscriptionResult>("subscriptions.create", {
        kind: newKind(),
        target,
        ...(newLabel().trim() ? { label: newLabel().trim() } : {}),
      });
      newTarget.set("");
      newLabel.set("");
      newSubOpen.set(false);
      await load();
    } catch (caught) {
      if (caught instanceof RpcError && caught.authRequired) {
        props.onAuthRequired();
        return;
      }
      newError.set(errorText(caught));
    } finally {
      creating.set(false);
    }
  }

  const hops = () => {
    const data = selectedDetail();
    const trigger = data?.triggers?.[data.triggers.length - 1];
    const task = data?.tasks?.[0];
    const file = artifact();
    const project = data?.project;
    return [
      {
        label: "来源消息",
        title: trigger?.text || "暂无来源消息",
        meta: trigger
          ? `${trigger.actor ?? "未知发送者"} · ${formatAgo(trigger.received_at)}${trigger.clipped ? " · 已截断" : ""}`
          : "等待信道写入触发",
      },
      {
        label: "任务结论",
        title: task?.title || "暂无关联任务",
        meta: task
          ? `${stateLabel(task.state)} · ${formatAgo(task.ended_at ?? task.created_at)}`
          : "线程尚未绑定任务",
      },
      {
        label: "交付物",
        title: file
          ? typeof file.metadata?.name === "string"
            ? String(file.metadata.name)
            : file.name || fileName(file.uri ?? "")
          : "暂无产物",
        meta: file ? `${file.kind} · ${formatAgo(file.created_at)}` : "任务尚未生成产物",
      },
      {
        label: "项目归属",
        title: project?.name || "未归属项目",
        meta: `${subscriptions().length} 个订阅 · ${data?.tasks?.length ?? 0} 个任务`,
      },
    ];
  };

  const showInspector = () => windowSize().width >= 1240;
  const canUnsubscribe = () => {
    const row = selectedRow();
    if (!row || row.state === "archived") return false;
    const subscription =
      (selectedDetail()?.subscriptions ?? []).find((item) => item.id === row.subscriptionId) ??
      selectedDetail()?.subscriptions?.[0];
    return Boolean(row.subscriptionId || subscription?.id);
  };

  return (
    <View testID="desktop-threads-screen" style={{ flex: 1, flexDirection: "row", minHeight: 0, backgroundColor: palette.bg }}>
      <View style={{ flex: 1, minWidth: 0, paddingHorizontal: 26, paddingVertical: 18, gap: 12 }}>
        <View style={{ flexDirection: "row", alignItems: "flex-end", gap: 10 }}>
          <View style={{ flex: 1, minWidth: 0, gap: 4 }}>
            <T style={{ fontSize: 25, fontWeight: 600, letterSpacing: -0.5 }}>线程中心</T>
            <T style={{ fontSize: 11.5, color: palette.text2 }} numberOfLines={1}>
              关注群话题、邮件串与 PR；任务可以在原线程继续，也能随时退订。
            </T>
          </View>
          <Button
            label="订阅规则"
            kind="secondary"
            size="sm"
            onPress={() => rulesOpen.set(!rulesOpen())}
          />
          <Button
            label="新建订阅"
            kind="primary"
            size="sm"
            onPress={() => {
              newError.set(null);
              newSubOpen.set(true);
            }}
          />
        </View>

        {rulesOpen() ? (
          <View
            style={{
              backgroundColor: palette.surface,
              borderWidth: 1,
              borderColor: palette.line,
              borderRadius: 9,
              padding: 11,
              gap: 7,
            }}
          >
            <View style={{ flexDirection: "row", alignItems: "center", gap: 7 }}>
              <Icon name="git-branch" size={13} color={palette.accent} />
              <T style={{ flex: 1, fontSize: 10.5, fontWeight: 600 }}>订阅规则</T>
              <Pressable label="关闭规则" onPress={() => rulesOpen.set(false)} style={{ minHeight: 0, minWidth: 0 }}>
                <Icon name="x" size={12} color={palette.text3} />
              </Pressable>
            </View>
            <View style={{ flexDirection: "row", alignItems: "center", gap: 7 }}>
              <StatusDot color={palette.green} size={5} />
              <T style={{ flex: 1, fontSize: 9, color: palette.text2 }} numberOfLines={1}>
                自动订阅：任务涉及的线程默认订阅，绑定由 daemon 完成。
              </T>
            </View>
            <View style={{ flexDirection: "row", alignItems: "center", gap: 7 }}>
              <StatusDot color={palette.accent} size={5} />
              <T style={{ flex: 1, fontSize: 9, color: palette.text2 }} numberOfLines={1}>
                直通任务：订阅绑定活跃任务时，新触发会续到原任务，不新建。
              </T>
            </View>
            <View style={{ flexDirection: "row", alignItems: "center", gap: 7 }}>
              <StatusDot color={palette.text3} size={5} />
              <T style={{ flex: 1, fontSize: 9, color: palette.text2 }} numberOfLines={1}>
                退订：保留任务与引用链，订阅状态改为已退订。
              </T>
            </View>
          </View>
        ) : null}

        {newSubOpen() ? (
          <NewSubscriptionPanel
            kind={newKind()}
            target={newTarget()}
            label={newLabel()}
            busy={creating()}
            error={newError()}
            onKind={(kind) => {
              newKind.set(kind);
              newError.set(null);
            }}
            onTarget={(value) => {
              newTarget.set(value);
              newError.set(null);
            }}
            onLabel={(value) => {
              newLabel.set(value);
              newError.set(null);
            }}
            onCreate={() => void createSubscription()}
            onClose={() => newSubOpen.set(false)}
          />
        ) : null}

        <View style={{ flexDirection: "row", alignItems: "center", gap: 6 }}>
          {FILTERS.map((item) => (
            <Chip
              label={item.label}
              count={countFor(item.key)}
              active={filter() === item.key}
              onPress={() => filter.set(item.key)}
            />
          ))}
          <View style={{ flex: 1 }} />
          <Pressable
            label="切换排序"
            onPress={() => sortMode.set(sortMode() === "unread" ? "recent" : "unread")}
            style={{ minHeight: 0, minWidth: 0 }}
          >
            <T style={{ fontSize: 9, color: palette.text3 }} numberOfLines={1}>
              {sortMode() === "unread" ? "按未读优先 ⌄" : "按最近活动 ⌄"}
            </T>
          </Pressable>
        </View>

        {error() ? <ErrorBanner message={error()!} onRetry={() => void load()} /> : null}
        {actionError() ? <ErrorBanner message={actionError()!} /> : null}

        <Scroll style={{ flex: 1 }}>
          <View style={{ gap: 6, paddingBottom: 10 }}>
            {loading() && !loaded() ? <LoadingState label="正在读取线程…" /> : null}

            {loaded() && !rows().length ? (
              <EmptyState
                icon="git-branch"
                title="还没有线程"
                detail="订阅一个外部线程，或让任务绑定 thread_id 后，这里会出现引用链。"
                action={
                  <Button
                    label="新建订阅"
                    kind="primary"
                    size="sm"
                    onPress={() => {
                      newError.set(null);
                      newSubOpen.set(true);
                    }}
                  />
                }
              />
            ) : null}

            {loaded() && rows().length && !visibleRows().length ? (
              <EmptyState
                icon="filter"
                title="没有符合条件的线程"
                detail="切换筛选条件，或新建一条订阅。"
                compact
              />
            ) : null}

            {visibleRows().map((row) => (
              <ThreadCard
                row={row}
                selected={selectedKey() === row.key}
                onPress={() => selectRow(row)}
              />
            ))}
          </View>
        </Scroll>

        <View
          style={{
            height: 32,
            flexDirection: "row",
            alignItems: "center",
            gap: 8,
            paddingHorizontal: 10,
            backgroundColor: palette.surface,
            borderWidth: 1,
            borderColor: palette.line,
            borderRadius: 8,
          }}
        >
          <Icon name="refresh-cw" size={12} color={palette.text3} />
          <T style={{ flex: 1, fontSize: 9, color: palette.text3 }} numberOfLines={1}>
            自动订阅：任务涉及的线程默认订阅；退订后仍可在任务历史中找到引用链。
          </T>
          <View
            style={{
              flexDirection: "row",
              alignItems: "center",
              gap: 5,
              paddingHorizontal: 7,
              paddingVertical: 2,
              borderRadius: 10,
              backgroundColor: palette.greenSoft,
              borderWidth: 1,
              borderColor: "#1D3A2C",
            }}
          >
            <StatusDot color={palette.green} size={4} />
            <T style={{ fontSize: 8, color: palette.green }} numberOfLines={1}>
              默认开启
            </T>
          </View>
        </View>
      </View>

      {showInspector() ? (
        <View
          style={{
            width: 324,
            flexShrink: 0,
            backgroundColor: palette.surface,
            borderLeftWidth: 1,
            borderLeftColor: palette.line,
            paddingHorizontal: 18,
            paddingVertical: 20,
            gap: 12,
          }}
        >
          <View style={{ flexDirection: "row", alignItems: "center", gap: 7 }}>
            <Icon name="link-2" size={13} color={palette.accent} />
            <T style={{ flex: 1, fontSize: 10, fontWeight: 600, color: palette.text3, letterSpacing: 0.8 }} numberOfLines={1}>
              引用链 · CHAIN OF RECALL
            </T>
            <Mono style={{ fontSize: 8, color: palette.text3 }}>{`${rows().length} 条`}</Mono>
          </View>

          {selectedRow() ? (
            <View
              style={{
                backgroundColor: palette.surface2,
                borderWidth: 1,
                borderColor: "#4A3A1A",
                borderRadius: 10,
                padding: 11,
                gap: 7,
              }}
            >
              <View style={{ flexDirection: "row", alignItems: "center", gap: 7 }}>
                <T style={{ flex: 1, fontSize: 8.5, color: palette.text3 }} numberOfLines={1}>
                  {selectedRow()!.source}
                </T>
                <T style={{ fontSize: 8, color: palette.text3 }} numberOfLines={1}>
                  {stateLabelForThread(selectedRow()!.state)}
                </T>
              </View>
              <T style={{ fontSize: 12, fontWeight: 600 }} numberOfLines={2}>
                {selectedDetail()?.thread?.title || selectedRow()!.name}
              </T>
              <View style={{ flexDirection: "row", alignItems: "center", gap: 7 }}>
                <T style={{ flex: 1, fontSize: 8.5, color: palette.text3 }} numberOfLines={1}>
                  {selectedRow()!.unread > 0
                    ? `${selectedRow()!.detail} · ${selectedRow()!.unread} 未读`
                    : selectedRow()!.detail}
                </T>
                <T style={{ fontSize: 8.5, color: palette.accent }} numberOfLines={1}>
                  在原线程继续 →
                </T>
              </View>
            </View>
          ) : (
            <EmptyState
              icon="git-branch"
              title="选择一个线程"
              detail="左侧线程会展示它的来源、任务和产物引用链。"
              compact
            />
          )}

          {detailLoading() ? <LoadingState label="正在读取引用链…" compact /> : null}

          {selectedRow() && !detailLoading() ? (
            <Scroll style={{ flex: 1 }}>
              <View style={{ gap: 5, paddingBottom: 8 }}>
                {hops().map((hop, index) => (
                  <View style={{ gap: 5 }}>
                    <HopCard
                      index={index + 1}
                      label={hop.label}
                      title={hop.title}
                      meta={hop.meta}
                      accent={index === 0}
                    />
                    {index < hops().length - 1 ? (
                      <T style={{ fontSize: 9, color: palette.text3, textAlign: "center" }}>↓</T>
                    ) : null}
                  </View>
                ))}
              </View>
            </Scroll>
          ) : (
            <View style={{ flex: 1 }} />
          )}

          <View style={{ flexDirection: "row", alignItems: "center", gap: 8 }}>
            <Button
              label={unsubscribeArmed() ? "确认退订" : "退订"}
              kind="secondary"
              size="md"
              disabled={!canUnsubscribe() || busy()}
              onPress={() => void unsubscribe()}
              style={{ flex: 1 }}
            />
            <Button
              label="继续任务"
              kind="primary"
              size="md"
              disabled={!targetTask() || busy()}
              onPress={() => void continueTask()}
              style={{ flex: 1 }}
            />
          </View>
          <T style={{ fontSize: 8, color: palette.text3 }} numberOfLines={2}>
            退订只改变订阅状态；任务、回执和引用链仍然保留。
          </T>
        </View>
      ) : null}
    </View>
  );
}
