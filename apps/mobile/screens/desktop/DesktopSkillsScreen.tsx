// 29 · 桌面 · 技能与 MCP — installed skills from `skills.*`, per-skill task
// usage from task.list and the draft lifecycle. MCP is shown as an explicit
// API gap because the daemon exposes no mcp.* methods.

import { Scroll, View, signal, windowSize } from "nsh";
import { Icon, type IconName } from "../../components/icons";
import {
  Badge,
  Button,
  Chip,
  EmptyState,
  ErrorBanner,
  Fact,
  IconButton,
  LoadingState,
  Pressable,
  SectionHeader,
  T,
  Toggle,
} from "../../components/design";
import { RpcClient, RpcError } from "../../lib/rpc";
import { usePolling } from "../../lib/poll";
import { formatAgo, shortId } from "../../lib/labels";
import { fontSize, palette } from "../../theme";

interface SkillStep {
  tool: string;
  risk?: string | null;
  approved?: boolean | null;
  summary?: string;
}

interface SkillPermissions {
  tools?: string[];
  max_risk?: string | null;
  requires_approval?: boolean;
}

interface SkillRecord {
  id: string;
  skill_key: string;
  name: string;
  description?: string | null;
  version: number;
  state: string;
  steps?: SkillStep[];
  permissions?: SkillPermissions;
  source_task_id?: string | null;
  created_by?: string;
  created_at?: string;
  updated_at?: string;
}

interface SkillListResult {
  skills: SkillRecord[];
}

interface TaskItem {
  id: string;
  skill_id?: string | null;
}

interface TaskListResult {
  tasks: TaskItem[];
}

const DEMO_FEEDBACK = ["赞", "踩", "纠正", "记住", "别再"];

function skillStateLabel(state: string): string {
  if (state === "active") return "已启用";
  if (state === "draft") return "草稿";
  if (state === "archived") return "已归档";
  return state || "未知";
}

function skillStateColor(state: string): string {
  if (state === "active") return palette.green;
  if (state === "draft") return palette.accent;
  return palette.text3;
}

function toolsOf(skill: SkillRecord): string[] {
  return skill.permissions?.tools ?? [];
}

function sourceLabel(skill: SkillRecord): string {
  if (skill.created_by === "extractor") return "任务提取";
  return skill.created_by || "本地";
}

function skillIcon(skill: SkillRecord): IconName {
  const tools = toolsOf(skill).join(" ").toLowerCase();
  if (tools.includes("browser") || tools.includes("web")) return "globe";
  if (tools.includes("message") || tools.includes("feishu")) return "message-square";
  if (tools.includes("search")) return "search";
  if (tools.includes("fs.") || tools.includes("doc") || tools.includes("file")) {
    return "file-text";
  }
  return "sparkles";
}

function riskText(skill: SkillRecord): string {
  const value = skill.permissions?.max_risk;
  return value ? String(value) : "未声明";
}

function NoteLine(props: { text: string; icon?: IconName }) {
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
      <Icon name={props.icon ?? "info"} size={11} color={palette.text3} />
      <T style={{ flex: 1, fontSize: fontSize.caption, color: palette.text3 }}>
        {props.text}
      </T>
    </View>
  );
}

function SkillRow(props: {
  skill: SkillRecord;
  usage: number;
  selected: boolean;
  busy: boolean;
  onSelect: () => void;
  onToggle: () => void;
  last: boolean;
}) {
  const stateColor = skillStateColor(props.skill.state);
  return (
    <View
      style={{
        height: 46,
        flexDirection: "row",
        alignItems: "center",
        gap: 10,
        paddingHorizontal: 12,
        borderBottomWidth: props.last ? 0 : 1,
        borderBottomColor: palette.line,
        backgroundColor: props.selected ? palette.surface2 : palette.surface,
        opacity: props.busy ? 0.6 : 1,
      }}
    >
      <Pressable
        label={`查看技能 ${props.skill.name}`}
        onPress={props.onSelect}
        style={{
          flex: 1,
          minWidth: 0,
          minHeight: 0,
          flexDirection: "row",
          alignItems: "center",
          gap: 10,
        }}
        hoverStyle={{ opacity: 0.86 }}
      >
        <View
          style={{
            width: 28,
            height: 28,
            borderRadius: 7,
            backgroundColor: palette.surface3,
            alignItems: "center",
            justifyContent: "center",
          }}
        >
          <Icon name={skillIcon(props.skill)} size={14} color={palette.text2} />
        </View>
        <View style={{ flex: 1, minWidth: 0, gap: 1 }}>
          <View style={{ flexDirection: "row", alignItems: "center", gap: 6 }}>
            <T numberOfLines={1} style={{ fontSize: 10, fontWeight: 500 }}>
              {props.skill.name}
            </T>
            <View
              style={{
                width: 5,
                height: 5,
                borderRadius: 3,
                backgroundColor: stateColor,
              }}
            />
          </View>
          <T numberOfLines={1} style={{ fontSize: 7.5, color: palette.text3 }}>
            {`v${props.skill.version} · ${sourceLabel(props.skill)} · ${toolsOf(props.skill).join(" / ") || "无工具"}`}
          </T>
        </View>
      </Pressable>
      <T
        numberOfLines={1}
        style={{
          width: 76,
          fontSize: 8,
          color: palette.text3,
          textAlign: "right",
        }}
      >
        {`${props.usage} 个任务使用`}
      </T>
      <View style={{ width: 36, alignItems: "center" }}>
        <Toggle
          value={props.skill.state === "active"}
          label={`切换技能 ${props.skill.name}`}
          onChange={() => props.onToggle()}
        />
      </View>
      <Pressable
        label={`配置技能 ${props.skill.name}`}
        onPress={props.onSelect}
        style={{ minHeight: 0, minWidth: 0, paddingHorizontal: 4 }}
      >
        <T style={{ fontSize: 8.5, color: palette.text3 }}>配置</T>
      </Pressable>
    </View>
  );
}

function SkillDetail(props: { skill: SkillRecord; usage: number }) {
  const skill = props.skill;
  const tools = toolsOf(skill);
  const steps = skill.steps ?? [];
  const requiresApproval = skill.permissions?.requires_approval === true;
  return (
    <View style={{ width: "100%", gap: 8 }}>
      <View
        style={{
          borderRadius: 10,
          borderWidth: 1,
          borderColor: palette.line,
          backgroundColor: palette.surface2,
          padding: 12,
          gap: 8,
        }}
      >
        <T numberOfLines={1} style={{ fontSize: 14, fontWeight: 600 }}>{skill.name}</T>
        <T numberOfLines={1} style={{ fontSize: 8, color: palette.text3 }}>
          {`v${skill.version} · ${sourceLabel(skill)} · ${props.usage} 个任务使用`}
        </T>
        <Fact
          label="权限"
          value={`${riskText(skill)} · ${requiresApproval ? "需审批" : "按策略执行"}`}
        />
        <Fact label="工具" value={tools.join(" / ") || "无工具白名单"} mono />
        <Fact label="审批" value={requiresApproval ? "执行前需审批" : "由策略决定"} />
        <Fact
          label="来源"
          value={skill.source_task_id ? `任务 ${shortId(skill.source_task_id)}` : sourceLabel(skill)}
        />
        <Fact label="更新" value={`v${skill.version} · ${formatAgo(skill.updated_at)}`} />
      </View>

      <View
        style={{
          borderRadius: 10,
          borderWidth: 1,
          borderColor: palette.line,
          backgroundColor: palette.surface2,
          padding: 12,
          gap: 7,
        }}
      >
        <T style={{ fontSize: 9.5, fontWeight: 600, color: palette.text2 }}>权限与边界</T>
        <View style={{ flexDirection: "row", alignItems: "center", gap: 6 }}>
          <Icon name="circle-check" size={10} color={palette.green} />
          <T style={{ flex: 1, fontSize: 8.5, color: palette.text2 }}>
            {`${tools.length} 个工具白名单`}
          </T>
        </View>
        <View style={{ flexDirection: "row", alignItems: "center", gap: 6 }}>
          <Icon name="circle-check" size={10} color={palette.green} />
          <T style={{ flex: 1, fontSize: 8.5, color: palette.text2 }}>
            {`风险上限 ${riskText(skill)}`}
          </T>
        </View>
        <View style={{ flexDirection: "row", alignItems: "center", gap: 6 }}>
          <Icon name="circle-check" size={10} color={palette.green} />
          <T style={{ flex: 1, fontSize: 8.5, color: palette.text2 }}>
            {`${steps.length} 个轨迹步骤`}
          </T>
        </View>
        <View style={{ flexDirection: "row", alignItems: "center", gap: 6 }}>
          <Icon
            name="circle-check"
            size={10}
            color={requiresApproval ? palette.accent : palette.green}
          />
          <T style={{ flex: 1, fontSize: 8.5, color: palette.text2 }}>
            {requiresApproval ? "敏感步骤需审批" : "敏感步骤仍按策略审批"}
          </T>
        </View>
        <T style={{ fontSize: 7.5, color: palette.text3 }}>
          技能只复用轨迹与提示，不预先批准任何工具调用。
        </T>
      </View>
    </View>
  );
}

export function DesktopSkillsScreen(props: {
  rpc: RpcClient;
  onBack: () => void;
  onAuthRequired: () => void;
}) {
  const loading = signal(true);
  const loaded = signal(false);
  const error = signal<string | null>(null);
  const actionError = signal<string | null>(null);
  const notice = signal<string | null>(null);
  const skills = signal<SkillRecord[]>([]);
  const tasks = signal<TaskItem[]>([]);
  const usageAvailable = signal(true);
  const selectedSkillId = signal<string | null>(null);
  const busyId = signal<string | null>(null);
  const uninstallArmed = signal(false);
  const demoFeedback = signal<string[]>([]);
  let inFlight = false;

  async function load() {
    if (inFlight) return;
    inFlight = true;
    if (!loaded()) loading.set(true);
    try {
      const [skillResult, taskResult] = await Promise.all([
        props.rpc.call<SkillListResult>("skills.list", { limit: 100 }),
        props.rpc.call<TaskListResult>("task.list", { limit: 200 }).catch(() => null),
      ]);
      const list = skillResult.skills ?? [];
      skills.set(list);
      tasks.set(taskResult?.tasks ?? []);
      usageAvailable.set(taskResult !== null);
      const current = selectedSkillId();
      if (!current || !list.some((skill) => skill.id === current)) {
        const preferred = list.find((skill) => skill.state === "active") ?? list[0] ?? null;
        selectedSkillId.set(preferred?.id ?? null);
        uninstallArmed.set(false);
      }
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

  function report(caught: unknown) {
    if (caught instanceof RpcError && caught.authRequired) {
      props.onAuthRequired();
      return;
    }
    if (caught instanceof RpcError && caught.localOnly) {
      actionError.set("该操作仅允许在本机桌面执行。");
      return;
    }
    actionError.set(caught instanceof Error ? caught.message : String(caught));
  }

  function selectSkill(skillId: string) {
    selectedSkillId.set(skillId);
    uninstallArmed.set(false);
    actionError.set(null);
  }

  const selectedSkill = () => skills().find((skill) => skill.id === selectedSkillId()) ?? null;
  const usageCount = (skillId: string) =>
    tasks().filter((task) => task.skill_id === skillId).length;

  async function toggleSkill(skill: SkillRecord) {
    if (busyId()) return;
    if (skill.state === "archived") {
      notice.set("已归档技能不能直接启用；请从技能市场安装或生成新版本。");
      return;
    }
    busyId.set(skill.id);
    actionError.set(null);
    try {
      const method = skill.state === "active" ? "skills.archive" : "skills.activate";
      await props.rpc.call(method, { skill_id: skill.id });
      notice.set(skill.state === "active" ? "技能已归档。" : "技能已启用。");
      await load();
    } catch (caught) {
      report(caught);
    } finally {
      busyId.set(null);
    }
  }

  async function uninstallSkill() {
    const skill = selectedSkill();
    if (!skill || skill.state === "archived" || busyId()) return;
    if (!uninstallArmed()) {
      uninstallArmed.set(true);
      notice.set("再次点击「确认卸载」归档该技能；归档后不会自动恢复。");
      return;
    }
    busyId.set(skill.id);
    actionError.set(null);
    try {
      await props.rpc.call("skills.archive", { skill_id: skill.id });
      uninstallArmed.set(false);
      notice.set("技能已卸载（归档）。");
      await load();
    } catch (caught) {
      report(caught);
    } finally {
      busyId.set(null);
    }
  }

  function checkUpdates() {
    const skill = selectedSkill();
    notice.set(
      skill
        ? `未提供技能更新检查 RPC；${skill.name} 当前为 v${skill.version}，可新建版本后重新审核。`
        : "未提供技能更新检查 RPC。",
    );
  }

  function installSkill() {
    notice.set("当前版本未提供 skills.install / 技能市场 API；安装技能暂不可用。");
  }

  function toggleDemoFeedback(label: string) {
    const current = demoFeedback();
    demoFeedback.set(
      current.includes(label) ? current.filter((item) => item !== label) : [...current, label],
    );
  }

  const showInspector = () => windowSize().width >= 1240;
  const detailCard = () =>
    selectedSkill() ? (
      <View style={{ width: "100%", maxWidth: 852, gap: 8 }}>
        <SectionHeader label="技能详情" />
        <SkillDetail skill={selectedSkill()!} usage={usageCount(selectedSkill()!.id)} />
      </View>
    ) : null;

  return (
    <View
      testID="desktop-skills-screen"
      style={{
        flex: 1,
        flexDirection: "row",
        minHeight: 0,
        backgroundColor: palette.bg,
      }}
    >
      <View
        style={{
          flex: 1,
          minWidth: 0,
          paddingHorizontal: 24,
          paddingVertical: 20,
          gap: 12,
        }}
      >
        <View style={{ flexDirection: "row", alignItems: "center", gap: 6 }}>
          <IconButton
            icon="arrow-left"
            label="返回设置"
            size={14}
            onPress={props.onBack}
          />
          <T style={{ fontSize: fontSize.micro, color: palette.text3 }}>设置 › 技能与 MCP</T>
        </View>

        <View style={{ flexDirection: "row", alignItems: "flex-end", gap: 10 }}>
          <View style={{ flex: 1, minWidth: 0, gap: 4 }}>
            <T role="header" style={{ fontSize: 25, fontWeight: 600, letterSpacing: -0.4 }}>
              技能与 MCP
            </T>
            <T numberOfLines={1} style={{ fontSize: 11, color: palette.text2 }}>
              可安装的能力包：指令 + 工具 + 资源；MCP 服务器按工具与权限接入。
            </T>
          </View>
          <Button
            label="安装技能"
            kind="primary"
            size="sm"
            icon="plus"
            onPress={installSkill}
          />
        </View>

        {error() ? <ErrorBanner message={error()!} onRetry={() => void load()} /> : null}
        {actionError() ? <ErrorBanner message={actionError()!} /> : null}
        {notice() ? <NoteLine text={notice()!} icon="info" /> : null}

        <Scroll style={{ flex: 1 }}>
          <View style={{ gap: 12, paddingBottom: 16 }}>
            {loading() && !loaded() ? <LoadingState label="正在读取技能…" /> : null}

            <View style={{ width: "100%", maxWidth: 852, gap: 8 }}>
              <SectionHeader
                label="已安装技能"
                count={skills().length}
                right={
                  <Pressable
                    label="打开技能市场"
                    onPress={() =>
                      notice.set("技能市场 API 尚未提供；当前只展示本机技能库。")
                    }
                    style={{ minHeight: 0, minWidth: 0, flexDirection: "row", alignItems: "center", gap: 4 }}
                  >
                    <T style={{ fontSize: 8, color: palette.text3 }}>技能市场</T>
                    <T style={{ fontSize: 8, color: palette.text3 }}>→</T>
                  </Pressable>
                }
              />
              {skills().length ? (
                <View
                  style={{
                    borderRadius: 9,
                    borderWidth: 1,
                    borderColor: palette.line,
                    backgroundColor: palette.surface,
                    overflow: "hidden",
                  }}
                >
                  {skills().map((skill, index) => (
                    <SkillRow
                      skill={skill}
                      usage={usageCount(skill.id)}
                      selected={selectedSkillId() === skill.id}
                      busy={busyId() === skill.id}
                      onSelect={() => selectSkill(skill.id)}
                      onToggle={() => void toggleSkill(skill)}
                      last={index === skills().length - 1}
                    />
                  ))}
                </View>
              ) : loaded() ? (
                <EmptyState
                  icon="sparkles"
                  title="还没有技能"
                  detail="可以从已完成任务提取技能；安装与市场 API 尚未提供。"
                  action={<Button label="查看 API 说明" kind="secondary" onPress={installSkill} />}
                />
              ) : null}
              <T numberOfLines={1} style={{ fontSize: 7, color: palette.text3 }}>
                {usageAvailable()
                  ? "使用次数按最近 200 个任务统计；启用即激活草稿，关闭即归档。"
                  : "任务用量暂不可用；启用即激活草稿，关闭即归档。"}
              </T>
            </View>

            <View style={{ width: "100%", maxWidth: 852, gap: 8 }}>
              <SectionHeader
                label="MCP 服务器"
                count={0}
                right={
                  <Pressable
                    label="添加 MCP 服务器"
                    onPress={() =>
                      notice.set("daemon 未提供 mcp.* RPC，无法添加或管理 MCP 服务器。")
                    }
                    style={{ minHeight: 0, minWidth: 0 }}
                  >
                    <T style={{ fontSize: 8, color: palette.text3 }}>添加服务器</T>
                  </Pressable>
                }
              />
              <View
                style={{
                  minHeight: 57,
                  borderRadius: 9,
                  borderWidth: 1,
                  borderColor: palette.line,
                  backgroundColor: palette.surface,
                  paddingHorizontal: 12,
                  paddingVertical: 10,
                  flexDirection: "row",
                  alignItems: "center",
                  gap: 10,
                }}
              >
                <View
                  style={{
                    width: 28,
                    height: 28,
                    borderRadius: 7,
                    backgroundColor: palette.surface3,
                    alignItems: "center",
                    justifyContent: "center",
                  }}
                >
                  <Icon name="network" size={14} color={palette.text3} />
                </View>
                <View style={{ flex: 1, minWidth: 0, gap: 2 }}>
                  <T style={{ fontSize: 10, fontWeight: 500 }}>尚未接入 MCP</T>
                  <T numberOfLines={1} style={{ fontSize: 7.5, color: palette.text3 }}>
                    daemon 未提供 mcp.* RPC；服务器列表、工具授权与作用域暂不可用。
                  </T>
                </View>
                <Badge label="API 未开放" color={palette.text3} background={palette.surface3} />
              </View>
            </View>

            <View
              style={{
                width: "100%",
                maxWidth: 852,
                borderRadius: 10,
                borderWidth: 1,
                borderColor: "#4A3A1A",
                backgroundColor: palette.accentSoft,
                paddingHorizontal: 12,
                paddingVertical: 11,
                flexDirection: "row",
                alignItems: "center",
                gap: 10,
              }}
            >
              <View
                style={{
                  width: 28,
                  height: 28,
                  borderRadius: 7,
                  backgroundColor: palette.surface2,
                  alignItems: "center",
                  justifyContent: "center",
                }}
              >
                <Icon name="sparkles" size={14} color={palette.accent} />
              </View>
              <View style={{ flex: 1, minWidth: 0, gap: 2 }}>
                <T style={{ fontSize: 10.5, fontWeight: 600 }}>从示范一次生成技能</T>
                <T numberOfLines={1} style={{ fontSize: 8, color: palette.text3 }}>
                  录制任务 → 参数化 → 权限与审批 → 审核保存
                </T>
              </View>
              <View style={{ flexDirection: "row", alignItems: "center", gap: 4 }}>
                {DEMO_FEEDBACK.map((label) => (
                  <Chip
                    label={label}
                    active={demoFeedback().includes(label)}
                    onPress={() => toggleDemoFeedback(label)}
                  />
                ))}
              </View>
              <Button
                label="开始录制"
                kind="secondary"
                size="sm"
                icon="mic"
                onPress={() =>
                  notice.set("录制流程尚未开放；当前可从已完成任务用 skills.extract 提取技能。")
                }
              />
            </View>

            {!showInspector() ? detailCard() : null}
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
            gap: 12,
          }}
        >
          <View style={{ flexDirection: "row", alignItems: "center", gap: 8 }}>
            <T
              style={{
                flex: 1,
                fontSize: fontSize.body,
                fontWeight: 600,
                color: palette.text2,
                letterSpacing: 0.6,
              }}
            >
              技能详情
            </T>
            {selectedSkill() ? (
              <Badge
                label={skillStateLabel(selectedSkill()!.state)}
                color={skillStateColor(selectedSkill()!.state)}
                background={palette.surface3}
              />
            ) : null}
          </View>

          <Scroll style={{ flex: 1 }}>
            <View style={{ gap: 12, paddingBottom: 12 }}>
              {selectedSkill() ? (
                <SkillDetail
                  skill={selectedSkill()!}
                  usage={usageCount(selectedSkill()!.id)}
                />
              ) : (
                <EmptyState
                  icon="sparkles"
                  title="选择一个技能"
                  detail="从左侧列表选择技能后，可查看权限、工具、审批与来源。"
                  compact
                />
              )}
            </View>
          </Scroll>

          <View style={{ flexDirection: "row", alignItems: "center", gap: 8 }}>
            <Button
              label={
                selectedSkill()?.state === "archived"
                  ? "已卸载"
                  : uninstallArmed()
                    ? "确认卸载"
                    : "卸载"
              }
              kind="danger"
              size="md"
              disabled={
                !selectedSkill() ||
                selectedSkill()!.state === "archived" ||
                Boolean(busyId())
              }
              onPress={() => void uninstallSkill()}
              style={{ flex: 1 }}
            />
            <Button
              label="检查更新"
              kind="primary"
              size="md"
              disabled={!selectedSkill()}
              onPress={checkUpdates}
              style={{ flex: 1 }}
            />
          </View>
          <T numberOfLines={2} style={{ fontSize: 7.5, color: palette.text3 }}>
            卸载即归档；技能激活只替换同一 lineage 的当前版本。
          </T>
        </View>
      ) : null}
    </View>
  );
}
