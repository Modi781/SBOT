// 09 · 桌面 · 项目空间 — one project aggregate: goal progress, tasks,
// threads, deliveries and decisions, with the autonomy/memory/budget
// inspector on the right.

import { Input } from "nsh/base";
import { Scroll, View, signal, windowSize, type JSX, type ViewStyle } from "nsh";
import { Icon } from "../../components/icons";
import {
  Avatar,
  Badge,
  Button,
  Chip,
  Divider,
  EmptyState,
  ErrorBanner,
  Fact,
  LoadingState,
  Mono,
  Pressable,
  ProgressBar,
  RiskBadge,
  T,
} from "../../components/design";
import { RpcClient, RpcError } from "../../lib/rpc";
import { usePolling } from "../../lib/poll";
import {
  formatAgo,
  formatCost,
  formatExpiry,
  isDoneState,
  shortId,
  stateColor,
  stateLabel,
} from "../../lib/labels";
import type {
  Approval,
  ApprovalRespondResult,
  Task,
  TaskCreateResult,
} from "../../lib/types";
import { displayFamily, palette } from "../../theme";

type TaskRecord = Task & {
  thread_id?: string | null;
  device_id?: string | null;
  project_id?: string | null;
};

interface ProjectPolicy {
  autonomy?: string | null;
  risk_ceiling?: string | null;
  memory_scope?: string | null;
}

interface ProjectRecord {
  id: string;
  name: string;
  goal?: string | null;
  status?: string;
  policy?: ProjectPolicy;
  members?: string[];
  created_by?: string;
  created_at?: string;
  updated_at?: string;
}

interface ProjectItem {
  id: string;
  project_id: string;
  kind: string;
  item_id: string;
  created_at?: string;
}

interface ProjectItemIds {
  task?: string[];
  thread?: string[];
  artifact?: string[];
  context_pack?: string[];
  decision?: string[];
}

interface MemoryRecord {
  id: string;
  title: string;
  content: string;
  kind?: string;
  tier?: string;
  confidence?: number;
  state?: string;
  created_at?: string;
}

interface ProjectOverview {
  project: ProjectRecord;
  policy: ProjectPolicy;
  members: string[];
  status: string;
  tasks: TaskRecord[];
  items: ProjectItem[];
  items_by_kind: ProjectItemIds;
  memories: MemoryRecord[];
  counts: { tasks: number; items: number; memories: number };
  generated_at: string;
}

interface ProjectListResult {
  projects: ProjectRecord[];
}

interface SubscriptionView {
  id: string;
  kind: string;
  target: string;
  thread_id?: string | null;
  label?: string | null;
  state: string;
  last_activity_at?: string | null;
}

interface SubscriptionListResult {
  subscriptions: SubscriptionView[];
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
  snoozed_until?: string | null;
}

interface NotificationListResult {
  notifications: NotificationRecord[];
}

interface ContextSource {
  kind: string;
  uri: string;
  label?: string | null;
}

interface ContextPack {
  id: string;
  task_id?: string | null;
  name?: string | null;
  sources: ContextSource[];
  state: string;
  created_at?: string;
}

interface ContextPackListResult {
  context_packs: ContextPack[];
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

interface ApprovalListResult {
  approvals: Approval[];
}

interface CostBudgetStatus {
  daily_micros?: number | null;
  monthly_micros?: number | null;
  alert_at_percent?: number;
  today_micros?: number;
  month_micros?: number;
  today_percent?: number | null;
  month_percent?: number | null;
}

interface CostBudgetResult {
  status: CostBudgetStatus;
}

function errorText(caught: unknown): string {
  return caught instanceof Error ? caught.message : String(caught);
}

function fileName(uri: string): string {
  const clean = uri.split(/[?#]/)[0] ?? uri;
  const parts = clean.split(/[\\/]/);
  return parts[parts.length - 1] || uri;
}

function autonomyDescription(level: string): string {
  switch (level) {
    case "L0":
      return "只读：所有动作都需要你确认。";
    case "L1":
      return "建议：Agent 提议，关键动作仍需你批准。";
    case "L2":
      return "协作：低风险动作自主，外部副作用需审批。";
    case "L3":
      return "自主：策略范围内自主执行；外部沟通仍需审批。";
    case "L4":
      return "托管：仅在破坏性动作或预算告警时打断。";
    default:
      return "按工作区策略执行。";
  }
}

function statePillColor(state: string): { color: string; background: string; border: string } {
  if (state === "running") {
    return { color: palette.green, background: palette.greenSoft, border: "#1D3A2C" };
  }
  if (state === "waiting_approval" || state === "waiting_input" || state === "paused" || state === "blocked") {
    return { color: palette.accent, background: palette.accentSoft, border: "#4A3A1A" };
  }
  if (state === "failed") {
    return { color: palette.red, background: palette.redSoft, border: "#43211E" };
  }
  return { color: palette.text2, background: palette.surface3, border: palette.line };
}

function StatCard(props: { value: string; label: string; accent?: boolean }) {
  return (
    <View
      style={{
        flex: 1,
        minWidth: 0,
        backgroundColor: palette.surface,
        borderWidth: 1,
        borderColor: palette.line,
        borderRadius: 9,
        paddingVertical: 9,
        paddingHorizontal: 12,
        gap: 2,
      }}
    >
      <T
        style={{
          fontSize: 17,
          fontWeight: 600,
          color: props.accent ? palette.accent : palette.text,
        }}
        numberOfLines={1}
      >
        {props.value}
      </T>
      <T style={{ fontSize: 8.5, color: palette.text3 }} numberOfLines={1}>
        {props.label}
      </T>
    </View>
  );
}

function ProjectTab(props: {
  label: string;
  count?: number;
  active: boolean;
  onPress: () => void;
}) {
  return (
    <Pressable
      label={props.label}
      selected={props.active}
      onPress={props.onPress}
      style={{
        minHeight: 0,
        minWidth: 0,
        height: 25,
        flexDirection: "row",
        alignItems: "center",
        gap: 5,
        paddingHorizontal: 12,
        borderRadius: 5,
        backgroundColor: props.active ? palette.surface3 : "transparent",
      }}
    >
      <T style={{ fontSize: 10, fontWeight: props.active ? 600 : 400, color: props.active ? palette.text : palette.text3 }}>
        {props.label}
      </T>
      {props.count !== undefined ? (
        <Mono style={{ fontSize: 8.5, color: props.active ? palette.accent : palette.text3 }}>
          {String(props.count)}
        </Mono>
      ) : null}
    </Pressable>
  );
}

function TaskRow(props: { task: TaskRecord; onOpen: () => void }) {
  const tone = statePillColor(props.task.state);
  return (
    <Pressable
      label={props.task.title}
      onPress={props.onOpen}
      style={{
        minHeight: 0,
        minWidth: 0,
        height: 40,
        flexDirection: "row",
        alignItems: "center",
        gap: 8,
        paddingHorizontal: 11,
      }}
      hoverStyle={{ backgroundColor: palette.surface2 }}
    >
      <View
        style={{
          width: 6,
          height: 6,
          borderRadius: 3,
          backgroundColor: stateColor(props.task.state),
        }}
      />
      <T style={{ flex: 1, fontSize: 10.5, fontWeight: 600 }} numberOfLines={1}>
        {props.task.title}
      </T>
      <T style={{ fontSize: 8.5, color: palette.text3 }} numberOfLines={1}>
        {`${stateLabel(props.task.state)} · ${formatAgo(props.task.ended_at ?? props.task.created_at)}`}
      </T>
      <View
        style={{
          paddingHorizontal: 7,
          paddingVertical: 2,
          borderRadius: 4,
          backgroundColor: tone.background,
          borderWidth: 1,
          borderColor: tone.border,
        }}
      >
        <T style={{ fontSize: 8, fontWeight: 600, color: tone.color }} numberOfLines={1}>
          {stateLabel(props.task.state)}
        </T>
      </View>
      <Icon name="chevron-right" size={12} color={palette.text3} />
    </Pressable>
  );
}

function ThreadRow(props: { name: string; detail: string; unread: number; state: string }) {
  return (
    <View style={{ flexDirection: "row", alignItems: "center", gap: 7, height: 34 }}>
      <View
        style={{
          width: 6,
          height: 6,
          borderRadius: 3,
          backgroundColor: props.state === "active" ? palette.accent : palette.text3,
        }}
      />
      <View style={{ flex: 1, minWidth: 0, gap: 1 }}>
        <T style={{ fontSize: 9.5, fontWeight: 600 }} numberOfLines={1}>
          {props.name}
        </T>
        <T style={{ fontSize: 8.5, color: palette.text3 }} numberOfLines={1}>
          {props.detail}
        </T>
      </View>
      {props.unread > 0 ? (
        <Badge label={String(props.unread)} color={palette.accentInk} background={palette.accent} />
      ) : (
        <T style={{ fontSize: 7.5, color: palette.text3 }} numberOfLines={1}>
          {props.state === "muted" ? "已静默" : props.state === "archived" ? "已退订" : "已订阅"}
        </T>
      )}
    </View>
  );
}

function MemberRow(props: { name: string; role: string }) {
  return (
    <View style={{ flexDirection: "row", alignItems: "center", gap: 8, height: 32 }}>
      <Avatar initial={props.name.slice(0, 1).toUpperCase()} size={24} />
      <View style={{ flex: 1, minWidth: 0, gap: 1 }}>
        <T style={{ fontSize: 9.5, fontWeight: 600 }} numberOfLines={1}>
          {props.name}
        </T>
        <T style={{ fontSize: 8, color: palette.text3 }} numberOfLines={1}>
          {props.role}
        </T>
      </View>
    </View>
  );
}

function SectionCard(props: { children?: JSX.Element; accent?: boolean; style?: ViewStyle }) {
  return (
    <View
      style={{
        backgroundColor: props.accent ? palette.accentSoft : palette.surface,
        borderWidth: 1,
        borderColor: props.accent ? "#4A3A1A" : palette.line,
        borderRadius: 12,
        padding: 11,
        gap: 8,
        ...(props.style ?? {}),
      }}
    >
      {props.children}
    </View>
  );
}

export function DesktopProjectsScreen(props: {
  rpc: RpcClient;
  onOpenTask: (id: string) => void;
  onAuthRequired: () => void;
}) {
  const loading = signal(true);
  const loaded = signal(false);
  const error = signal<string | null>(null);
  const actionError = signal<string | null>(null);
  const projects = signal<ProjectRecord[]>([]);
  const selectedId = signal<string | null>(null);
  const overview = signal<ProjectOverview | null>(null);
  // The space view shows every project as a card; opening one switches to the
  // full project detail. Cards read from this small cache of overviews.
  const overviews = signal<Record<string, ProjectOverview>>({});
  const detailOpen = signal(false);
  const budget = signal<CostBudgetStatus | null>(null);
  const approvals = signal<Approval[]>([]);
  const notifications = signal<NotificationRecord[]>([]);
  const subscriptions = signal<SubscriptionView[]>([]);
  const contextPacks = signal<ContextPack[]>([]);
  const artifacts = signal<ArtifactRecord[]>([]);
  const tab = signal<"overview" | "tasks" | "threads" | "deliverables" | "decisions">("overview");
  const busy = signal(false);
  const archiveArmed = signal(false);
  const briefOpen = signal(false);
  const pickerOpen = signal(false);
  const newTaskOpen = signal(false);
  const newTitle = signal("");
  const newGoal = signal("");
  const createError = signal<string | null>(null);
  const creating = signal(false);
  const projectFormOpen = signal(false);
  const projectName = signal("");
  const projectGoal = signal("");
  const projectFormError = signal<string | null>(null);
  const projectCreating = signal(false);
  let inFlight = false;
  let lastAuxAt = 0;
  let lastArtifactsAt = 0;
  let artifactsProject = "";
  let artifactsInFlight = false;

  async function loadArtifacts(projectId: string, tasks: TaskRecord[], artifactIds: string[]) {
    if (artifactsInFlight) return;
    artifactsInFlight = true;
    try {
      const candidates = tasks
        .filter((task) => task.state === "running" || isDoneState(task.state))
        .slice()
        .sort((left, right) => {
          const leftAt = Date.parse(left.ended_at ?? left.created_at ?? "") || 0;
          const rightAt = Date.parse(right.ended_at ?? right.created_at ?? "") || 0;
          return rightAt - leftAt;
        })
        .slice(0, 4);
      const details = await Promise.all(
        candidates.map((task) =>
          props.rpc.call<TaskDetail>("task.get", { task_id: task.id }).catch(() => null),
        ),
      );
      const allowed = new Set(artifactIds);
      const found = details
        .flatMap((detail) => detail?.artifacts ?? [])
        .filter((artifact) => allowed.size === 0 || allowed.has(artifact.id));
      if (selectedId() !== projectId) return;
      artifacts.set(found);
      artifactsProject = projectId;
      lastArtifactsAt = Date.now();
    } finally {
      artifactsInFlight = false;
    }
  }

  async function load() {
    if (inFlight) return;
    inFlight = true;
    if (!loaded()) loading.set(true);
    try {
      const list = await props.rpc.call<ProjectListResult>("projects.list", {
        status: "active",
        limit: 50,
      });
      const available = list.projects ?? [];
      projects.set(available);
      const target = available.find((project) => project.id === selectedId()) ?? available[0];
      if (!target) {
        selectedId.set(null);
        overview.set(null);
        error.set(null);
        loaded.set(true);
        return;
      }
      if (selectedId() !== target.id) {
        selectedId.set(target.id);
        archiveArmed.set(false);
        tab.set("overview");
        newTaskOpen.set(false);
        pickerOpen.set(false);
        newTitle.set("");
        newGoal.set("");
        createError.set(null);
      }
      const projectChanged = artifactsProject !== target.id;
      const [overviewResult, budgetResult, approvalResult] = await Promise.all([
        props.rpc.call<ProjectOverview>("projects.overview", { project_id: target.id }),
        props.rpc.call<CostBudgetResult>("cost.budget.get", {}).catch(() => null),
        props.rpc.call<ApprovalListResult>("approval.list", { state: "pending", limit: 100 }).catch(() => null),
      ]);
      overview.set(overviewResult);
      budget.set(budgetResult?.status ?? null);
      approvals.set(approvalResult?.approvals ?? []);
      error.set(null);
      loaded.set(true);

      // Cache overviews for the card grid; one request per project, skipped
      // once a card already has data.
      const missing = available.filter((item) => !overviews()[item.id]).slice(0, 12);
      if (missing.length) {
        void Promise.all(
          missing.map((item) =>
            props.rpc
              .call<ProjectOverview>("projects.overview", { project_id: item.id })
              .catch(() => null),
          ),
        ).then((results) => {
          const next = { ...overviews() };
          results.forEach((result, index) => {
            if (result) next[missing[index].id] = result;
          });
          overviews.set(next);
        });
      }

      const now = Date.now();
      if (projectChanged || now - lastAuxAt > 15_000) {
        lastAuxAt = now;
        const [notificationResult, subscriptionResult, packResult] = await Promise.all([
          props.rpc.call<NotificationListResult>("notification.list", {
            include_dismissed: false,
            limit: 150,
          }).catch(() => null),
          props.rpc.call<SubscriptionListResult>("subscriptions.list", { limit: 100 }).catch(() => null),
          props.rpc.call<ContextPackListResult>("context_pack.list", {}).catch(() => null),
        ]);
        notifications.set(notificationResult?.notifications ?? []);
        subscriptions.set(subscriptionResult?.subscriptions ?? []);
        contextPacks.set(packResult?.context_packs ?? []);
      }

      if (projectChanged || now - lastArtifactsAt > 60_000) {
        if (projectChanged) artifacts.set([]);
        void loadArtifacts(
          target.id,
          overviewResult.tasks ?? [],
          overviewResult.items_by_kind?.artifact ?? [],
        );
      }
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

  const project = () => overview()?.project ?? projects().find((item) => item.id === selectedId()) ?? null;
  const policy = () => overview()?.policy ?? project()?.policy ?? {};
  const autonomy = () => String(policy().autonomy ?? "L2");
  const tasks = () => overview()?.tasks ?? [];
  const running = () => tasks().filter((task) => task.state === "running");
  const todo = () => tasks().filter((task) => task.state === "proposed" || task.state === "blocked");
  const waiting = () =>
    tasks().filter((task) => task.state === "waiting_approval" || task.state === "waiting_input");
  const done = () => tasks().filter((task) => task.state === "done");
  const progress = () => (tasks().length ? done().length / tasks().length : 0);
  const deliverables = () => overview()?.items_by_kind?.artifact ?? [];
  const threadIds = () => overview()?.items_by_kind?.thread ?? [];
  const decisionIds = () => overview()?.items_by_kind?.decision ?? [];
  const contextPackIds = () => overview()?.items_by_kind?.context_pack ?? [];
  const projectTaskIds = () => new Set(tasks().map((task) => task.id));
  const projectApprovals = () => {
    const ids = projectTaskIds();
    return approvals().filter((approval) => ids.has(approval.task_id));
  };
  const unreadCount = () => {
    const ids = projectTaskIds();
    return notifications().filter((item) => {
      if (item.read_at) return false;
      const taskId = item.payload?.task_id;
      return typeof taskId === "string" && ids.has(taskId);
    }).length;
  };
  const unreadForThread = (threadId: string) => {
    const ids = new Set(
      tasks()
        .filter((task) => task.thread_id === threadId)
        .map((task) => task.id),
    );
    if (!ids.size) return 0;
    return notifications().filter((item) => {
      if (item.read_at) return false;
      const taskId = item.payload?.task_id;
      return typeof taskId === "string" && ids.has(taskId);
    }).length;
  };
  const threadBy = (id: string) => subscriptions().find((item) => item.thread_id === id);
  const threadName = (id: string) => {
    const subscription = threadBy(id);
    return subscription?.label || subscription?.target || shortId(id);
  };
  const projectPacks = () => {
    const ids = new Set(contextPackIds());
    return contextPacks().filter((pack) => ids.has(pack.id));
  };
  const budgetUsage = () => {
    const status = budget();
    if (!status) return 0;
    return status.monthly_micros ? status.month_micros ?? 0 : status.today_micros ?? 0;
  };
  const budgetCap = () => {
    const status = budget();
    if (!status) return null;
    return status.monthly_micros ? status.monthly_micros : status.daily_micros ?? null;
  };
  const budgetPercent = () => {
    const status = budget();
    if (!status) return 0;
    return status.monthly_micros ? status.month_percent ?? 0 : status.today_percent ?? 0;
  };
  const sortedMilestones = () =>
    tasks()
      .slice()
      .sort((left, right) => {
        const leftAt = Date.parse(left.ended_at ?? left.created_at ?? "") || 0;
        const rightAt = Date.parse(right.ended_at ?? right.created_at ?? "") || 0;
        return rightAt - leftAt;
      })
      .slice(0, 3);

  async function respond(approval: Approval, decision: "approve" | "reject") {
    if (busy()) return;
    if (String(approval.risk) === "R3") {
      actionError.set("R3 高风险动作需要 6 位确认码，请在手机控制端完成。");
      return;
    }
    busy.set(true);
    actionError.set(null);
    try {
      await props.rpc.call<ApprovalRespondResult>("approval.respond", {
        approval_id: approval.id,
        decision:
          decision === "approve"
            ? { kind: "approve" }
            : { kind: "reject", reason: "项目空间拒绝" },
      });
      await load();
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

  async function archiveProject() {
    const target = project();
    if (!target || busy()) return;
    if (!archiveArmed()) {
      archiveArmed.set(true);
      return;
    }
    busy.set(true);
    actionError.set(null);
    try {
      await props.rpc.call<{ project: ProjectRecord }>("projects.archive", {
        project_id: target.id,
      });
      archiveArmed.set(false);
      selectedId.set(null);
      tab.set("overview");
      await load();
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

  async function createProject() {
    const name = projectName().trim();
    if (!name) {
      projectFormError.set("请填写项目名称。");
      return;
    }
    if (projectCreating()) return;
    projectCreating.set(true);
    projectFormError.set(null);
    try {
      const result = await props.rpc.call<{ project: ProjectRecord }>("projects.create", {
        name,
        ...(projectGoal().trim() ? { goal: projectGoal().trim() } : {}),
      });
      projectName.set("");
      projectGoal.set("");
      projectFormOpen.set(false);
      selectedId.set(result.project.id);
      await load();
    } catch (caught) {
      if (caught instanceof RpcError && caught.authRequired) {
        props.onAuthRequired();
        return;
      }
      projectFormError.set(errorText(caught));
    } finally {
      projectCreating.set(false);
    }
  }

  async function createTask() {
    const target = project();
    const title = newTitle().trim();
    if (!target) return;
    if (!title) {
      createError.set("请先填写任务标题。");
      return;
    }
    if (creating()) return;
    creating.set(true);
    createError.set(null);
    try {
      const result = await props.rpc.call<TaskCreateResult>("task.create", {
        title,
        input: newGoal().trim() || title,
        project_id: target.id,
        autonomy: policy().autonomy ?? undefined,
        risk_ceiling: policy().risk_ceiling ?? undefined,
      });
      newTitle.set("");
      newGoal.set("");
      newTaskOpen.set(false);
      await load();
      props.onOpenTask(result.task.id);
    } catch (caught) {
      if (caught instanceof RpcError && caught.authRequired) {
        props.onAuthRequired();
        return;
      }
      createError.set(errorText(caught));
    } finally {
      creating.set(false);
    }
  }

  const showInspector = () => windowSize().width >= 1240;
  const pendingDecision = () => projectApprovals()[0];
  const threadCount = () => threadIds().length;
  const unread = () => unreadCount();
  const overviewFor = (projectId: string) => {
    const cached = overviews()[projectId];
    if (cached) return cached;
    const current = overview();
    return current?.project.id === projectId ? current : undefined;
  };
  const kindLabel = (kind: string) => {
    switch (kind) {
      case "task":
        return "任务";
      case "thread":
        return "线程";
      case "artifact":
        return "交付物";
      case "decision":
        return "决策";
      case "context_pack":
        return "上下文包";
      default:
        return kind;
    }
  };
  const recentItems = () =>
    Object.values(overviews())
      .flatMap((item) =>
        (item.items ?? []).map((entry) => ({
          at: entry.created_at,
          project: item.project.name,
          kind: entry.kind,
          id: entry.item_id,
        })),
      )
      .sort((left, right) => (Date.parse(right.at ?? "") || 0) - (Date.parse(left.at ?? "") || 0))
      .slice(0, 7);
  const projectStatus = (item: ProjectRecord) =>
    item.status === "archived" ? "已归档" : "进行中";

  return (
    <View testID="desktop-projects-screen" style={{ flex: 1, flexDirection: "row", minHeight: 0, backgroundColor: palette.bg }}>
      <View style={{ flex: 1, minWidth: 0, paddingHorizontal: 26, paddingVertical: 18, gap: 12 }}>
        {loading() && !loaded() ? <LoadingState label="正在读取项目概览…" /> : null}
        {error() && !project() ? <ErrorBanner message={error()!} onRetry={() => void load()} /> : null}

        {projectFormOpen() ? (
          <View
            style={{
              backgroundColor: palette.surface,
              borderWidth: 1,
              borderColor: palette.line,
              borderRadius: 12,
              padding: 14,
              gap: 10,
            }}
          >
            <T style={{ fontSize: 13, fontWeight: 600 }}>新建项目</T>
            <Input
              value={projectName()}
              onChange={(event) => projectName.set(event.value)}
              placeholder="项目名称"
              accessibilityLabel="项目名称"
              style={{
                height: 34,
                backgroundColor: palette.bg,
                borderWidth: 1,
                borderColor: palette.line,
                borderRadius: 7,
                color: palette.text,
                fontSize: 12,
                paddingHorizontal: 9,
                placeholderColor: palette.text3,
                caretColor: palette.accent,
              }}
            />
            <Input
              value={projectGoal()}
              onChange={(event) => projectGoal.set(event.value)}
              placeholder="目标（可选）"
              accessibilityLabel="项目目标"
              style={{
                height: 34,
                backgroundColor: palette.bg,
                borderWidth: 1,
                borderColor: palette.line,
                borderRadius: 7,
                color: palette.text,
                fontSize: 12,
                paddingHorizontal: 9,
                placeholderColor: palette.text3,
                caretColor: palette.accent,
              }}
            />
            {projectFormError() ? <ErrorBanner message={projectFormError()!} /> : null}
            <View style={{ flexDirection: "row", justifyContent: "flex-end", gap: 8 }}>
              <Button
                label="取消"
                kind="secondary"
                size="sm"
                onPress={() => projectFormOpen.set(false)}
              />
              <Button
                label="创建项目"
                kind="primary"
                size="sm"
                disabled={projectCreating()}
                onPress={() => void createProject()}
              />
            </View>
          </View>
        ) : null}

        {!detailOpen() ? (
          <Scroll style={{ flex: 1, minHeight: 0 }}>
            <View style={{ gap: 16, paddingBottom: 16 }}>
              <View style={{ flexDirection: "row", alignItems: "flex-start", gap: 16 }}>
                <View style={{ flex: 1 }}>
                  <Mono style={{ fontSize: 10.5, letterSpacing: 1.4, color: palette.text3 }}>
                    PROJECTS · 06
                  </Mono>
                  <T
                    style={{
                      marginTop: 6,
                      fontFamily: displayFamily,
                      fontSize: 27,
                      lineHeight: 32,
                      fontWeight: 600,
                    }}
                  >
                    项目
                  </T>
                  <T style={{ marginTop: 6, fontSize: 13, color: palette.text2 }}>
                    {`${projects().length} 个项目 · 共享工作区记忆，但执行上下文隔离。`}
                  </T>
                </View>
                <View style={{ flexDirection: "row", alignItems: "center", gap: 6, paddingTop: 24 }}>
                  <Chip label="全部" count={projects().length} active onPress={() => undefined} />
                  <Chip label="进行中" count={projects().filter((item) => item.status !== "archived").length} onPress={() => undefined} />
                  <Chip label="已归档" count={projects().filter((item) => item.status === "archived").length} onPress={() => undefined} />
                  <Button label="新建项目" kind="primary" size="md" icon="plus" onPress={() => projectFormOpen.set(true)} />
                </View>
              </View>

              <View style={{ flexDirection: "row", flexWrap: "wrap", gap: 12 }}>
                {projects().map((item) => {
                  const data = overviewFor(item.id);
                  const tasks = data?.tasks ?? [];
                  const running = tasks.filter((task) => task.state === "running").length;
                  const waiting = tasks.filter((task) =>
                    ["waiting_approval", "waiting_input", "blocked"].includes(task.state),
                  ).length;
                  return (
                    <Pressable
                      key={item.id}
                      label={`打开项目 ${item.name}`}
                      onPress={() => {
                        selectedId.set(item.id);
                        detailOpen.set(true);
                        void load();
                      }}
                      style={{
                        minHeight: 0,
                        minWidth: 280,
                        width: "32%",
                        borderRadius: 8,
                        borderWidth: 1,
                        borderColor: palette.line,
                        backgroundColor: palette.surface,
                        padding: 14,
                        gap: 9,
                      }}
                      hoverStyle={{ borderColor: palette.lineStrong, backgroundColor: palette.surface2 }}
                    >
                      <View style={{ flexDirection: "row", alignItems: "center", gap: 8 }}>
                        <T style={{ flex: 1, fontSize: 15, fontWeight: 600 }} numberOfLines={1}>
                          {item.name}
                        </T>
                        <Badge
                          label={projectStatus(item)}
                          color={item.status === "archived" ? palette.text2 : palette.green}
                          background={item.status === "archived" ? palette.surface2 : palette.greenSoft}
                          borderColor={item.status === "archived" ? palette.line : palette.greenLine}
                          dot
                        />
                      </View>
                      <T style={{ fontSize: 11.5, lineHeight: 18, color: palette.text3 }} numberOfLines={2}>
                        {item.goal || "未设置项目目标；打开项目后可以补充。"}
                      </T>
                      <View style={{ height: 1, backgroundColor: palette.line, marginTop: 2 }} />
                      <View style={{ flexDirection: "row", gap: 10 }}>
                        {[
                          { value: tasks.length, label: "任务" },
                          { value: running, label: "进行中" },
                          { value: waiting, label: "待决定" },
                        ].map((stat) => (
                          <View key={stat.label} style={{ flex: 1, gap: 2 }}>
                            <T style={{ fontFamily: displayFamily, fontSize: 20, fontWeight: 600 }}>
                              {String(stat.value)}
                            </T>
                            <T style={{ fontSize: 10.5, color: palette.text3 }}>{stat.label}</T>
                          </View>
                        ))}
                      </View>
                      <View style={{ flexDirection: "row", alignItems: "center", gap: 6 }}>
                        <Icon name="user-round" size={12} color={palette.text3} />
                        <T style={{ flex: 1, fontSize: 10.5, color: palette.text3 }} numberOfLines={1}>
                          {`${(data?.members ?? item.members ?? []).length || 1} 位成员`}
                        </T>
                        <Mono style={{ fontSize: 10, color: palette.text3 }}>
                          {formatAgo(data?.generated_at ?? item.updated_at)}
                        </Mono>
                      </View>
                    </Pressable>
                  );
                })}

                <View
                  style={{
                    minWidth: 280,
                    width: "32%",
                    borderRadius: 8,
                    borderWidth: 1,
                    borderStyle: "dashed",
                    borderColor: palette.lineStrong,
                    padding: 14,
                    gap: 8,
                    justifyContent: "center",
                  }}
                >
                  <T style={{ fontSize: 14, fontWeight: 600, color: palette.text2 }}>新建项目</T>
                  <T style={{ fontSize: 11.5, lineHeight: 18, color: palette.text3 }}>
                    把一组长期目标、默认 Bot 和预算上限放进一个抽屉。
                  </T>
                  <Button
                    label="创建"
                    kind="secondary"
                    size="sm"
                    icon="plus"
                    onPress={() => projectFormOpen.set(true)}
                  />
                </View>
              </View>

              <View style={{ gap: 7 }}>
                <T style={{ fontSize: 12.5, fontWeight: 600, color: palette.text2 }}>项目活动</T>
                <View
                  style={{
                    borderTopWidth: 1,
                    borderTopColor: palette.line,
                  }}
                >
                  {recentItems().length ? (
                    recentItems().map((entry, index) => (
                      <View
                        key={`${entry.id}-${index}`}
                        style={{
                          flexDirection: "row",
                          alignItems: "center",
                          gap: 14,
                          paddingVertical: 9,
                          paddingHorizontal: 6,
                          borderBottomWidth: 1,
                          borderBottomColor: palette.line,
                        }}
                      >
                        <Mono style={{ width: 64, fontSize: 10.5, color: palette.text3 }}>
                          {entry.at ? formatAgo(entry.at) : "—"}
                        </Mono>
                        <T style={{ width: 100, fontSize: 11.5, color: palette.text2 }} numberOfLines={1}>
                          {entry.project}
                        </T>
                        <T style={{ flex: 1, fontSize: 11.5, color: palette.text2 }} numberOfLines={1}>
                          {`${kindLabel(entry.kind)} ${shortId(entry.id)}`}
                        </T>
                        <Mono style={{ fontSize: 10.5, color: palette.text3 }}>研究助理</Mono>
                      </View>
                    ))
                  ) : (
                    <View style={{ paddingVertical: 18 }}>
                      <T style={{ fontSize: 12, color: palette.text3 }}>
                        项目活动会在任务、交付物和决策产生后写入这里。
                      </T>
                    </View>
                  )}
                </View>
              </View>
            </View>
          </Scroll>
        ) : null}

        {detailOpen() && project() ? (
          <View style={{ gap: 12 }}>
            <View style={{ gap: 4 }}>
              <View style={{ flexDirection: "row", alignItems: "center", gap: 8 }}>
                <Pressable
                  label="返回项目列表"
                  onPress={() => detailOpen.set(false)}
                  style={{ minHeight: 0, minWidth: 0, flexDirection: "row", alignItems: "center", gap: 4 }}
                >
                  <Icon name="arrow-left" size={12} color={palette.text3} />
                  <T style={{ fontSize: 10.5, color: palette.text3 }}>项目</T>
                </Pressable>
                <T style={{ fontSize: 10.5, color: palette.text3 }} numberOfLines={1}>
                  {`/ ${project()!.name}`}
                </T>
                {projects().length > 1 ? (
                  <Pressable
                    label="切换项目"
                    onPress={() => pickerOpen.set(!pickerOpen())}
                    style={{ minHeight: 0, minWidth: 0, flexDirection: "row", alignItems: "center", gap: 3 }}
                  >
                    <T style={{ fontSize: 9, color: palette.accent }}>切换项目</T>
                    <Icon name="chevron-down" size={10} color={palette.accent} />
                  </Pressable>
                ) : null}
                <View style={{ flex: 1 }} />
                <Mono style={{ fontSize: 9, color: palette.text3 }} numberOfLines={1}>
                  {`更新于 ${formatAgo(overview()?.generated_at)}`}
                </Mono>
                <Button
                  label="新建项目"
                  kind="secondary"
                  size="sm"
                  onPress={() => projectFormOpen.set(true)}
                  style={{ height: 23, minHeight: 23 }}
                />
              </View>
              <View style={{ flexDirection: "row", alignItems: "center", gap: 8 }}>
                <T style={{ flex: 1, fontSize: 25, fontWeight: 600, letterSpacing: -0.5 }} numberOfLines={1}>
                  {project()!.name}
                </T>
                <View
                  style={{
                    flexDirection: "row",
                    alignItems: "center",
                    gap: 5,
                    paddingHorizontal: 8,
                    paddingVertical: 3,
                    borderRadius: 5,
                    backgroundColor: palette.greenSoft,
                    borderWidth: 1,
                    borderColor: "#1D3A2C",
                  }}
                >
                  <View style={{ width: 5, height: 5, borderRadius: 3, backgroundColor: palette.green }} />
                  <T style={{ fontSize: 10, fontWeight: 600, color: palette.green }} numberOfLines={1}>
                    {`${project()!.status === "archived" ? "已归档" : "进行中"} · ${autonomy()} 自治`}
                  </T>
                </View>
                <Button
                  label="项目简报"
                  kind="secondary"
                  size="sm"
                  onPress={() => briefOpen.set(!briefOpen())}
                />
                <Button
                  label="新建任务"
                  kind="primary"
                  size="sm"
                  disabled={project()!.status === "archived"}
                  onPress={() => {
                    createError.set(null);
                    newTaskOpen.set(true);
                  }}
                />
              </View>
              <T style={{ fontSize: 11, color: palette.text2 }} numberOfLines={2}>
                {project()!.goal || "未设置项目目标；编辑项目后可以补充。"}
              </T>
            </View>

            {pickerOpen() ? (
              <View
                style={{
                  backgroundColor: palette.surface,
                  borderWidth: 1,
                  borderColor: palette.line,
                  borderRadius: 9,
                  overflow: "hidden",
                }}
              >
                {projects().map((item, index) => (
                  <Pressable
                    label={`切换到项目 ${item.name}`}
                    onPress={() => {
                      selectedId.set(item.id);
                      artifacts.set([]);
                      artifactsProject = "";
                      lastAuxAt = 0;
                      lastArtifactsAt = 0;
                      pickerOpen.set(false);
                      void load();
                    }}
                    style={{
                      minHeight: 0,
                      minWidth: 0,
                      height: 32,
                      flexDirection: "row",
                      alignItems: "center",
                      gap: 8,
                      paddingHorizontal: 11,
                      borderBottomWidth: index < projects().length - 1 ? 1 : 0,
                      borderBottomColor: palette.line,
                      backgroundColor: item.id === project()!.id ? palette.surface2 : palette.surface,
                    }}
                  >
                    <Icon name="folder" size={12} color={item.id === project()!.id ? palette.accent : palette.text3} />
                    <T style={{ flex: 1, fontSize: 10, fontWeight: item.id === project()!.id ? 600 : 400 }} numberOfLines={1}>
                      {item.name}
                    </T>
                    <Mono style={{ fontSize: 8.5, color: palette.text3 }}>{shortId(item.id)}</Mono>
                  </Pressable>
                ))}
              </View>
            ) : null}

            {briefOpen() ? (
              <SectionCard accent>
                <View style={{ flexDirection: "row", alignItems: "center", gap: 8 }}>
                  <Icon name="file-text" size={13} color={palette.accent} />
                  <T style={{ flex: 1, fontSize: 11.5, fontWeight: 600 }} numberOfLines={1}>
                    项目简报
                  </T>
                  <Mono style={{ fontSize: 8.5, color: palette.text3 }}>
                    {formatAgo(overview()?.generated_at)}
                  </Mono>
                  <Pressable
                    label="关闭简报"
                    onPress={() => briefOpen.set(false)}
                    style={{ minHeight: 0, minWidth: 0 }}
                  >
                    <Icon name="x" size={12} color={palette.text3} />
                  </Pressable>
                </View>
                <T style={{ fontSize: 10.5, color: palette.text2 }} numberOfLines={2}>
                  {`${tasks().length} 个任务（${running().length} 运行中）、${threadCount()} 个线程、${deliverables().length} 个交付物；${waiting().length} 个任务需要你处理。`}
                </T>
                <View style={{ flexDirection: "row", alignItems: "center", gap: 14 }}>
                  <T style={{ fontSize: 9, color: palette.text3 }}>{`预算 ${formatCost(budgetUsage())}`}</T>
                  <T style={{ fontSize: 9, color: palette.text3 }}>{`未读 ${unread()}`}</T>
                  <T style={{ fontSize: 9, color: palette.text3 }}>{`决策 ${projectApprovals().length}`}</T>
                </View>
              </SectionCard>
            ) : null}

            {error() ? <ErrorBanner message={error()!} onRetry={() => void load()} /> : null}
            {actionError() ? <ErrorBanner message={actionError()!} /> : null}

            <View style={{ flexDirection: "row", alignItems: "center", gap: 8 }}>
              <StatCard value={String(tasks().length)} label={`任务 · ${running().length} 运行中`} />
              <StatCard value={String(deliverables().length)} label={`交付物 · ${done().length} 已完成`} />
              <StatCard value={String(threadCount())} label={`线程 · ${unread()} 未读`} />
              <StatCard
                value={formatCost(budgetUsage())}
                label={`预算 / ${budgetCap() === null ? "未配置" : formatCost(budgetCap())}`}
                accent
              />
            </View>

            <View
              style={{
                height: 31,
                flexDirection: "row",
                alignItems: "center",
                gap: 4,
                padding: 3,
                borderRadius: 7,
                backgroundColor: palette.surface2,
              }}
            >
              <ProjectTab label="概览" active={tab() === "overview"} onPress={() => tab.set("overview")} />
              <ProjectTab label="任务" count={tasks().length} active={tab() === "tasks"} onPress={() => tab.set("tasks")} />
              <ProjectTab label="线程" count={threadCount()} active={tab() === "threads"} onPress={() => tab.set("threads")} />
              <ProjectTab label="交付物" count={deliverables().length} active={tab() === "deliverables"} onPress={() => tab.set("deliverables")} />
              <ProjectTab label="决策" count={projectApprovals().length + decisionIds().length} active={tab() === "decisions"} onPress={() => tab.set("decisions")} />
            </View>

            {newTaskOpen() && !showInspector() ? (
              <SectionCard>
                <View style={{ flexDirection: "row", alignItems: "center", gap: 8 }}>
                  <Icon name="plus" size={13} color={palette.accent} />
                  <T style={{ flex: 1, fontSize: 11.5, fontWeight: 600 }}>在项目中新建任务</T>
                  <Pressable label="关闭" onPress={() => newTaskOpen.set(false)} style={{ minHeight: 0, minWidth: 0 }}>
                    <Icon name="x" size={12} color={palette.text3} />
                  </Pressable>
                </View>
                <Input
                  value={newTitle()}
                  onChange={(event) => newTitle.set(event.value)}
                  placeholder="任务标题"
                  style={{
                    height: 30,
                    backgroundColor: palette.surface2,
                    borderWidth: 1,
                    borderColor: palette.line,
                    borderRadius: 7,
                    color: palette.text,
                    fontSize: 10.5,
                    paddingHorizontal: 9,
                    placeholderColor: palette.text3,
                    caretColor: palette.accent,
                  }}
                />
                <Input
                  value={newGoal()}
                  onChange={(event) => newGoal.set(event.value)}
                  placeholder="补充目标或验收标准（可选）"
                  multiline
                  style={{
                    minHeight: 54,
                    backgroundColor: palette.surface2,
                    borderWidth: 1,
                    borderColor: palette.line,
                    borderRadius: 7,
                    color: palette.text,
                    fontSize: 10.5,
                    paddingHorizontal: 9,
                    paddingVertical: 7,
                    placeholderColor: palette.text3,
                    caretColor: palette.accent,
                  }}
                />
                {createError() ? <ErrorBanner message={createError()!} /> : null}
                <View style={{ flexDirection: "row", justifyContent: "flex-end", gap: 6 }}>
                  <Button label="取消" kind="quiet" size="sm" onPress={() => newTaskOpen.set(false)} />
                  <Button label="创建任务" kind="primary" size="sm" disabled={creating()} onPress={() => void createTask()} />
                </View>
              </SectionCard>
            ) : null}

            <Scroll style={{ flex: 1 }}>
              <View style={{ flexDirection: "row", alignItems: "flex-start", gap: 10, paddingBottom: 12 }}>
                <View style={{ flex: 1, minWidth: 0, gap: 10 }}>
                  {tab() === "overview" ? (
                    <View style={{ gap: 10 }}>
                      <SectionCard>
                        <View style={{ flexDirection: "row", alignItems: "center", gap: 8 }}>
                          <T style={{ flex: 1, fontSize: 11.5, fontWeight: 600 }}>项目目标与进度</T>
                          <T style={{ fontSize: 17, fontWeight: 600, color: palette.accent }}>
                            {`${Math.round(progress() * 100)}%`}
                          </T>
                        </View>
                        <ProgressBar value={progress()} height={6} color={palette.accent} />
                        <T style={{ fontSize: 10.5, color: palette.text2 }} numberOfLines={2}>
                          {project()!.goal || "尚未设置目标。"}
                        </T>
                        <Divider />
                        <View style={{ flexDirection: "row", alignItems: "center", gap: 14 }}>
                          <View style={{ flexDirection: "row", alignItems: "center", gap: 5 }}>
                            <Icon name="circle-check" size={12} color={palette.green} />
                            <T style={{ fontSize: 9, color: palette.text2 }}>{`已完成 ${done().length}`}</T>
                          </View>
                          <View style={{ flexDirection: "row", alignItems: "center", gap: 5 }}>
                            <Icon name="circle-dot" size={12} color={palette.accent} />
                            <T style={{ fontSize: 9, color: palette.text2 }}>{`进行中 ${running().length}`}</T>
                          </View>
                          <View style={{ flexDirection: "row", alignItems: "center", gap: 5 }}>
                            <Icon name="clock" size={12} color={palette.text3} />
                            <T style={{ fontSize: 9, color: palette.text2 }}>{`待开始 ${todo().length}`}</T>
                          </View>
                          <View style={{ flex: 1 }} />
                          <T style={{ fontSize: 9, color: palette.accent }}>{`需要你 ${waiting().length}`}</T>
                        </View>
                      </SectionCard>

                      <SectionCard style={{ padding: 0, gap: 0, overflow: "hidden" }}>
                        <View style={{ height: 34, flexDirection: "row", alignItems: "center", gap: 8, paddingHorizontal: 11, borderBottomWidth: 1, borderBottomColor: palette.line }}>
                          <T style={{ flex: 1, fontSize: 11, fontWeight: 600 }} numberOfLines={1}>
                            项目中的任务
                          </T>
                          <Pressable
                            label="查看全部任务"
                            onPress={() => tab.set("tasks")}
                            style={{ minHeight: 0, minWidth: 0 }}
                          >
                            <T style={{ fontSize: 8.5, color: palette.text3 }} numberOfLines={1}>
                              {`查看全部 ${tasks().length}`}
                            </T>
                          </Pressable>
                        </View>
                        {tasks().length ? (
                          tasks()
                            .slice()
                            .sort((left, right) => {
                              const rank = (state: string): number =>
                                state === "running" ? 0 : state === "waiting_approval" || state === "waiting_input" ? 1 : state === "paused" ? 2 : 3;
                              return rank(left.state) - rank(right.state);
                            })
                            .slice(0, 6)
                            .map((task, index) => (
                              <View
                                style={{
                                  borderBottomWidth: index < Math.min(tasks().length, 6) - 1 ? 1 : 0,
                                  borderBottomColor: palette.line,
                                }}
                              >
                                <TaskRow task={task} onOpen={() => props.onOpenTask(task.id)} />
                              </View>
                            ))
                        ) : (
                          <View style={{ padding: 11 }}>
                            <EmptyState icon="list-checks" title="还没有任务" detail="点击新建任务，让 Agent 从目标开始拆解。" compact />
                          </View>
                        )}
                      </SectionCard>

                      <SectionCard style={{ padding: 0, gap: 0, overflow: "hidden" }}>
                        <View style={{ height: 34, flexDirection: "row", alignItems: "center", gap: 8, paddingHorizontal: 11, borderBottomWidth: 1, borderBottomColor: palette.line }}>
                          <T style={{ flex: 1, fontSize: 11, fontWeight: 600 }}>最近交付物</T>
                          <T style={{ fontSize: 8.5, color: palette.text3 }}>{`${deliverables().length} 个`}</T>
                        </View>
                        {artifacts().length ? (
                          artifacts()
                            .slice(0, 3)
                            .map((artifact, index) => {
                              const name =
                                typeof artifact.metadata?.name === "string"
                                  ? String(artifact.metadata.name)
                                  : artifact.name || fileName(artifact.uri ?? "");
                              return (
                                <Pressable
                                  label={`打开交付物 ${name}`}
                                  onPress={() => {
                                    if (artifact.task_id) props.onOpenTask(artifact.task_id);
                                  }}
                                  style={{
                                    minHeight: 0,
                                    minWidth: 0,
                                    height: 34,
                                    flexDirection: "row",
                                    alignItems: "center",
                                    gap: 8,
                                    paddingHorizontal: 11,
                                    borderBottomWidth: index < Math.min(artifacts().length, 3) - 1 ? 1 : 0,
                                    borderBottomColor: palette.line,
                                  }}
                                  hoverStyle={{ backgroundColor: palette.surface2 }}
                                >
                                  <Icon name="file-text" size={12} color={palette.green} />
                                  <T style={{ flex: 1, fontSize: 9.5 }} numberOfLines={1}>
                                    {name}
                                  </T>
                                  <T style={{ fontSize: 8.5, color: palette.text3 }} numberOfLines={1}>
                                    {`${artifact.kind} · ${formatAgo(artifact.created_at)}`}
                                  </T>
                                  <Badge label="交付物" color={palette.green} background={palette.greenSoft} />
                                </Pressable>
                              );
                            })
                        ) : (
                          <View style={{ padding: 11, flexDirection: "row", alignItems: "center", gap: 8 }}>
                            <Icon name="file-text" size={13} color={palette.text3} />
                            <T style={{ flex: 1, fontSize: 9.5, color: palette.text3 }} numberOfLines={1}>
                              {deliverables().length
                                ? "交付物条目已归属，正在读取文件详情。"
                                : "任务完成后，产物会出现在这里。"}
                            </T>
                          </View>
                        )}
                      </SectionCard>

                      <SectionCard style={{ padding: 0, gap: 0, overflow: "hidden" }}>
                        <View style={{ height: 32, flexDirection: "row", alignItems: "center", gap: 8, paddingHorizontal: 11, borderBottomWidth: 1, borderBottomColor: palette.line }}>
                          <T style={{ flex: 1, fontSize: 11, fontWeight: 600 }}>里程碑</T>
                          <T style={{ fontSize: 8.5, color: palette.text3 }}>项目日历</T>
                        </View>
                        {sortedMilestones().length ? (
                          sortedMilestones().map((task, index) => (
                            <View
                              style={{
                                height: 30,
                                flexDirection: "row",
                                alignItems: "center",
                                gap: 8,
                                paddingHorizontal: 11,
                                borderBottomWidth: index < sortedMilestones().length - 1 ? 1 : 0,
                                borderBottomColor: palette.line,
                              }}
                            >
                              <View style={{ width: 6, height: 6, borderRadius: 3, backgroundColor: stateColor(task.state) }} />
                              <T style={{ flex: 1, fontSize: 9.5 }} numberOfLines={1}>
                                {task.title}
                              </T>
                              <T style={{ fontSize: 8.5, color: palette.text3 }} numberOfLines={1}>
                                {`${formatAgo(task.ended_at ?? task.created_at)} · ${stateLabel(task.state)}`}
                              </T>
                            </View>
                          ))
                        ) : (
                          <View style={{ padding: 11 }}>
                            <T style={{ fontSize: 9.5, color: palette.text3 }}>尚无里程碑事件。</T>
                          </View>
                        )}
                      </SectionCard>
                    </View>
                  ) : null}

                  {tab() === "tasks" ? (
                    <SectionCard style={{ padding: 0, gap: 0, overflow: "hidden" }}>
                      <View style={{ height: 34, flexDirection: "row", alignItems: "center", gap: 8, paddingHorizontal: 11, borderBottomWidth: 1, borderBottomColor: palette.line }}>
                        <T style={{ flex: 1, fontSize: 11, fontWeight: 600 }}>全部任务</T>
                        <T style={{ fontSize: 8.5, color: palette.text3 }}>{`${tasks().length} 个`}</T>
                      </View>
                      {tasks().length ? (
                        tasks().map((task, index) => (
                          <View
                            style={{
                              borderBottomWidth: index < tasks().length - 1 ? 1 : 0,
                              borderBottomColor: palette.line,
                            }}
                          >
                            <TaskRow task={task} onOpen={() => props.onOpenTask(task.id)} />
                          </View>
                        ))
                      ) : (
                        <View style={{ padding: 11 }}>
                          <EmptyState icon="list-checks" title="还没有任务" detail="从新建任务开始。" compact />
                        </View>
                      )}
                    </SectionCard>
                  ) : null}

                  {tab() === "threads" ? (
                    <SectionCard style={{ padding: 0, gap: 0, overflow: "hidden" }}>
                      <View style={{ height: 34, flexDirection: "row", alignItems: "center", gap: 8, paddingHorizontal: 11, borderBottomWidth: 1, borderBottomColor: palette.line }}>
                        <T style={{ flex: 1, fontSize: 11, fontWeight: 600 }}>项目线程</T>
                        <T style={{ fontSize: 8.5, color: palette.text3 }}>{`${threadCount()} 个`}</T>
                      </View>
                      {threadIds().length ? (
                        <View style={{ paddingHorizontal: 11, paddingVertical: 5 }}>
                          {threadIds().map((id) => {
                            const subscription = threadBy(id);
                            return (
                              <ThreadRow
                                name={threadName(id)}
                                detail={`${subscription?.target ?? shortId(id)} · ${formatAgo(subscription?.last_activity_at)}`}
                                unread={unreadForThread(id)}
                                state={subscription?.state ?? "active"}
                              />
                            );
                          })}
                        </View>
                      ) : (
                        <View style={{ padding: 11 }}>
                          <EmptyState
                            icon="git-branch"
                            title="还没有线程"
                            detail="信道路由到项目后，线程归属会写在这里。"
                            compact
                          />
                        </View>
                      )}
                    </SectionCard>
                  ) : null}

                  {tab() === "deliverables" ? (
                    <SectionCard style={{ padding: 0, gap: 0, overflow: "hidden" }}>
                      <View style={{ height: 34, flexDirection: "row", alignItems: "center", gap: 8, paddingHorizontal: 11, borderBottomWidth: 1, borderBottomColor: palette.line }}>
                        <T style={{ flex: 1, fontSize: 11, fontWeight: 600 }}>交付物</T>
                        <T style={{ fontSize: 8.5, color: palette.text3 }}>{`${deliverables().length} 个`}</T>
                      </View>
                      {artifacts().length ? (
                        artifacts().map((artifact, index) => {
                          const name =
                            typeof artifact.metadata?.name === "string"
                              ? String(artifact.metadata.name)
                              : artifact.name || fileName(artifact.uri ?? "");
                          return (
                            <Pressable
                              label={`打开交付物 ${name}`}
                              onPress={() => {
                                if (artifact.task_id) props.onOpenTask(artifact.task_id);
                              }}
                              style={{
                                minHeight: 0,
                                minWidth: 0,
                                height: 40,
                                flexDirection: "row",
                                alignItems: "center",
                                gap: 9,
                                paddingHorizontal: 11,
                                borderBottomWidth: index < artifacts().length - 1 ? 1 : 0,
                                borderBottomColor: palette.line,
                              }}
                              hoverStyle={{ backgroundColor: palette.surface2 }}
                            >
                              <View
                                style={{
                                  width: 26,
                                  height: 26,
                                  borderRadius: 6,
                                  backgroundColor: palette.greenSoft,
                                  alignItems: "center",
                                  justifyContent: "center",
                                }}
                              >
                                <Icon name="file-text" size={13} color={palette.green} />
                              </View>
                              <View style={{ flex: 1, minWidth: 0, gap: 1 }}>
                                <T style={{ fontSize: 10.5, fontWeight: 600 }} numberOfLines={1}>
                                  {name}
                                </T>
                                <T style={{ fontSize: 8.5, color: palette.text3 }} numberOfLines={1}>
                                  {`${artifact.kind} · ${formatAgo(artifact.created_at)}`}
                                </T>
                              </View>
                              <Mono style={{ fontSize: 8, color: palette.text3 }}>{shortId(artifact.id)}</Mono>
                              <Badge label="交付物" color={palette.green} background={palette.greenSoft} />
                              <Icon name="chevron-right" size={12} color={palette.text3} />
                            </Pressable>
                          );
                        })
                      ) : (
                        <View style={{ padding: 11 }}>
                          <EmptyState
                            icon="file-text"
                            title={deliverables().length ? "正在读取交付物" : "还没有交付物"}
                            detail={
                              deliverables().length
                                ? "归属记录存在，文件详情由任务回执异步加载。"
                                : "任务生成的文档、表格和补丁会出现在这里。"
                            }
                            compact
                          />
                        </View>
                      )}
                    </SectionCard>
                  ) : null}

                  {tab() === "decisions" ? (
                    <View style={{ gap: 10 }}>
                      <SectionCard style={{ padding: 0, gap: 0, overflow: "hidden" }}>
                        <View style={{ height: 34, flexDirection: "row", alignItems: "center", gap: 8, paddingHorizontal: 11, borderBottomWidth: 1, borderBottomColor: palette.line }}>
                          <T style={{ flex: 1, fontSize: 11, fontWeight: 600 }}>待你决定</T>
                          <T style={{ fontSize: 8.5, color: palette.text3 }}>{`${projectApprovals().length} 项`}</T>
                        </View>
                        {projectApprovals().length ? (
                          projectApprovals().map((approval, index) => (
                            <View
                              style={{
                                paddingHorizontal: 11,
                                paddingVertical: 9,
                                gap: 6,
                                borderBottomWidth: index < projectApprovals().length - 1 ? 1 : 0,
                                borderBottomColor: palette.line,
                              }}
                            >
                              <View style={{ flexDirection: "row", alignItems: "center", gap: 7 }}>
                                <RiskBadge risk={String(approval.risk)} />
                                <T style={{ flex: 1, fontSize: 10, fontWeight: 600 }} numberOfLines={1}>
                                  {approval.action?.summary || approval.action?.tool || "待审批动作"}
                                </T>
                                <Mono style={{ fontSize: 8, color: palette.red }}>{formatExpiry(approval.expires_at)}</Mono>
                              </View>
                              <T style={{ fontSize: 9, color: palette.text3 }} numberOfLines={2}>
                                {approval.action?.impact || "外部副作用动作，需要确认后执行。"}
                              </T>
                              <View style={{ flexDirection: "row", justifyContent: "flex-end", gap: 6 }}>
                                <Button label="查看" kind="secondary" size="sm" onPress={() => props.onOpenTask(approval.task_id)} />
                                <Button
                                  label="批准"
                                  kind="primary"
                                  size="sm"
                                  disabled={busy() || String(approval.risk) === "R3"}
                                  onPress={() => void respond(approval, "approve")}
                                />
                              </View>
                            </View>
                          ))
                        ) : (
                          <View style={{ padding: 11 }}>
                            <EmptyState
                              icon="check-check"
                              title="没有待决事项"
                              detail="Agent 在策略范围内自主执行。"
                              compact
                            />
                          </View>
                        )}
                      </SectionCard>

                      {decisionIds().length ? (
                        <SectionCard style={{ padding: 0, gap: 0, overflow: "hidden" }}>
                          <View style={{ height: 30, flexDirection: "row", alignItems: "center", gap: 8, paddingHorizontal: 11, borderBottomWidth: 1, borderBottomColor: palette.line }}>
                            <T style={{ flex: 1, fontSize: 10.5, fontWeight: 600 }}>已归档决策归属</T>
                            <T style={{ fontSize: 8.5, color: palette.text3 }}>{`${decisionIds().length} 条`}</T>
                          </View>
                          {decisionIds().slice(0, 6).map((id, index) => (
                            <View
                              style={{
                                height: 28,
                                flexDirection: "row",
                                alignItems: "center",
                                gap: 8,
                                paddingHorizontal: 11,
                                borderBottomWidth: index < Math.min(decisionIds().length, 6) - 1 ? 1 : 0,
                                borderBottomColor: palette.line,
                              }}
                            >
                              <Icon name="circle-check" size={11} color={palette.text3} />
                              <Mono style={{ flex: 1, fontSize: 9, color: palette.text3 }} numberOfLines={1}>
                                {id}
                              </Mono>
                            </View>
                          ))}
                        </SectionCard>
                      ) : null}
                    </View>
                  ) : null}
                </View>

                <View style={{ width: 264, flexShrink: 0, gap: 10 }}>
                  <SectionCard style={{ padding: 10, gap: 6 }}>
                    <View style={{ flexDirection: "row", alignItems: "center", gap: 6 }}>
                      <T style={{ flex: 1, fontSize: 10.5, fontWeight: 600 }}>项目线程</T>
                      <T style={{ fontSize: 8, color: palette.text3 }}>{`${threadCount()} 个`}</T>
                      <T style={{ fontSize: 8, color: palette.accent }}>{`未读 ${unread()}`}</T>
                    </View>
                    {threadIds().length ? (
                      threadIds().slice(0, 4).map((id) => {
                        const subscription = threadBy(id);
                        return (
                          <ThreadRow
                            name={threadName(id)}
                            detail={`${subscription?.target ?? shortId(id)} · ${formatAgo(subscription?.last_activity_at)}`}
                            unread={unreadForThread(id)}
                            state={subscription?.state ?? "active"}
                          />
                        );
                      })
                    ) : (
                      <T style={{ fontSize: 9, color: palette.text3 }}>还没有归属线程。</T>
                    )}
                  </SectionCard>

                  <SectionCard style={{ padding: 10, gap: 6 }}>
                    <View style={{ flexDirection: "row", alignItems: "center", gap: 6 }}>
                      <T style={{ flex: 1, fontSize: 10.5, fontWeight: 600 }}>成员与角色</T>
                      <T style={{ fontSize: 8, color: palette.text3 }}>{`${(overview()?.members ?? []).length} 人`}</T>
                    </View>
                    {(overview()?.members ?? []).length ? (
                      (overview()?.members ?? []).slice(0, 4).map((member) => (
                        <MemberRow
                          name={member}
                          role={member === project()!.created_by ? "创建者 · 全部权限" : "成员 · 项目访问"}
                        />
                      ))
                    ) : (
                      <T style={{ fontSize: 9, color: palette.text3 }}>尚未添加成员。</T>
                    )}
                  </SectionCard>

                  <SectionCard accent style={{ padding: 10, gap: 7 }}>
                    <View style={{ flexDirection: "row", alignItems: "center", gap: 6 }}>
                      <Icon name="circle-help" size={12} color={palette.accent} />
                      <T style={{ flex: 1, fontSize: 10.5, fontWeight: 600 }}>待你决定</T>
                      <Badge label={String(projectApprovals().length)} color={palette.accentInk} background={palette.accent} />
                    </View>
                    {pendingDecision() ? (
                      <View style={{ gap: 6 }}>
                        <T style={{ fontSize: 9.5, color: palette.text2 }} numberOfLines={2}>
                          {`是否批准：${pendingDecision()!.action?.summary || pendingDecision()!.action?.tool || "外部动作"}？`}
                        </T>
                        <T style={{ fontSize: 8.5, color: palette.text3 }} numberOfLines={2}>
                          {pendingDecision()!.action?.impact || "批准后 Agent 才会执行。"}
                        </T>
                        <View style={{ flexDirection: "row", gap: 6 }}>
                          <Button
                            label="查看"
                            kind="secondary"
                            size="sm"
                            onPress={() => props.onOpenTask(pendingDecision()!.task_id)}
                          />
                          <Button
                            label="批准"
                            kind="primary"
                            size="sm"
                            disabled={busy() || String(pendingDecision()!.risk) === "R3"}
                            onPress={() => void respond(pendingDecision()!, "approve")}
                          />
                        </View>
                      </View>
                    ) : (
                      <T style={{ fontSize: 9.5, color: palette.text3 }} numberOfLines={2}>
                        没有待审批动作；Agent 正在策略范围内推进。
                      </T>
                    )}
                  </SectionCard>
                </View>
              </View>
            </Scroll>
          </View>
        ) : null}
      </View>

      {showInspector() && project() ? (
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
          <View style={{ flexDirection: "row", alignItems: "center", justifyContent: "space-between" }}>
            <T style={{ fontSize: 11.5, fontWeight: 600, color: palette.text2 }}>项目概览</T>
            <Icon name="more-horizontal" size={16} color={palette.text3} />
          </View>

          {newTaskOpen() ? (
            <SectionCard>
              <View style={{ flexDirection: "row", alignItems: "center", gap: 7 }}>
                <Icon name="plus" size={13} color={palette.accent} />
                <T style={{ flex: 1, fontSize: 11, fontWeight: 600 }}>在项目中新建任务</T>
                <Pressable label="关闭" onPress={() => newTaskOpen.set(false)} style={{ minHeight: 0, minWidth: 0 }}>
                  <Icon name="x" size={12} color={palette.text3} />
                </Pressable>
              </View>
              <Input
                value={newTitle()}
                onChange={(event) => newTitle.set(event.value)}
                placeholder="任务标题"
                style={{
                  height: 30,
                  backgroundColor: palette.surface2,
                  borderWidth: 1,
                  borderColor: palette.line,
                  borderRadius: 7,
                  color: palette.text,
                  fontSize: 10.5,
                  paddingHorizontal: 9,
                  placeholderColor: palette.text3,
                  caretColor: palette.accent,
                }}
              />
              <Input
                value={newGoal()}
                onChange={(event) => newGoal.set(event.value)}
                placeholder="目标或验收标准（可选）"
                multiline
                style={{
                  minHeight: 54,
                  backgroundColor: palette.surface2,
                  borderWidth: 1,
                  borderColor: palette.line,
                  borderRadius: 7,
                  color: palette.text,
                  fontSize: 10.5,
                  paddingHorizontal: 9,
                  paddingVertical: 7,
                  placeholderColor: palette.text3,
                  caretColor: palette.accent,
                }}
              />
              {createError() ? <ErrorBanner message={createError()!} /> : null}
              <View style={{ flexDirection: "row", justifyContent: "flex-end", gap: 6 }}>
                <Button label="取消" kind="quiet" size="sm" onPress={() => newTaskOpen.set(false)} />
                <Button label="创建" kind="primary" size="sm" disabled={creating()} onPress={() => void createTask()} />
              </View>
            </SectionCard>
          ) : null}

          <Scroll style={{ flex: 1 }}>
            <View style={{ gap: 12, paddingBottom: 8 }}>
              <SectionCard>
                <View style={{ flexDirection: "row", alignItems: "center", gap: 7 }}>
                  <T style={{ flex: 1, fontSize: 10.5, fontWeight: 600, color: palette.text2 }}>项目自治等级</T>
                  <Badge label={`${autonomy()} 自治`} color={palette.accent} background={palette.accentSoft} />
                </View>
                <View style={{ flexDirection: "row", gap: 3 }}>
                  {[0, 1, 2, 3, 4].map((index) => (
                    <View
                      style={{
                        flex: 1,
                        height: 4,
                        borderRadius: 2,
                        backgroundColor:
                          index <= ["L0", "L1", "L2", "L3", "L4"].indexOf(autonomy())
                            ? palette.accent
                            : palette.surface3,
                      }}
                    />
                  ))}
                </View>
                <T style={{ fontSize: 9, color: palette.text3, lineHeight: 14 }} numberOfLines={3}>
                  {autonomyDescription(autonomy())}
                </T>
              </SectionCard>

              <SectionCard style={{ padding: 0, gap: 0, overflow: "hidden" }}>
                <View style={{ height: 32, flexDirection: "row", alignItems: "center", gap: 7, paddingHorizontal: 11, borderBottomWidth: 1, borderBottomColor: palette.line }}>
                  <Icon name="brain" size={12} color={palette.accent} />
                  <T style={{ flex: 1, fontSize: 10.5, fontWeight: 600 }}>项目记忆</T>
                  <T style={{ fontSize: 8.5, color: palette.text3 }}>编辑</T>
                </View>
                {(overview()?.memories ?? []).length ? (
                  (overview()?.memories ?? []).slice(0, 3).map((memory, index) => (
                    <View
                      style={{
                        paddingHorizontal: 11,
                        paddingVertical: 7,
                        gap: 2,
                        borderBottomWidth: index < Math.min((overview()?.memories ?? []).length, 3) - 1 ? 1 : 0,
                        borderBottomColor: palette.line,
                      }}
                    >
                      <T style={{ fontSize: 9.5, fontWeight: 600 }} numberOfLines={1}>
                        {memory.title}
                      </T>
                      <T style={{ fontSize: 8.5, color: palette.text3 }} numberOfLines={2}>
                        {memory.content}
                      </T>
                      <Mono style={{ fontSize: 7.5, color: palette.text3 }} numberOfLines={1}>
                        {`${memory.kind ?? "memory"} · ${memory.tier ?? "workspace"} · ${Math.round((memory.confidence ?? 0) * 100)}%`}
                      </Mono>
                    </View>
                  ))
                ) : (
                  <View style={{ padding: 11 }}>
                    <T style={{ fontSize: 9, color: palette.text3 }}>项目还没有沉淀记忆。</T>
                  </View>
                )}
              </SectionCard>

              <SectionCard>
                <T style={{ fontSize: 10.5, fontWeight: 600, color: palette.text2 }}>项目策略</T>
                <Fact label="自主级别" value={autonomy()} mono />
                <Fact label="风险上限" value={String(policy().risk_ceiling ?? "继承工作区")} mono />
                <Fact label="记忆范围" value={String(policy().memory_scope ?? "workspace")} mono />
                <Divider />
                <T style={{ fontSize: 8.5, color: palette.text3 }} numberOfLines={2}>
                  项目策略只填充任务未显式指定的字段，不覆盖任务的自主级别。
                </T>
              </SectionCard>

              <SectionCard>
                <View style={{ flexDirection: "row", alignItems: "center", gap: 7 }}>
                  <T style={{ flex: 1, fontSize: 10.5, fontWeight: 600, color: palette.text2 }}>项目预算</T>
                  <Mono style={{ fontSize: 10.5, color: palette.accent }}>
                    {`${formatCost(budgetUsage())} / ${budgetCap() === null ? "未配置" : formatCost(budgetCap())}`}
                  </Mono>
                </View>
                <ProgressBar value={budgetPercent()} max={100} height={4} color={palette.accent} />
                <Fact label="今日" value={formatCost(budget()?.today_micros ?? 0)} mono />
                <Fact label="本月" value={formatCost(budget()?.month_micros ?? 0)} mono />
                <Fact label="已归属" value={`${overview()?.counts?.items ?? 0} 项`} mono />
              </SectionCard>

              <SectionCard style={{ padding: 0, gap: 0, overflow: "hidden" }}>
                <View style={{ height: 32, flexDirection: "row", alignItems: "center", gap: 7, paddingHorizontal: 11, borderBottomWidth: 1, borderBottomColor: palette.line }}>
                  <Icon name="layers" size={12} color={palette.text3} />
                  <T style={{ flex: 1, fontSize: 10.5, fontWeight: 600 }}>项目上下文包</T>
                  <T style={{ fontSize: 8.5, color: palette.text3 }}>{`${projectPacks().length} 个`}</T>
                </View>
                {projectPacks().length ? (
                  projectPacks().slice(0, 3).map((pack, index) => (
                    <View
                      style={{
                        paddingHorizontal: 11,
                        paddingVertical: 7,
                        gap: 2,
                        borderBottomWidth: index < Math.min(projectPacks().length, 3) - 1 ? 1 : 0,
                        borderBottomColor: palette.line,
                      }}
                    >
                      <T style={{ fontSize: 9.5 }} numberOfLines={1}>
                        {pack.name || shortId(pack.id)}
                      </T>
                      <T style={{ fontSize: 8, color: palette.text3 }} numberOfLines={1}>
                        {`${pack.sources.length} 个来源 · ${stateLabel(pack.state)}`}
                      </T>
                    </View>
                  ))
                ) : (
                  <View style={{ padding: 11 }}>
                    <T style={{ fontSize: 9, color: palette.text3 }}>未归属上下文包。</T>
                  </View>
                )}
              </SectionCard>
            </View>
          </Scroll>

          <Button
            label={archiveArmed() ? "确认归档项目" : "归档项目"}
            kind="secondary"
            size="md"
            disabled={busy()}
            onPress={() => void archiveProject()}
            style={{ alignSelf: "stretch", height: 34, minHeight: 34 }}
          />
        </View>
      ) : null}
    </View>
  );
}
