// 30 · 桌面 · 团队与成员 — workspace members, role permissions and approval
// delegations. Reads use member.list / delegation.list / audit.list; writes are
// member.invite (also the role update path) and member.revoke (local only).

import { Input } from "nsh/base";
import { Scroll, View, signal, windowSize } from "nsh";
import { Icon } from "../../components/icons";
import {
  Avatar,
  Badge,
  Button,
  Chip,
  EmptyState,
  ErrorBanner,
  Fact,
  IconButton,
  LoadingState,
  Mono,
  Pressable,
  SectionHeader,
  T,
} from "../../components/design";
import { RpcClient, RpcError } from "../../lib/rpc";
import { usePolling } from "../../lib/poll";
import { formatAgo, formatDatePart, shortId } from "../../lib/labels";
import { fontSize, palette } from "../../theme";

interface WorkspaceMember {
  workspace_id: string;
  user_id: string;
  role: string;
  status: string;
  created_at: string;
}

interface MemberListResult {
  members: WorkspaceMember[];
}

interface DelegationRecord {
  id: string;
  workspace_id: string;
  from_user: string;
  to_user: string;
  scope: string;
  scope_ref?: string | null;
  state: string;
  expires_at?: string | null;
  created_at: string;
}

interface DelegationListResult {
  delegations: DelegationRecord[];
}

interface AuditEntryView {
  id: string;
  ts: string;
  actor: string;
  action: string;
  target: string;
}

interface AuditListResult {
  entries: AuditEntryView[];
}

interface WorkspaceRecord {
  id: string;
  name: string;
}

interface WorkspaceListResult {
  workspaces: WorkspaceRecord[];
}

const ROLE_ORDER = ["owner", "approver", "member"];

function roleLabel(role: string): string {
  if (role === "owner") return "Owner";
  if (role === "approver") return "Approver";
  if (role === "member") return "Member";
  return role || "未分配";
}

function rolePermissions(role: string): string {
  if (role === "owner") return "全部 · 策略 / 凭据 / 成员 / 审批";
  if (role === "approver") return "任务 / 信道 / 审批 R2";
  if (role === "member") return "只读交付物与轨迹";
  return "未分配权限";
}

function roleColor(role: string): string {
  if (role === "owner") return palette.accent;
  if (role === "approver") return palette.blue;
  return palette.text2;
}

function memberStatusLabel(status: string): string {
  if (status === "active") return "已加入";
  if (status === "invited") return "待接受";
  if (status === "revoked") return "已移除";
  return status || "未知";
}

function displayName(userId: string): string {
  const at = userId.indexOf("@");
  return at > 0 ? userId.slice(0, at) : userId;
}

function memberEmail(userId: string): string {
  return userId.includes("@") ? userId : "未提供邮箱";
}

function initial(userId: string): string {
  return (userId.trim()[0] ?? "?").toUpperCase();
}

function scopeLabel(scope: string): string {
  if (scope === "approval") return "全部审批";
  if (scope === "rule") return "规则";
  if (scope === "channel") return "信道";
  return scope || "审批";
}

function delegationText(delegation: DelegationRecord): string {
  const scope = scopeLabel(delegation.scope);
  const ref = delegation.scope_ref ? ` ${shortId(delegation.scope_ref)}` : "";
  return `${scope}${ref}`;
}

function auditActionLabel(action: string): string {
  switch (action) {
    case "task_created":
      return "创建任务";
    case "task_state_changed":
      return "任务状态变更";
    case "approval_requested":
      return "请求审批";
    case "approval_responded":
      return "审批结果";
    case "policy_updated":
      return "更新策略";
    case "member_invited":
      return "邀请成员";
    case "member_revoked":
      return "移除成员";
    case "delegation_created":
      return "创建委托";
    case "delegation_revoked":
      return "撤销委托";
    case "skill_extracted":
      return "提取技能";
    case "skill_activated":
      return "启用技能";
    case "settings_updated":
      return "更新设置";
    case "watchdog_alert":
      return "Watchdog 介入";
    default:
      return action ? action.replace(/_/g, " ") : "操作";
  }
}

function latestAudit(entries: AuditEntryView[], userId: string): AuditEntryView | null {
  let best: AuditEntryView | null = null;
  for (const entry of entries) {
    if (entry.actor !== userId) continue;
    if (!best || Date.parse(entry.ts) > Date.parse(best.ts)) best = entry;
  }
  return best;
}

function NoteLine(props: { text: string }) {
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
      <T style={{ flex: 1, fontSize: fontSize.caption, color: palette.text3 }}>
        {props.text}
      </T>
    </View>
  );
}

function MemberCard(props: {
  member: WorkspaceMember;
  delegation: string;
  recent: string;
  projects: string;
  audit: string;
}) {
  return (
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
      <View style={{ flexDirection: "row", alignItems: "center", gap: 9 }}>
        <Avatar initial={initial(props.member.user_id)} size={36} />
        <View style={{ flex: 1, minWidth: 0, gap: 1 }}>
          <T numberOfLines={1} style={{ fontSize: 13, fontWeight: 600 }}>
            {displayName(props.member.user_id)}
          </T>
          <T numberOfLines={1} style={{ fontSize: 8, color: palette.text3 }}>
            {memberEmail(props.member.user_id)}
          </T>
        </View>
        <Badge
          label={roleLabel(props.member.role)}
          color={roleColor(props.member.role)}
          background={palette.surface3}
        />
      </View>
      <Fact label="权限" value={rolePermissions(props.member.role)} />
      <Fact label="委托" value={props.delegation} />
      <Fact label="最近操作" value={props.recent} />
      <Fact label="可见项目" value={props.projects} />
      <Fact label="审计" value={props.audit} />
    </View>
  );
}

export function DesktopTeamScreen(props: {
  rpc: RpcClient;
  onBack: () => void;
  onAuthRequired: () => void;
}) {
  const loading = signal(true);
  const loaded = signal(false);
  const error = signal<string | null>(null);
  const actionError = signal<string | null>(null);
  const notice = signal<string | null>(null);
  const members = signal<WorkspaceMember[]>([]);
  const delegations = signal<DelegationRecord[]>([]);
  const auditEntries = signal<AuditEntryView[]>([]);
  const workspaces = signal<WorkspaceRecord[]>([]);
  const auditAvailable = signal(true);
  const selectedUserId = signal<string | null>(null);
  const pendingRole = signal("member");
  const inviteOpen = signal(false);
  const inviteId = signal("");
  const inviteRole = signal("member");
  const inviting = signal(false);
  const revokeArmed = signal(false);
  const armedDelegation = signal<string | null>(null);
  const busyDelegation = signal<string | null>(null);
  let inFlight = false;

  async function load() {
    if (inFlight) return;
    inFlight = true;
    if (!loaded()) loading.set(true);
    try {
      const [memberResult, delegationResult, auditResult, workspaceResult] = await Promise.all([
        props.rpc.call<MemberListResult>("member.list", {}),
        props.rpc.call<DelegationListResult>("delegation.list", {
          include_inactive: false,
        }).catch(() => null),
        props.rpc.call<AuditListResult>("audit.list", { limit: 200 }).catch(() => null),
        props.rpc.call<WorkspaceListResult>("workspace.list", {}).catch(() => null),
      ]);
      const list = [...(memberResult.members ?? [])];
      list.sort((left, right) => {
        const byRole = ROLE_ORDER.indexOf(left.role) - ROLE_ORDER.indexOf(right.role);
        if (byRole !== 0) return byRole;
        const leftName = displayName(left.user_id);
        const rightName = displayName(right.user_id);
        return leftName < rightName ? -1 : leftName > rightName ? 1 : 0;
      });
      members.set(list);
      delegations.set(delegationResult?.delegations ?? []);
      auditEntries.set(auditResult?.entries ?? []);
      auditAvailable.set(auditResult !== null);
      workspaces.set(workspaceResult?.workspaces ?? []);

      const current = selectedUserId();
      if (!current || !list.some((member) => member.user_id === current)) {
        const next = list[0] ?? null;
        selectedUserId.set(next?.user_id ?? null);
        pendingRole.set(next?.role ?? "member");
        revokeArmed.set(false);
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

  function selectMember(userId: string) {
    const member = members().find((item) => item.user_id === userId) ?? null;
    selectedUserId.set(userId);
    pendingRole.set(member?.role ?? "member");
    revokeArmed.set(false);
    actionError.set(null);
  }

  const selectedMember = () =>
    members().find((member) => member.user_id === selectedUserId()) ?? null;
  const workspaceName = (member: WorkspaceMember): string => {
    const workspace = workspaces().find((item) => item.id === member.workspace_id);
    return workspace?.name ?? `工作区 ${shortId(member.workspace_id)}`;
  };
  const delegationFor = (member: WorkspaceMember): string => {
    const rows = delegations().filter(
      (item) => item.to_user === member.user_id || item.from_user === member.user_id,
    );
    if (!rows.length) return "无";
    const first = rows[0];
    const text =
      first.to_user === member.user_id
        ? `${displayName(first.from_user)} 代理我`
        : `我代理 ${displayName(first.to_user)}`;
    return rows.length > 1 ? `${text}（${rows.length} 条）` : text;
  };
  const recentFor = (member: WorkspaceMember): string => {
    if (!auditAvailable()) return "审计不可用";
    const entry = latestAudit(auditEntries(), member.user_id);
    return entry ? `${auditActionLabel(entry.action)} · ${formatAgo(entry.ts)}` : "无记录";
  };
  const auditFor = (member: WorkspaceMember): string => {
    if (!auditAvailable()) return "审计不可用";
    const count = auditEntries().filter((entry) => entry.actor === member.user_id).length;
    return `${count} 条最近 · 全部操作入审计`;
  };

  async function submitInvite() {
    const userId = inviteId().trim();
    if (!userId) {
      actionError.set("请输入用户 ID（邮箱或用户名）。");
      return;
    }
    if (inviting()) return;
    inviting.set(true);
    actionError.set(null);
    try {
      await props.rpc.call("member.invite", { user_id: userId, role: inviteRole() });
      notice.set(`已邀请 ${userId}，角色 ${roleLabel(inviteRole())}。`);
      inviteOpen.set(false);
      inviteId.set("");
      await load();
    } catch (caught) {
      report(caught);
    } finally {
      inviting.set(false);
    }
  }

  async function applyRole() {
    const member = selectedMember();
    if (!member) return;
    if (pendingRole() === member.role) {
      notice.set("角色未变化。");
      return;
    }
    actionError.set(null);
    try {
      await props.rpc.call("member.invite", {
        user_id: member.user_id,
        role: pendingRole(),
      });
      notice.set(`已将 ${displayName(member.user_id)} 调整为 ${roleLabel(pendingRole())}。`);
      await load();
    } catch (caught) {
      report(caught);
    }
  }

  async function removeMember() {
    const member = selectedMember();
    if (!member) return;
    if (!revokeArmed()) {
      revokeArmed.set(true);
      notice.set("再次点击「确认移除」撤销该成员的工作区访问。");
      return;
    }
    actionError.set(null);
    try {
      await props.rpc.call("member.revoke", { user_id: member.user_id });
      revokeArmed.set(false);
      notice.set(`已移除 ${displayName(member.user_id)}。`);
      selectedUserId.set(null);
      await load();
    } catch (caught) {
      report(caught);
    }
  }

  async function revokeDelegation(delegation: DelegationRecord) {
    if (busyDelegation()) return;
    if (armedDelegation() !== delegation.id) {
      armedDelegation.set(delegation.id);
      return;
    }
    busyDelegation.set(delegation.id);
    actionError.set(null);
    try {
      await props.rpc.call("delegation.revoke", { delegation_id: delegation.id });
      armedDelegation.set(null);
      notice.set("审批委托已撤销。");
      await load();
    } catch (caught) {
      report(caught);
    } finally {
      busyDelegation.set(null);
    }
  }

  const showInspector = () => windowSize().width >= 1240;

  function RolePicker() {
    return (
      <View style={{ gap: 6 }}>
        <T style={{ fontSize: 8.5, fontWeight: 600, color: palette.text3 }}>调整角色</T>
        <View style={{ flexDirection: "row", alignItems: "center", gap: 5 }}>
          {ROLE_ORDER.map((role) => (
            <Chip
              label={roleLabel(role)}
              active={pendingRole() === role}
              onPress={() => pendingRole.set(role)}
            />
          ))}
        </View>
      </View>
    );
  }

  function MemberFooter() {
    return (
      <View style={{ flexDirection: "row", alignItems: "center", gap: 8 }}>
        <Button
          label={revokeArmed() ? "确认移除" : "移除"}
          kind="danger"
          size="md"
          disabled={!selectedMember()}
          onPress={() => void removeMember()}
          style={{ flex: 1 }}
        />
        <Button
          label="调整权限"
          kind="primary"
          size="md"
          disabled={!selectedMember()}
          onPress={() => void applyRole()}
          style={{ flex: 1 }}
        />
      </View>
    );
  }

  const detailCard = () =>
    selectedMember() ? (
      <View style={{ width: "100%", maxWidth: 852, gap: 10 }}>
        <SectionHeader label="成员详情" />
        <MemberCard
          member={selectedMember()!}
          delegation={delegationFor(selectedMember()!)}
          recent={recentFor(selectedMember()!)}
          projects={`${workspaceName(selectedMember()!)}（整个工作区）`}
          audit={auditFor(selectedMember()!)}
        />
        {RolePicker()}
        {MemberFooter()}
      </View>
    ) : null;

  return (
    <View
      testID="desktop-team-screen"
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
          <T style={{ fontSize: fontSize.micro, color: palette.text3 }}>设置 › 团队与成员</T>
        </View>

        <View style={{ flexDirection: "row", alignItems: "flex-end", gap: 10 }}>
          <View style={{ flex: 1, minWidth: 0, gap: 4 }}>
            <T role="header" style={{ fontSize: 25, fontWeight: 600, letterSpacing: -0.4 }}>
              团队与成员
            </T>
            <T numberOfLines={1} style={{ fontSize: 11, color: palette.text2 }}>
              共享工作区、角色与审批委托；成员之间默认不串上下文。
            </T>
          </View>
          <Button
            label={inviteOpen() ? "取消邀请" : "邀请成员"}
            kind="primary"
            size="sm"
            icon={inviteOpen() ? "x" : "plus"}
            onPress={() => {
              actionError.set(null);
              inviteOpen.set(!inviteOpen());
            }}
          />
        </View>

        {error() ? <ErrorBanner message={error()!} onRetry={() => void load()} /> : null}
        {actionError() ? <ErrorBanner message={actionError()!} /> : null}
        {notice() ? <NoteLine text={notice()!} /> : null}

        {inviteOpen() ? (
          <View
            style={{
              width: "100%",
              maxWidth: 852,
              borderRadius: 10,
              borderWidth: 1,
              borderColor: "#4A3A1A",
              backgroundColor: palette.surface,
              padding: 12,
              gap: 9,
            }}
          >
            <View style={{ flexDirection: "row", alignItems: "center", gap: 7 }}>
              <Icon name="user-round" size={12} color={palette.accent} />
              <T style={{ flex: 1, fontSize: 10, fontWeight: 600 }}>邀请成员</T>
              <T style={{ fontSize: 7.5, color: palette.text3 }}>
                member.invite · 仅本机
              </T>
            </View>
            <Input
              value={inviteId()}
              onChange={(event) => inviteId.set(event.value)}
              placeholder="用户 ID（邮箱或用户名）"
              style={{
                height: 30,
                minHeight: 30,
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
            <View style={{ flexDirection: "row", alignItems: "center", gap: 5 }}>
              {ROLE_ORDER.map((role) => (
                <Chip
                  label={roleLabel(role)}
                  active={inviteRole() === role}
                  onPress={() => inviteRole.set(role)}
                />
              ))}
              <View style={{ flex: 1 }} />
              <Button
                label={inviting() ? "邀请中…" : "发送邀请"}
                kind="primary"
                size="sm"
                disabled={inviting()}
                onPress={() => void submitInvite()}
              />
            </View>
          </View>
        ) : null}

        <Scroll style={{ flex: 1 }}>
          <View style={{ gap: 12, paddingBottom: 16 }}>
            {loading() && !loaded() ? <LoadingState label="正在读取成员…" /> : null}

            <View
              style={{
                width: "100%",
                maxWidth: 852,
                borderRadius: 9,
                borderWidth: 1,
                borderColor: palette.line,
                backgroundColor: palette.surface,
                overflow: "hidden",
              }}
            >
              <View
                style={{
                  height: 30,
                  flexDirection: "row",
                  alignItems: "center",
                  gap: 10,
                  paddingHorizontal: 12,
                  backgroundColor: palette.surface2,
                  borderBottomWidth: 1,
                  borderBottomColor: palette.line,
                }}
              >
                <T style={{ flex: 1, fontSize: 7.5, color: palette.text3 }}>成员</T>
                <T style={{ width: 84, fontSize: 7.5, color: palette.text3 }}>角色</T>
                <T style={{ flex: 1, fontSize: 7.5, color: palette.text3 }}>权限</T>
                <T style={{ width: 92, fontSize: 7.5, color: palette.text3 }}>最近活跃</T>
                <View style={{ width: 24 }} />
              </View>
              {members().length ? (
                members().map((member, index) => {
                  const last = latestAudit(auditEntries(), member.user_id);
                  const selected = selectedUserId() === member.user_id;
                  return (
                    <Pressable
                      label={`查看成员 ${displayName(member.user_id)}`}
                      onPress={() => selectMember(member.user_id)}
                      style={{
                        height: 44,
                        minHeight: 0,
                        minWidth: 0,
                        flexDirection: "row",
                        alignItems: "center",
                        gap: 10,
                        paddingHorizontal: 12,
                        borderBottomWidth: index === members().length - 1 ? 0 : 1,
                        borderBottomColor: palette.line,
                        backgroundColor: selected ? palette.surface2 : palette.surface,
                      }}
                      hoverStyle={{ backgroundColor: palette.surface2 }}
                    >
                      <View style={{ flex: 1, minWidth: 0, flexDirection: "row", alignItems: "center", gap: 9 }}>
                        <Avatar initial={initial(member.user_id)} size={24} />
                        <View style={{ flex: 1, minWidth: 0 }}>
                          <T numberOfLines={1} style={{ fontSize: 10, fontWeight: 500 }}>
                            {displayName(member.user_id)}
                          </T>
                          <T numberOfLines={1} style={{ fontSize: 7, color: palette.text3 }}>
                            {memberStatusLabel(member.status)}
                          </T>
                        </View>
                      </View>
                      <View style={{ width: 84 }}>
                        <T numberOfLines={1} style={{ fontSize: 8, color: roleColor(member.role) }}>
                          {roleLabel(member.role)}
                        </T>
                      </View>
                      <T numberOfLines={1} style={{ flex: 1, fontSize: 8, color: palette.text3 }}>
                        {rolePermissions(member.role)}
                      </T>
                      <T numberOfLines={1} style={{ width: 92, fontSize: 7.5, color: palette.text3 }}>
                        {last ? formatAgo(last.ts) : auditAvailable() ? "无记录" : "不可用"}
                      </T>
                      <Icon name="more-horizontal" size={13} color={palette.text3} />
                    </Pressable>
                  );
                })
              ) : loaded() ? (
                <View style={{ padding: 10 }}>
                  <EmptyState
                    icon="users"
                    title="还没有成员"
                    detail="工作区只有一个本机控制端时，成员列表为空。邀请成员后共享任务与审批。"
                    compact
                    action={
                      <Button label="邀请成员" kind="primary" size="sm" onPress={() => inviteOpen.set(true)} />
                    }
                  />
                </View>
              ) : null}
            </View>

            <T numberOfLines={1} style={{ fontSize: 7, color: palette.text3 }}>
              SBOT Agent 不是工作区成员；其自治等级与工具权限由策略页管理。
            </T>

            <View
              style={{
                width: "100%",
                maxWidth: 852,
                minHeight: 85,
                borderRadius: 9,
                borderWidth: 1,
                borderColor: palette.line,
                backgroundColor: palette.surface,
                padding: 12,
                gap: 7,
              }}
            >
              <T style={{ fontSize: 9.5, fontWeight: 600, color: palette.text2 }}>角色权限</T>
              {ROLE_ORDER.map((role) => (
                <View style={{ flexDirection: "row", alignItems: "center", gap: 10 }}>
                  <Mono style={{ width: 62, fontSize: 8, color: roleColor(role) }}>
                    {roleLabel(role)}
                  </Mono>
                  <T style={{ flex: 1, fontSize: 8, color: palette.text2 }}>{rolePermissions(role)}</T>
                </View>
              ))}
              <T style={{ fontSize: 7, color: palette.text3 }}>
                设计稿中的 Reviewer 对应 Approver；Operator 由策略页配置，不属于成员角色。
              </T>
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
                gap: 8,
              }}
            >
              <View style={{ flexDirection: "row", alignItems: "center", gap: 7 }}>
                <Icon name="hand" size={13} color={palette.accent} />
                <T style={{ flex: 1, fontSize: 9.5, fontWeight: 600 }}>审批委托</T>
                <T style={{ fontSize: 7.5, color: palette.text3 }}>
                  {`${delegations().length} 条生效`}
                </T>
              </View>
              {delegations().length ? (
                delegations().map((delegation) => (
                  <View
                    style={{
                      flexDirection: "row",
                      alignItems: "center",
                      gap: 9,
                      paddingTop: 7,
                      borderTopWidth: 1,
                      borderTopColor: "#3A2F1A",
                    }}
                  >
                    <View style={{ flex: 1, minWidth: 0, gap: 1 }}>
                      <T numberOfLines={1} style={{ fontSize: 9.5, fontWeight: 500 }}>
                        {`${displayName(delegation.from_user)} 代理 ${displayName(delegation.to_user)}`}
                      </T>
                      <T numberOfLines={1} style={{ fontSize: 8, color: palette.text3 }}>
                        {`${delegationText(delegation)} · 有效期至 ${delegation.expires_at ? formatDatePart(delegation.expires_at) : "长期"} · 记录审计`}
                      </T>
                    </View>
                    <Pressable
                      label="撤销审批委托"
                      onPress={() => void revokeDelegation(delegation)}
                      disabled={busyDelegation() === delegation.id}
                      style={{ minHeight: 0, minWidth: 0, paddingHorizontal: 4 }}
                    >
                      <T style={{ fontSize: 8, color: palette.red }}>
                        {armedDelegation() === delegation.id ? "确认撤销" : "撤销"}
                      </T>
                    </Pressable>
                  </View>
                ))
              ) : (
                <T style={{ fontSize: 8.5, color: palette.text3 }}>
                  当前没有生效的审批委托。创建走 delegation.create（仅本机）与策略页。
                </T>
              )}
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
          <T
            style={{
              fontSize: fontSize.body,
              fontWeight: 600,
              color: palette.text2,
              letterSpacing: 0.6,
            }}
          >
            成员详情
          </T>

          <Scroll style={{ flex: 1 }}>
            <View style={{ gap: 12, paddingBottom: 12 }}>
              {selectedMember() ? (
                <MemberCard
                  member={selectedMember()!}
                  delegation={delegationFor(selectedMember()!)}
                  recent={recentFor(selectedMember()!)}
                  projects={`${workspaceName(selectedMember()!)}（整个工作区）`}
                  audit={auditFor(selectedMember()!)}
                />
              ) : (
                <EmptyState
                  icon="users"
                  title="选择一个成员"
                  detail="从左侧列表选择成员后，可查看权限、委托、最近操作与审计。"
                  compact
                />
              )}
              {selectedMember() ? RolePicker() : null}
            </View>
          </Scroll>

          {MemberFooter()}
          <T numberOfLines={2} style={{ fontSize: 7.5, color: palette.text3 }}>
            成员写入仅限本机；角色调整复用 member.invite，移除后立即失去访问。
          </T>
        </View>
      ) : null}
    </View>
  );
}
