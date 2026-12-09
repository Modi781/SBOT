// 03 · 桌面 · 记忆 — what the agent remembers, where it came from and when it
// stops being used. Reads go through `memory.*`; writes stay on this machine.

import { Input } from "nsh/base";
import { Scroll, View, effect, signal, windowSize } from "nsh";
import { Icon, type IconName } from "../../components/icons";
import {
  Badge,
  Button,
  EmptyState,
  ErrorBanner,
  IconButton,
  LoadingState,
  Mono,
  Pressable,
  ProgressBar,
  SectionHeader,
  StatusDot,
  T,
} from "../../components/design";
import { RpcClient, RpcError } from "../../lib/rpc";
import { usePolling } from "../../lib/poll";
import { formatAgo, formatCount, formatDatePart } from "../../lib/labels";
import { displayFamily, fontSize, palette } from "../../theme";

interface MemoryRecord {
  id: string;
  workspace_id?: string;
  scope: string;
  scope_id?: string;
  tier: string;
  kind: string;
  title: string;
  content: string;
  source: string;
  source_ref?: string | null;
  confidence: number;
  state: string;
  pinned?: boolean;
  created_at?: string;
  updated_at?: string;
}

interface MemoryListResult {
  memories: MemoryRecord[];
}

interface MemoryEpisodesResult {
  episodes: Array<{ task_id: string; title: string; state: string }>;
  truncated?: boolean;
}

interface MemoryVersionsResult {
  versions: Array<{
    id: string;
    version: number;
    title: string;
    edited_by: string;
    created_at?: string;
    reason?: string | null;
  }>;
}

interface MemoryConflictsResult {
  conflicts: Array<{ memory: MemoryRecord; score: number }>;
}

interface ContextPackListResult {
  context_packs: Array<{ id: string; name?: string | null; state: string }>;
}

interface HealthChannelView {
  id: string;
  kind: string;
  name?: string | null;
  enabled: boolean;
  status: string;
}

interface HealthDeviceView {
  id: string;
  name: string;
  status: string;
  last_seen_at?: string | null;
  capabilities?: string[];
}

interface HealthStatusResult {
  channels: HealthChannelView[];
  devices: { total: number; online: number; offline: number; devices: HealthDeviceView[] };
}

function tierLabel(tier: string): string {
  if (tier === "semantic") return "语义记忆";
  if (tier === "episodic") return "情节记忆";
  if (tier === "core") return "核心记忆";
  return tier || "记忆";
}

function scopeLabel(scope: string): string {
  if (scope === "user") return "用户";
  if (scope === "workspace") return "工作区";
  if (scope === "project") return "项目";
  if (scope === "session") return "会话";
  return scope || "未标注";
}

function kindLabel(kind: string): string {
  if (kind === "fact") return "事实";
  if (kind === "preference") return "偏好";
  if (kind === "decision") return "决策";
  if (kind === "constraint") return "约束";
  if (kind === "summary") return "摘要";
  if (kind === "skill") return "技能";
  return kind || "未分类";
}

function sourceLabel(source: string): string {
  if (source === "user") return "用户";
  if (source === "native") return "系统";
  if (source === "import") return "导入";
  return source || "未知来源";
}

function memoryStateLabel(state: string): string {
  if (state === "candidate") return "候选";
  if (state === "active") return "生效";
  if (state === "archived") return "已归档";
  if (state === "superseded") return "已替代";
  if (state === "deleted") return "已删除";
  return state || "未知";
}

function confidencePct(value: number): number {
  if (!Number.isFinite(value)) return 0;
  const ratio = value > 1 ? value / 100 : value;
  return Math.max(0, Math.min(100, Math.round(ratio * 100)));
}

function memoryIcon(memory: MemoryRecord): IconName {
  if (memory.kind === "preference") return "sparkles";
  if (memory.kind === "decision") return "flag";
  if (memory.kind === "constraint") return "shield";
  if (memory.kind === "skill") return "zap";
  return "brain";
}

function Note(props: { text: string }) {
  return (
    <View
      style={{
        flexDirection: "row",
        alignItems: "center",
        gap: 7,
        paddingHorizontal: 10,
        paddingVertical: 8,
        borderRadius: 8,
        backgroundColor: palette.surface2,
      }}
    >
      <Icon name="info" size={11} color={palette.text3} />
      <T style={{ flex: 1, fontSize: fontSize.caption, color: palette.text3 }}>{props.text}</T>
    </View>
  );
}

const sourceChannels: Array<{ kind: string; label: string; icon: IconName }> = [
  { kind: "feishu", label: "飞书", icon: "message-square" },
  { kind: "email", label: "邮件", icon: "mail" },
  { kind: "cli", label: "CLI", icon: "terminal" },
  { kind: "github", label: "GitHub", icon: "git-pull-request" },
];

export function DesktopMemoryScreen(props: {
  rpc: RpcClient;
  onAuthRequired: () => void;
}) {
  const loading = signal(true);
  const loaded = signal(false);
  const error = signal<string | null>(null);
  const notice = signal<string | null>(null);
  const actionError = signal<string | null>(null);
  const memories = signal<MemoryRecord[]>([]);
  const episodes = signal<MemoryEpisodesResult["episodes"]>([]);
  const contextPacks = signal<ContextPackListResult["context_packs"]>([]);
  const health = signal<HealthStatusResult | null>(null);
  const selected = signal<string | null>(null);
  const versions = signal<MemoryVersionsResult["versions"]>([]);
  const conflicts = signal<MemoryConflictsResult["conflicts"]>([]);
  const detailLoading = signal(false);
  const deleteArmed = signal<string | null>(null);
  const busy = signal(false);
  const formOpen = signal(false);
  const formTitle = signal("");
  const formContent = signal("");
  const formError = signal<string | null>(null);
  const formSaving = signal(false);
  let inFlight = false;

  async function load() {
    if (inFlight) return;
    inFlight = true;
    if (!loaded()) loading.set(true);
    try {
      const [memoryResult, episodeResult, packResult, healthResult] = await Promise.all([
        props.rpc.call<MemoryListResult>("memory.list", { limit: 200 }),
        props.rpc.call<MemoryEpisodesResult>("memory.episodes", { limit: 50 }).catch(() => null),
        props.rpc.call<ContextPackListResult>("context_pack.list", {}).catch(() => null),
        props.rpc.call<HealthStatusResult>("health.status", {}).catch(() => null),
      ]);
      const list = (memoryResult.memories ?? []).filter((item) => item.state !== "deleted");
      memories.set(list);
      episodes.set(episodeResult?.episodes ?? []);
      contextPacks.set(packResult?.context_packs ?? []);
      health.set(healthResult);
      if (!selected() && list.length) selected.set(list[0].id);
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

  usePolling(load, 30_000);

  // Versions and conflicts are per-memory reads; reload when the selection moves.
  effect(() => {
    const current = memories().find((item) => item.id === selected()) ?? null;
    if (!current) {
      versions.set([]);
      conflicts.set([]);
      return;
    }
    let cancelled = false;
    detailLoading.set(true);
    Promise.all([
      props.rpc.call<MemoryVersionsResult>("memory.versions", {
        memory_id: current.id,
        limit: 20,
      }),
      props.rpc.call<MemoryConflictsResult>("memory.conflicts", { memory_id: current.id }),
    ])
      .then(([versionResult, conflictResult]) => {
        if (cancelled) return;
        versions.set(versionResult.versions ?? []);
        conflicts.set(conflictResult.conflicts ?? []);
      })
      .catch((caught: unknown) => {
        if (caught instanceof RpcError && caught.authRequired) props.onAuthRequired();
      })
      .finally(() => {
        if (!cancelled) detailLoading.set(false);
      });
    return () => {
      cancelled = true;
    };
  });

  const semanticRows = () =>
    memories()
      .filter((item) => item.tier === "semantic" && (item.state === "active" || item.state === "candidate"))
      .sort((left, right) => {
        if (Boolean(left.pinned) !== Boolean(right.pinned)) return left.pinned ? -1 : 1;
        return confidencePct(right.confidence) - confidencePct(left.confidence);
      });
  const workspaceMemory = () =>
    memories().find((item) => item.pinned) ??
    memories().find((item) => item.scope === "workspace") ??
    null;
  const selectedMemory = () => memories().find((item) => item.id === selected()) ?? null;
  const selectedVersionCount = () => (selectedMemory() ? versions().length : 0);
  const selectedConflictCount = () => (selectedMemory() ? conflicts().length : 0);

  async function createMemory() {
    const title = formTitle().trim();
    const content = formContent().trim();
    if (!title || !content) {
      formError.set("请填写标题和记忆内容。");
      return;
    }
    if (formSaving()) return;
    formSaving.set(true);
    formError.set(null);
    try {
      await props.rpc.call("memory.create", { title, content });
      formTitle.set("");
      formContent.set("");
      formOpen.set(false);
      notice.set("记忆已创建。");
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

  async function removeMemory(memory: MemoryRecord) {
    if (deleteArmed() !== memory.id) {
      deleteArmed.set(memory.id);
      return;
    }
    busy.set(true);
    actionError.set(null);
    try {
      await props.rpc.call("memory.delete", { memory_id: memory.id });
      deleteArmed.set(null);
      await load();
    } catch (caught) {
      if (caught instanceof RpcError && caught.authRequired) {
        props.onAuthRequired();
        return;
      }
      actionError.set(caught instanceof Error ? caught.message : String(caught));
    } finally {
      busy.set(false);
    }
  }

  const showInspector = () => windowSize().width >= 1240;

  return (
    <View style={{ flex: 1, flexDirection: "row", minHeight: 0 }}>
      <View style={{ flex: 1, minWidth: 0, paddingHorizontal: 26, paddingVertical: 24, gap: 12 }}>
        <View style={{ flexDirection: "row", alignItems: "flex-start", justifyContent: "space-between" }}>
          <View style={{ gap: 5 }}>
            <Mono style={{ fontSize: 10.5, letterSpacing: 1.4, color: palette.text3 }}>
              MEMORY · 08
            </Mono>
            <T
              style={{
                fontFamily: displayFamily,
                fontSize: 27,
                lineHeight: 32,
                fontWeight: 600,
              }}
            >
              记忆
            </T>
            <T style={{ fontSize: 13, color: palette.text2 }}>
              四层记忆，来源可追溯；被删除的记忆不再参与召回，但保留在版本历史里。
            </T>
          </View>
          <View style={{ flexDirection: "row", alignItems: "center", gap: 8, paddingTop: 24 }}>
            <Button
              label="导出 memory"
              kind="secondary"
              size="md"
              icon="download"
              onPress={() => notice.set("导出需要目标路径，当前界面未提供路径选择。")}
            />
            <Button
              label="新增偏好"
              kind="secondary"
              size="md"
              icon="plus"
              onPress={() => {
                formError.set(null);
                formOpen.set(true);
              }}
            />
          </View>
        </View>

        {formOpen() ? (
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
            <T style={{ fontSize: 13, fontWeight: 600 }}>新增记忆</T>
            <Input
              value={formTitle()}
              onChange={(event) => formTitle.set(event.value)}
              placeholder="标题，例如：部署目标"
              accessibilityLabel="记忆标题"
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
              value={formContent()}
              onChange={(event) => formContent.set(event.value)}
              placeholder="内容，例如：预发布检查统一使用 staging 集群。"
              accessibilityLabel="记忆内容"
              style={{
                height: 58,
                backgroundColor: palette.bg,
                borderWidth: 1,
                borderColor: palette.line,
                borderRadius: 7,
                color: palette.text,
                fontSize: 12,
                paddingHorizontal: 9,
                paddingVertical: 8,
                placeholderColor: palette.text3,
                caretColor: palette.accent,
              }}
            />
            {formError() ? <ErrorBanner message={formError()!} /> : null}
            <View style={{ flexDirection: "row", justifyContent: "flex-end", gap: 8 }}>
              <Button
                label="取消"
                kind="secondary"
                size="sm"
                onPress={() => formOpen.set(false)}
              />
              <Button
                label="保存记忆"
                kind="primary"
                size="sm"
                disabled={formSaving()}
                onPress={() => void createMemory()}
              />
            </View>
          </View>
        ) : null}

        <View style={{ flexDirection: "row", gap: 8 }}>
          <View
            style={{
              flex: 1,
              minWidth: 0,
              height: 60,
              borderRadius: 10,
              borderWidth: 1,
              borderColor: palette.line,
              backgroundColor: palette.surface,
              paddingHorizontal: 13,
              paddingVertical: 11,
              gap: 2,
              justifyContent: "center",
            }}
          >
            <T style={{ fontSize: 19, fontWeight: 600 }}>{formatCount(memories().length)}</T>
            <T style={{ fontSize: fontSize.caption, color: palette.text3 }}>工作区记忆</T>
          </View>
          <View
            style={{
              flex: 1,
              minWidth: 0,
              height: 60,
              borderRadius: 10,
              borderWidth: 1,
              borderColor: palette.line,
              backgroundColor: palette.surface,
              paddingHorizontal: 13,
              paddingVertical: 11,
              gap: 2,
              justifyContent: "center",
            }}
          >
            <T style={{ fontSize: 19, fontWeight: 600 }}>
              {formatCount(memories().filter((item) => item.tier === "semantic").length)}
            </T>
            <T style={{ fontSize: fontSize.caption, color: palette.text3 }}>语义记忆 · 可编辑</T>
          </View>
          <View
            style={{
              flex: 1,
              minWidth: 0,
              height: 60,
              borderRadius: 10,
              borderWidth: 1,
              borderColor: palette.line,
              backgroundColor: palette.surface,
              paddingHorizontal: 13,
              paddingVertical: 11,
              gap: 2,
              justifyContent: "center",
            }}
          >
            <T style={{ fontSize: 19, fontWeight: 600 }}>{formatCount(episodes().length)}</T>
            <T style={{ fontSize: fontSize.caption, color: palette.text3 }}>情节记忆 · 可检索</T>
          </View>
          <View
            style={{
              flex: 1,
              minWidth: 0,
              height: 60,
              borderRadius: 10,
              borderWidth: 1,
              borderColor: palette.line,
              backgroundColor: palette.surface,
              paddingHorizontal: 13,
              paddingVertical: 11,
              gap: 2,
              justifyContent: "center",
            }}
          >
            <T style={{ fontSize: 19, fontWeight: 600 }}>{formatCount(contextPacks().length)}</T>
            <T style={{ fontSize: fontSize.caption, color: palette.text3 }}>上下文包</T>
          </View>
        </View>

        {loading() && !loaded() ? <LoadingState /> : null}
        {error() ? <ErrorBanner message={error()!} onRetry={() => void load()} /> : null}
        {actionError() ? <ErrorBanner message={actionError()!} /> : null}
        {notice() ? <Note text={notice()!} /> : null}

        <Scroll style={{ flex: 1 }}>
          <View style={{ gap: 12, paddingBottom: 16 }}>
            {workspaceMemory() ? (
              <View
                style={{
                  borderRadius: 11,
                  borderWidth: 1,
                  borderColor: palette.line,
                  backgroundColor: palette.surface,
                  paddingHorizontal: 15,
                  paddingVertical: 13,
                  gap: 8,
                }}
              >
                <View style={{ flexDirection: "row", alignItems: "center", gap: 8 }}>
                  <Icon name="user-round" size={14} color={palette.accent} />
                  <T style={{ fontSize: fontSize.subtitle, fontWeight: 600 }}>工作区记忆</T>
                  <Badge
                    label={workspaceMemory()!.pinned ? "永久 · 优先级最高" : `${scopeLabel(workspaceMemory()!.scope)} · 常驻`}
                    background={palette.surface3}
                    color={palette.text2}
                    style={{ borderRadius: 4 }}
                  />
                  <View style={{ flex: 1 }} />
                  <Pressable
                    label="编辑工作区记忆"
                    onPress={() => notice.set("本页暂未提供编辑表单；删除与选择可用。")}
                    style={{ minHeight: 0, minWidth: 0, paddingHorizontal: 4 }}
                  >
                    <T style={{ fontSize: fontSize.caption, color: palette.text3 }}>编辑</T>
                  </Pressable>
                </View>
                <View style={{ gap: 7 }}>
                  <View style={{ flexDirection: "row", alignItems: "flex-start", gap: 10 }}>
                    <T style={{ width: 96, fontSize: fontSize.caption, color: palette.text3 }}>记忆标题</T>
                    <T style={{ flex: 1, fontSize: fontSize.body, numberOfLines: 1 }}>
                      {workspaceMemory()!.title}
                    </T>
                  </View>
                  <View style={{ flexDirection: "row", alignItems: "flex-start", gap: 10 }}>
                    <T style={{ width: 96, fontSize: fontSize.caption, color: palette.text3 }}>内容</T>
                    <T style={{ flex: 1, fontSize: fontSize.body, numberOfLines: 2 }}>
                      {workspaceMemory()!.content}
                    </T>
                  </View>
                  <View style={{ flexDirection: "row", alignItems: "flex-start", gap: 10 }}>
                    <T style={{ width: 96, fontSize: fontSize.caption, color: palette.text3 }}>来源</T>
                    <T style={{ flex: 1, fontSize: fontSize.body, color: palette.text2, numberOfLines: 1 }}>
                      {`${sourceLabel(workspaceMemory()!.source)} · ${kindLabel(workspaceMemory()!.kind)} · ${memoryStateLabel(workspaceMemory()!.state)}`}
                    </T>
                  </View>
                </View>
              </View>
            ) : null}

            <View style={{ gap: 7 }}>
              <SectionHeader
                label="语义记忆"
                count={semanticRows().length}
                right={
                  <T style={{ fontSize: fontSize.caption, color: palette.text3 }}>按置信度 · 最近引用</T>
                }
              />
              {semanticRows().length ? (
                semanticRows().map((memory) => {
                  const active = selected() === memory.id;
                  const percent = confidencePct(memory.confidence);
                  return (
                    <Pressable
                      label={`选择记忆 ${memory.title}`}
                      onPress={() => {
                        selected.set(memory.id);
                        deleteArmed.set(null);
                      }}
                      style={{
                        minHeight: 0,
                        minWidth: 0,
                        height: 46,
                        flexDirection: "row",
                        alignItems: "center",
                        gap: 10,
                        paddingHorizontal: 11,
                        paddingVertical: 9,
                        borderRadius: 9,
                        borderWidth: 1,
                        borderColor: active ? "#4A3A1A" : palette.line,
                        backgroundColor: active ? palette.surface2 : palette.surface,
                      }}
                      hoverStyle={{ backgroundColor: palette.surface2 }}
                    >
                      <View
                        style={{
                          width: 26,
                          height: 26,
                          borderRadius: 6,
                          alignItems: "center",
                          justifyContent: "center",
                          backgroundColor: active ? palette.accentSoft : palette.surface3,
                        }}
                      >
                        <Icon
                          name={memoryIcon(memory)}
                          size={13}
                          color={active ? palette.accent : palette.text2}
                        />
                      </View>
                      <View style={{ flex: 1, minWidth: 0, gap: 1 }}>
                        <T style={{ fontSize: fontSize.body, fontWeight: 500, numberOfLines: 1 }}>
                          {memory.title}
                        </T>
                        <T
                          style={{ fontSize: fontSize.micro, color: palette.text3, numberOfLines: 1 }}
                        >
                          {`${sourceLabel(memory.source)}${memory.source_ref ? ` · ${memory.source_ref}` : ""} · ${formatAgo(memory.updated_at ?? memory.created_at)} · ${memoryStateLabel(memory.state)}`}
                        </T>
                      </View>
                      <View style={{ alignItems: "flex-end", gap: 2 }}>
                        <View style={{ flexDirection: "row", alignItems: "center", gap: 4 }}>
                          <T style={{ fontSize: fontSize.micro, color: palette.text3 }}>置信</T>
                          <Mono style={{ fontSize: 9, color: palette.accent }}>{`${percent}%`}</Mono>
                        </View>
                        <ProgressBar value={percent} max={100} height={3} style={{ width: 56 }} />
                      </View>
                      <IconButton
                        icon="trash-2"
                        label="删除记忆"
                        size={12}
                        color={palette.text3}
                        style={{ width: 26, height: 26, minWidth: 26, minHeight: 26 }}
                        onPress={() => {
                          selected.set(memory.id);
                          void removeMemory(memory);
                        }}
                      />
                    </Pressable>
                  );
                })
              ) : (
                <EmptyState
                  icon="brain"
                  title="还没有语义记忆"
                  detail="任务中确认的事实、偏好和决策会沉淀为语义记忆。"
                  compact
                />
              )}
            </View>

            <View style={{ flexDirection: "row", alignItems: "center", gap: 6 }}>
              <Icon name="info" size={11} color={palette.text3} />
              <T style={{ fontSize: fontSize.caption, color: palette.text3 }}>
                删除后立即停止召回；已引起的引用仍保留在历史回执中。记忆默认永不上传云端。
              </T>
            </View>
          </View>
        </Scroll>
      </View>

      {showInspector() ? (
        <View
          style={{
            width: 324,
            flexShrink: 0,
            borderLeftWidth: 1,
            borderLeftColor: palette.line,
            backgroundColor: palette.surface,
            paddingHorizontal: 18,
            paddingVertical: 20,
            gap: 14,
          }}
        >
          <T style={{ fontSize: fontSize.body, fontWeight: 600, color: palette.text2, letterSpacing: 0.6 }}>
            记忆来源与信道
          </T>

          <Scroll style={{ flex: 1 }}>
            <View style={{ gap: 14 }}>
              {selectedMemory() ? (
                <View
                  style={{
                    borderRadius: 11,
                    borderWidth: 1,
                    borderColor: palette.line,
                    backgroundColor: palette.surface2,
                    padding: 15,
                    gap: 10,
                  }}
                >
                  <View style={{ flexDirection: "row", alignItems: "center", justifyContent: "space-between" }}>
                    <Mono style={{ fontSize: 9, color: palette.text3, letterSpacing: 0.8 }}>
                      SELECTED MEMORY
                    </Mono>
                    <Badge
                      label={`${confidencePct(selectedMemory()!.confidence)}%`}
                      color={palette.accent}
                      background={palette.accentSoft}
                      mono
                    />
                  </View>
                  <T style={{ fontSize: 14, fontWeight: 600, numberOfLines: 2 }}>
                    {selectedMemory()!.title}
                  </T>
                  <T style={{ fontSize: fontSize.meta, color: palette.text2, numberOfLines: 3 }}>
                    {selectedMemory()!.content}
                  </T>
                  <View style={{ gap: 5 }}>
                    <View style={{ flexDirection: "row", alignItems: "flex-start", gap: 8 }}>
                      <T style={{ width: 92, fontSize: fontSize.caption, color: palette.text3 }}>来源</T>
                      <T style={{ flex: 1, fontSize: fontSize.caption, numberOfLines: 2 }}>
                        {`${sourceLabel(selectedMemory()!.source)}${selectedMemory()!.source_ref ? ` · ${selectedMemory()!.source_ref}` : ""}`}
                      </T>
                    </View>
                    <View style={{ flexDirection: "row", alignItems: "flex-start", gap: 8 }}>
                      <T style={{ width: 92, fontSize: fontSize.caption, color: palette.text3 }}>首次记录</T>
                      <Mono style={{ flex: 1, fontSize: fontSize.caption, color: palette.text }}>
                        {formatDatePart(selectedMemory()!.created_at)}
                      </Mono>
                    </View>
                    <View style={{ flexDirection: "row", alignItems: "flex-start", gap: 8 }}>
                      <T style={{ width: 92, fontSize: fontSize.caption, color: palette.text3 }}>最近引用</T>
                      <T style={{ flex: 1, fontSize: fontSize.caption, color: palette.text3 }}>
                        未记录
                      </T>
                    </View>
                    <View style={{ flexDirection: "row", alignItems: "flex-start", gap: 8 }}>
                      <T style={{ width: 92, fontSize: fontSize.caption, color: palette.text3 }}>最近更新</T>
                      <T style={{ flex: 1, fontSize: fontSize.caption, color: palette.text }}>
                        {formatAgo(selectedMemory()!.updated_at ?? selectedMemory()!.created_at)}
                      </T>
                    </View>
                    <View style={{ flexDirection: "row", alignItems: "flex-start", gap: 8 }}>
                      <T style={{ width: 92, fontSize: fontSize.caption, color: palette.text3 }}>作用范围</T>
                      <T style={{ flex: 1, fontSize: fontSize.caption, color: palette.text }}>
                        {`${scopeLabel(selectedMemory()!.scope)}${selectedMemory()!.scope_id ? ` · ${selectedMemory()!.scope_id}` : ""}`}
                      </T>
                    </View>
                    <View style={{ flexDirection: "row", alignItems: "flex-start", gap: 8 }}>
                      <T style={{ width: 92, fontSize: fontSize.caption, color: palette.text3 }}>版本 / 冲突</T>
                      <Mono style={{ flex: 1, fontSize: fontSize.caption, color: palette.text }}>
                        {detailLoading()
                          ? "加载中…"
                          : `${selectedVersionCount()} 版 · ${selectedConflictCount()} 冲突`}
                      </Mono>
                    </View>
                  </View>
                  <View style={{ flexDirection: "row", gap: 8 }}>
                    <Button
                      label="编辑"
                      kind="secondary"
                      size="sm"
                      onPress={() => notice.set("本页暂未提供编辑表单；删除与选择可用。")}
                      style={{ flex: 1 }}
                    />
                    <Button
                      label={deleteArmed() === selectedMemory()!.id ? "确认删除" : "删除"}
                      kind="danger"
                      size="sm"
                      disabled={busy()}
                      onPress={() => void removeMemory(selectedMemory()!)}
                      style={{ flex: 1 }}
                    />
                  </View>
                </View>
              ) : (
                <EmptyState icon="brain" title="选择一条记忆" detail="左侧列表中的记忆会显示来源与版本。" compact />
              )}

              <View style={{ gap: 7 }}>
                <View style={{ flexDirection: "row", alignItems: "center", justifyContent: "space-between" }}>
                  <T style={{ fontSize: fontSize.body, fontWeight: 600, color: palette.text3, letterSpacing: 0.6 }}>
                    信道
                  </T>
                  <T style={{ fontSize: fontSize.caption, color: palette.text3 }}>管理</T>
                </View>
                {sourceChannels.map((source) => {
                  const channel = (health()?.channels ?? []).find((item) => item.kind === source.kind);
                  const connected = Boolean(channel?.enabled);
                  return (
                    <View
                      style={{ flexDirection: "row", alignItems: "center", gap: 9, paddingVertical: 5 }}
                    >
                      <Icon name={source.icon} size={12} color={connected ? palette.text2 : palette.text3} />
                      <View style={{ flex: 1, minWidth: 0 }}>
                        <T style={{ fontSize: fontSize.body, color: connected ? palette.text : palette.text2 }}>
                          {source.label}
                        </T>
                        <T style={{ fontSize: fontSize.micro, color: palette.text3, numberOfLines: 1 }}>
                          {channel
                            ? `${connected ? "已连接" : "已停用"}${channel.name ? ` · ${channel.name}` : ""}`
                            : "未连接 · 无配置"}
                        </T>
                      </View>
                      <StatusDot color={connected ? palette.green : palette.text3} />
                    </View>
                  );
                })}
              </View>

              <View style={{ gap: 7 }}>
                <View style={{ flexDirection: "row", alignItems: "center", justifyContent: "space-between" }}>
                  <T style={{ fontSize: fontSize.body, fontWeight: 600, color: palette.text3, letterSpacing: 0.6 }}>
                    设备
                  </T>
                  <T style={{ fontSize: fontSize.caption, color: palette.text3 }}>按能力路由</T>
                </View>
                {(health()?.devices.devices ?? []).slice(0, 3).map((device) => (
                  <View
                    style={{ flexDirection: "row", alignItems: "center", gap: 9, paddingVertical: 5 }}
                  >
                    <Icon name="monitor" size={12} color={palette.text3} />
                    <View style={{ flex: 1, minWidth: 0 }}>
                      <T style={{ fontSize: fontSize.body, numberOfLines: 1 }}>
                        {device.name}
                      </T>
                      <T style={{ fontSize: fontSize.micro, color: palette.text3, numberOfLines: 1 }}>
                        {`${(device.capabilities ?? []).slice(0, 3).join(" / ") || "本地设备"} · ${device.status === "online" ? "在线" : "离线"}`}
                      </T>
                    </View>
                    <T
                      style={{
                        fontSize: fontSize.micro,
                        color: device.status === "online" ? palette.green : palette.text3,
                      }}
                    >
                      {device.status === "online" ? "在线" : "离线"}
                    </T>
                  </View>
                ))}
                {!(health()?.devices.devices ?? []).length ? (
                  <T style={{ fontSize: fontSize.caption, color: palette.text3 }}>暂无设备数据。</T>
                ) : null}
              </View>
            </View>
          </Scroll>

          <View style={{ flexDirection: "row", alignItems: "center", gap: 6 }}>
            <Icon name="shield-check" size={11} color={palette.green} />
            <T style={{ flex: 1, fontSize: fontSize.micro, color: palette.text3 }}>
              本地优先：记忆默认不上传云端，删除后停止召回。
            </T>
          </View>
        </View>
      ) : null}
    </View>
  );
}
