// 16 · 手机 · 项目 — project list with the aggregate fields returned by
// `projects.list`; no per-project fetch, so the list stays a single RPC.

import { Input } from "nsh/base";
import { Scroll, View, signal } from "nsh";
import {
  Button,
  EmptyState,
  ErrorBanner,
  LoadingState,
  Mono,
  Pressable,
  ProgressBar,
  T,
} from "../components/design";
import { Icon } from "../components/icons";
import { MobileHeader, MobileTitle } from "../components/shell";
import { RpcError, type RpcClient } from "../lib/rpc";
import { usePolling } from "../lib/poll";
import { formatAgo, formatCost, stateLabel } from "../lib/labels";
import { palette } from "../theme";

/** Shape of one `projects.list` row; newer daemons may add task counters. */
interface ProjectItem {
  id: string;
  name: string;
  status?: string;
  state?: string;
  description?: string;
  goal?: string;
  updated_at?: string;
  created_at?: string;
  archived?: boolean;
  task_count?: number;
  open_tasks?: number;
  pending_decisions?: number;
  progress?: number;
  members?: string[];
  due_at?: string;
  budget_micros?: number;
  budget_limit_micros?: number;
}

interface ProjectListResult {
  projects: ProjectItem[];
}

interface ProjectTone {
  badgeBg: string;
  badgeFg: string;
  fill: string;
}

function isArchived(project: ProjectItem): boolean {
  const status = String(project.status ?? "").trim().toLowerCase();
  const state = String(project.state ?? "").trim().toLowerCase();
  return project.archived === true || status === "archived" || state === "archived";
}

function isPendingDecision(project: ProjectItem): boolean {
  const state = String(project.state ?? "").trim().toLowerCase();
  if (state === "waiting_approval" || state === "waiting_input" || state === "blocked") {
    return true;
  }
  if (typeof project.pending_decisions === "number") return project.pending_decisions > 0;
  // Older summaries only expose the open-task counter.
  return typeof project.open_tasks === "number" && project.open_tasks > 0;
}

/** Real progress when available, else derived from task counters, else null. */
function projectRatio(project: ProjectItem): number | null {
  if (typeof project.progress === "number" && Number.isFinite(project.progress)) {
    const ratio = project.progress > 1 ? project.progress / 100 : project.progress;
    return Math.max(0, Math.min(1, ratio));
  }
  if (
    typeof project.task_count === "number" &&
    project.task_count > 0 &&
    typeof project.open_tasks === "number"
  ) {
    const done = Math.max(0, project.task_count - project.open_tasks);
    return done / project.task_count;
  }
  if (isArchived(project)) return 1;
  return null;
}

function projectStatusLabel(project: ProjectItem): string {
  if (isArchived(project)) return "已归档";
  if (isPendingDecision(project)) return "待决策";
  const state = String(project.state ?? "").trim().toLowerCase();
  if (state && state !== "active") return stateLabel(state);
  return "进行中";
}

function projectTone(project: ProjectItem, ratio: number | null): ProjectTone {
  if (isArchived(project)) {
    return { badgeBg: palette.surface3, badgeFg: palette.text3, fill: palette.text3 };
  }
  if (ratio !== null && ratio >= 1) {
    return { badgeBg: palette.greenSoft, badgeFg: palette.green, fill: palette.green };
  }
  return { badgeBg: palette.accentSoft, badgeFg: palette.accent, fill: palette.accent };
}

function initialOf(member: string): string {
  const value = member.trim();
  return value ? value.slice(0, 1).toUpperCase() : "?";
}

function StatCard(props: { value: number; label: string; color: string }) {
  return (
    <View
      style={{
        flex: 1,
        backgroundColor: palette.surface,
        borderWidth: 1,
        borderColor: palette.line,
        borderRadius: 9,
        paddingVertical: 8,
        paddingHorizontal: 10,
        gap: 1,
      }}
    >
      <T style={{ fontSize: 17, fontWeight: 600, color: props.color }}>{String(props.value)}</T>
      <T style={{ fontSize: 8, color: palette.text3 }}>{props.label}</T>
    </View>
  );
}

function MemberStack(props: { members: string[] }) {
  if (props.members.length === 0) return null;
  return (
    <View
      style={{
        width: 16 + (Math.min(props.members.length, 3) - 1) * 11,
        height: 16,
      }}
    >
      {props.members.slice(0, 3).map((member, index) => (
        <View
          style={{
            position: "absolute",
            left: index * 11,
            top: 0,
            width: 16,
            height: 16,
            borderRadius: 8,
            borderWidth: 1,
            borderColor: palette.surface,
            backgroundColor: index % 2 === 0 ? palette.surface3 : palette.accentSoft,
            alignItems: "center",
            justifyContent: "center",
            zIndex: 3 - index,
          }}
        >
          <T
            style={{
              fontSize: 6.5,
              fontWeight: 600,
              color: index % 2 === 0 ? palette.text2 : palette.accent,
            }}
          >
            {initialOf(member)}
          </T>
        </View>
      ))}
    </View>
  );
}

function projectBadgeLabel(project: ProjectItem): string {
  const ratio = projectRatio(project);
  return ratio === null ? projectStatusLabel(project) : `${Math.round(ratio * 100)}%`;
}

function projectMeta(project: ProjectItem): string {
  const summary = String(project.description ?? project.goal ?? "").trim();
  const parts: string[] = [];
  if (summary) parts.push(summary);
  if (typeof project.open_tasks === "number" && project.open_tasks > 0) {
    parts.push(`${project.open_tasks} 待处理`);
  } else if (typeof project.task_count === "number") {
    parts.push(`${project.task_count} 个任务`);
  }
  if (parts.length === 0) parts.push(projectStatusLabel(project));
  return parts.join(" · ");
}

function projectDueText(project: ProjectItem): string {
  return project.due_at
    ? `截止 ${formatAgo(project.due_at)}`
    : `更新 ${formatAgo(project.updated_at ?? project.created_at)}`;
}

function projectDueTone(project: ProjectItem): string {
  if (isArchived(project)) return palette.green;
  if (isPendingDecision(project)) return palette.accent;
  return palette.text3;
}

function projectBudgetText(project: ProjectItem): string | null {
  if (typeof project.budget_micros === "number") {
    if (typeof project.budget_limit_micros === "number") {
      return `${formatCost(project.budget_micros)} / ${formatCost(project.budget_limit_micros)}`;
    }
    return formatCost(project.budget_micros);
  }
  return typeof project.task_count === "number" ? `${project.task_count} 任务` : null;
}

function ProjectCard(props: { project: ProjectItem; onPress: () => void }) {
  return (
    <Pressable
      testID={`projects-card-${props.project.id}`}
      label={props.project.name}
      onPress={props.onPress}
      style={{
        minHeight: 0,
        minWidth: 0,
        backgroundColor: palette.surface,
        borderWidth: 1,
        borderColor: palette.line,
        borderRadius: 12,
        paddingVertical: 10,
        paddingHorizontal: 12,
        gap: 7,
      }}
      hoverStyle={{ backgroundColor: palette.surface2 }}
    >
      <View style={{ flexDirection: "row", alignItems: "flex-start", gap: 8 }}>
        <View style={{ flex: 1, gap: 2 }}>
          <T style={{ fontSize: 12.5, fontWeight: 600, numberOfLines: 1 }}>
            {props.project.name}
          </T>
          <T style={{ fontSize: 8.5, numberOfLines: 1, color: palette.text3 }}>
            {projectMeta(props.project)}
          </T>
        </View>
        <View
          style={{
            paddingHorizontal: 6,
            paddingVertical: 2,
            borderRadius: 4,
            backgroundColor: projectTone(props.project, projectRatio(props.project)).badgeBg,
          }}
        >
          <T
            style={{
              fontSize: 8,
              fontWeight: 600,
              color: projectTone(props.project, projectRatio(props.project)).badgeFg,
            }}
          >
            {projectBadgeLabel(props.project)}
          </T>
        </View>
      </View>

      <View style={{ flexDirection: "row", alignItems: "center", gap: 8 }}>
        <ProgressBar
          value={projectRatio(props.project) ?? 0}
          height={4}
          color={projectTone(props.project, projectRatio(props.project)).fill}
          style={{ flex: 1 }}
        />
        <Mono style={{ fontSize: 7.5, color: palette.text2 }}>
          {projectBadgeLabel(props.project)}
        </Mono>
      </View>

      <View style={{ flexDirection: "row", alignItems: "center", gap: 8 }}>
        {(props.project.members ?? []).length > 0 ? (
          <MemberStack members={props.project.members ?? []} />
        ) : null}
        <T
          style={{
            flex: 1,
            fontSize: 8,
            numberOfLines: 1,
            color: projectDueTone(props.project),
            textAlign: "center",
          }}
        >
          {projectDueText(props.project)}
        </T>
        {projectBudgetText(props.project) ? (
          <Mono style={{ fontSize: 7.5, color: palette.text3 }}>
            {projectBudgetText(props.project) ?? ""}
          </Mono>
        ) : null}
      </View>
    </Pressable>
  );
}

export function ProjectsScreen(props: {
  rpc: RpcClient;
  onOpenProject: (projectId: string) => void;
  onNewProject?: () => void;
  onAuthRequired: () => void;
}) {
  const projects = signal<ProjectItem[]>([]);
  const loading = signal(true);
  const loaded = signal(false);
  const error = signal<string | null>(null);
  const formOpen = signal(false);
  const formName = signal("");
  const formGoal = signal("");
  const formError = signal<string | null>(null);
  const formSaving = signal(false);
  const selected = signal<ProjectItem | null>(null);
  let inFlight = false;

  async function load() {
    if (inFlight) return;
    inFlight = true;
    if (!loaded()) loading.set(true);
    try {
      const result = await props.rpc.call<ProjectListResult>("projects.list", { limit: 50 });
      projects.set(result.projects ?? []);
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
    }
  }

  usePolling(load);

  async function createProject() {
    const name = formName().trim();
    if (!name) {
      formError.set("请填写项目名称。");
      return;
    }
    if (formSaving()) return;
    formSaving.set(true);
    formError.set(null);
    try {
      const result = await props.rpc.call<{ project: ProjectItem }>("projects.create", {
        name,
        ...(formGoal().trim() ? { goal: formGoal().trim() } : {}),
      });
      formName.set("");
      formGoal.set("");
      formOpen.set(false);
      selected.set(result.project);
      await load();
    } catch (caught) {
      if (caught instanceof RpcError && caught.authRequired) {
        props.onAuthRequired();
        return;
      }
      formError.set(caught instanceof Error ? caught.message : String(caught));
    } finally {
      formSaving.set(false);
    }
  }

  const active = () => projects().filter((project) => !isArchived(project));
  const pending = () => projects().filter(isPendingDecision);
  const archived = () => projects().filter(isArchived);

  const newProjectAction = (
    <Button
      label="新建项目"
      kind="secondary"
      onPress={() => {
        formError.set(null);
        formOpen.set(true);
      }}
      testID="projects-empty-new"
    />
  );

  return (
    <View testID="projects-screen" style={{ flex: 1, backgroundColor: palette.bg }}>
      <MobileHeader device="MacBook Pro" />
      <MobileTitle
        title="项目"
        meta={`${active().length} 个进行中 · ${pending().length} 个待决策 · 项目级 L3 自治`}
        metaTone="green"
      />
      <Scroll style={{ flex: 1 }}>
        <View style={{ paddingHorizontal: 20, paddingTop: 14, paddingBottom: 12, gap: 10 }}>
          {loading() && !loaded() ? <LoadingState /> : null}
          {error() ? <ErrorBanner message={error()!} onRetry={() => void load()} /> : null}

          {loaded() ? (
            <View style={{ flexDirection: "row", gap: 6 }}>
              <StatCard value={active().length} label="进行中" color={palette.green} />
              <StatCard value={pending().length} label="待决策" color={palette.accent} />
              <StatCard value={archived().length} label="已完成" color={palette.text2} />
            </View>
          ) : null}

          {loaded() && projects().length > 0 ? (
            <View style={{ gap: 8 }}>
              {projects().map((project) => (
                <ProjectCard
                  project={project}
                  onPress={() => selected.set(project)}
                />
              ))}
            </View>
          ) : null}

          {!loading() && projects().length === 0 ? (
            <EmptyState
              icon="folder"
              title="还没有项目"
              detail="把相关任务归到一个目标下，项目会汇总进度与待决策事项。"
              action={newProjectAction}
            />
          ) : null}

          {projects().length > 0 ? (
            <Pressable
              testID="projects-new"
              label="新建项目"
              onPress={() => {
                formError.set(null);
                formOpen.set(true);
              }}
              style={{
                minHeight: 0,
                minWidth: 0,
                height: 34,
                flexDirection: "row",
                alignItems: "center",
                justifyContent: "center",
                gap: 6,
                borderWidth: 1,
                borderColor: palette.lineStrong,
                borderRadius: 9,
              }}
              hoverStyle={{ backgroundColor: palette.surface2 }}
            >
              <Icon name="plus" size={12} color={palette.text2} />
              <T style={{ fontSize: 9, color: palette.text2 }}>新建项目</T>
            </Pressable>
          ) : null}
        </View>
      </Scroll>

      {formOpen() ? (
        <View
          style={{
            position: "absolute",
            left: 0,
            right: 0,
            top: 0,
            bottom: 0,
            backgroundColor: "#000000AA",
            padding: 20,
            justifyContent: "center",
          }}
        >
          <View
            style={{
              backgroundColor: palette.surface,
              borderWidth: 1,
              borderColor: palette.lineStrong,
              borderRadius: 14,
              padding: 16,
              gap: 10,
            }}
          >
            <T style={{ fontSize: 15, fontWeight: 600 }}>新建项目</T>
            <Input
              value={formName()}
              onChange={(event) => formName.set(event.value)}
              placeholder="项目名称"
              accessibilityLabel="项目名称"
              style={{
                height: 40,
                backgroundColor: palette.bg,
                borderWidth: 1,
                borderColor: palette.line,
                borderRadius: 8,
                color: palette.text,
                fontSize: 12,
                paddingHorizontal: 10,
                placeholderColor: palette.text3,
                caretColor: palette.accent,
              }}
            />
            <Input
              value={formGoal()}
              onChange={(event) => formGoal.set(event.value)}
              placeholder="目标（可选）"
              accessibilityLabel="项目目标"
              style={{
                height: 40,
                backgroundColor: palette.bg,
                borderWidth: 1,
                borderColor: palette.line,
                borderRadius: 8,
                color: palette.text,
                fontSize: 12,
                paddingHorizontal: 10,
                placeholderColor: palette.text3,
                caretColor: palette.accent,
              }}
            />
            {formError() ? <ErrorBanner message={formError()!} /> : null}
            <View style={{ flexDirection: "row", justifyContent: "flex-end", gap: 8 }}>
              <Button label="取消" kind="secondary" onPress={() => formOpen.set(false)} />
              <Button
                label="创建"
                kind="primary"
                disabled={formSaving()}
                onPress={() => void createProject()}
              />
            </View>
          </View>
        </View>
      ) : null}

      {selected() && !formOpen() ? (
        <View
          style={{
            position: "absolute",
            left: 0,
            right: 0,
            top: 0,
            bottom: 0,
            backgroundColor: "#000000AA",
            padding: 20,
            justifyContent: "center",
          }}
        >
          <View
            style={{
              backgroundColor: palette.surface,
              borderWidth: 1,
              borderColor: palette.lineStrong,
              borderRadius: 14,
              padding: 16,
              gap: 10,
            }}
          >
            <View style={{ flexDirection: "row", alignItems: "center", gap: 8 }}>
              <T style={{ flex: 1, fontSize: 16, fontWeight: 600 }} numberOfLines={2}>
                {selected()!.name}
              </T>
              <Mono style={{ fontSize: 9, color: palette.text3 }}>
                {stateLabel(selected()!.status ?? selected()!.state ?? "active")}
              </Mono>
            </View>
            <T style={{ fontSize: 11, color: palette.text2 }}>
              {selected()!.goal || selected()!.description || "暂无项目目标"}
            </T>
            <View style={{ flexDirection: "row", gap: 6 }}>
              <StatCard value={selected()!.task_count ?? 0} label="任务" color={palette.green} />
              <StatCard
                value={selected()!.pending_decisions ?? 0}
                label="待决策"
                color={palette.accent}
              />
              <StatCard value={selected()!.members?.length ?? 0} label="成员" color={palette.text2} />
            </View>
            <Button label="关闭" kind="secondary" onPress={() => selected.set(null)} />
          </View>
        </View>
      ) : null}
    </View>
  );
}
