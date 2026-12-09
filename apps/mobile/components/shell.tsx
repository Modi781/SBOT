// Platform shells: the desktop cockpit chrome and the phone remote-control
// chrome. Screens only render their content; navigation and status live here.
// The layout mirrors the OpenDesign "graphite ledger" board in design/.

import { View, effect, type JSX, signal, windowSize } from "nsh";
import { Tooltip } from "nsh/base";
import { Icon, type IconName } from "./icons";
import { Avatar, IconButton, Mono, Pressable, StatusDot, T } from "./design";
import { displayFamily, fontSize, palette } from "../theme";

export type DesktopTab =
  | "bots"
  | "inbox"
  | "approvals"
  | "projects"
  | "tasks"
  | "monitoring"
  | "threads"
  | "memory"
  | "channels"
  | "devices"
  | "settings"
  | "pairing"
  | "receipts"
  | "brief"
  | "new";

interface RailEntry {
  id: DesktopTab;
  label: string;
  icon: IconName;
  badge?: "inbox" | "tasks" | "approvals";
}

const desktopGroups: { label: string; items: RailEntry[] }[] = [
  {
    label: "工作",
    items: [
      { id: "bots", label: "Bot 对话", icon: "message-square" },
      { id: "inbox", label: "收件箱", icon: "inbox", badge: "inbox" },
      { id: "projects", label: "项目", icon: "folder" },
      { id: "tasks", label: "任务", icon: "list-checks", badge: "tasks" },
    ],
  },
  {
    label: "审阅",
    items: [
      { id: "approvals", label: "审批", icon: "shield", badge: "approvals" },
      { id: "receipts", label: "回执", icon: "undo-2" },
      { id: "memory", label: "记忆", icon: "brain" },
      { id: "devices", label: "设备", icon: "monitor-smartphone" },
    ],
  },
  {
    label: "系统",
    items: [
      { id: "monitoring", label: "监控", icon: "activity" },
      { id: "settings", label: "设置", icon: "settings" },
    ],
  },
];

const desktopTitles: Record<DesktopTab, string> = {
  bots: "Bot 对话",
  inbox: "收件箱",
  approvals: "审批",
  projects: "项目",
  tasks: "任务",
  monitoring: "监控",
  threads: "线程",
  memory: "记忆",
  channels: "信道",
  devices: "设备",
  settings: "设置",
  pairing: "远程配对",
  receipts: "回执",
  brief: "每日简报",
  new: "新建任务",
};

/** Screens that live under 设置 in the rail. Opening one keeps the settings
 * icon lit, so the rail never needs a second level of icons. */
export function isDesktopSettingsArea(tab: DesktopTab): boolean {
  return (
    tab === "settings" ||
    tab === "monitoring" ||
    tab === "threads" ||
    tab === "memory" ||
    tab === "channels" ||
    tab === "devices" ||
    tab === "receipts"
  );
}

/** The delayed hint shown next to an icon-only control. */
function railTip(label: string, detail?: string, placement: "right" | "bottom" = "right") {
  return (
    <Tooltip placement={placement} delay={500} offset={8} margin={8}>
      <View
        style={{
          backgroundColor: palette.surface3,
          borderWidth: 1,
          borderColor: palette.lineStrong,
          borderRadius: 7,
          paddingHorizontal: 9,
          paddingVertical: 6,
          gap: 1,
          boxShadow: "0 6px 18px #00000066",
        }}
      >
        <T style={{ fontSize: 12, fontWeight: 500, color: palette.text }}>{label}</T>
        {detail ? (
          <T style={{ fontSize: fontSize.meta, color: palette.text3 }} numberOfLines={1}>
            {detail}
          </T>
        ) : null}
      </View>
    </Tooltip>
  );
}

function RailBadge(props: { count: number; tone: "default" | "wait" }) {
  return (
    <View
      style={{
        minWidth: 18,
        height: 18,
        borderRadius: 999,
        paddingHorizontal: 5,
        backgroundColor: props.tone === "wait" ? palette.waitSoft : palette.surface3,
        alignItems: "center",
        justifyContent: "center",
      }}
    >
      <Mono
        style={{
          fontSize: 10.5,
          color: props.tone === "wait" ? palette.wait : palette.text2,
        }}
      >
        {props.count > 99 ? "99+" : String(props.count)}
      </Mono>
    </View>
  );
}

/** The 2x2 graphite mark used by the rail and the phone app bar. */
function BrandMark(props: { size?: number }) {
  const size = props.size ?? 26;
  const cell = (size - 10 - 4) / 2;
  const tiles = [palette.text3, palette.accent, palette.text2, palette.text3];
  return (
    <View
      style={{
        width: size,
        height: size,
        borderRadius: 7,
        backgroundColor: palette.surface2,
        borderWidth: 1,
        borderColor: palette.lineStrong,
        padding: 5,
        flexDirection: "row",
        flexWrap: "wrap",
        gap: 2,
        flexShrink: 0,
      }}
    >
      {tiles.map((color, index) => (
        <View
          key={index}
          style={{ width: cell, height: cell, borderRadius: 1, backgroundColor: color }}
        />
      ))}
    </View>
  );
}

function NavItem(props: {
  testID: string;
  label: string;
  detail?: string;
  icon: IconName;
  active: boolean;
  count?: number;
  countTone?: "default" | "wait";
  collapsed: boolean;
  onPress: () => void;
}) {
  return (
    <Pressable
      testID={props.testID}
      role="tab"
      selected={props.active}
      label={props.label}
      onPress={props.onPress}
      tooltip={railTip(props.label, props.detail)}
      style={{
        minHeight: 34,
        minWidth: 34,
        position: "relative",
        height: 34,
        paddingHorizontal: props.collapsed ? 0 : 10,
        borderRadius: 7,
        flexDirection: "row",
        alignItems: "center",
        justifyContent: props.collapsed ? "center" : "flex-start",
        gap: 10,
        backgroundColor: props.active ? palette.surface2 : "transparent",
        ...(props.active ? { boxShadow: `inset 2px 0 0 ${palette.accent}` } : {}),
      }}
      hoverStyle={{ backgroundColor: props.active ? palette.surface2 : palette.surface }}
    >
      <Icon
        name={props.icon}
        size={props.collapsed ? 19 : 18}
        color={props.active ? palette.accent : palette.text3}
      />
      {props.collapsed ? null : (
        <T
          style={{
            flex: 1,
            fontSize: 13.5,
            color: props.active ? palette.text : palette.text2,
          }}
          numberOfLines={1}
        >
          {props.label}
        </T>
      )}
      {props.count && props.count > 0 ? (
        props.collapsed ? (
          <View
            style={{
              position: "absolute",
              top: 2,
              right: 2,
              minWidth: 15,
              height: 15,
              borderRadius: 999,
              paddingHorizontal: 3,
              backgroundColor: props.countTone === "wait" ? palette.wait : palette.accentFill,
              alignItems: "center",
              justifyContent: "center",
            }}
          >
            <Mono style={{ fontSize: 9, color: props.countTone === "wait" ? "#1C1509" : "#FFFFFF" }}>
              {props.count > 99 ? "99+" : String(props.count)}
            </Mono>
          </View>
        ) : (
          <RailBadge count={props.count} tone={props.countTone ?? "default"} />
        )
      ) : null}
    </Pressable>
  );
}

export function isDesktopLayout() {
  return windowSize().width >= 960;
}

// The design allows 236px expanded and 64px icon-only. Narrow desktops start
// collapsed so the content keeps room; 1440px boards show the expanded rail.
const railCollapsed = signal(windowSize().width < 1360);

function TopBar(props: {
  active: DesktopTab;
  onRemote: () => void;
  onSearch: () => void;
  needsYou: number;
  daemonUrl: string;
  tunnelReady: boolean;
  model?: string;
}) {
  const endpoint =
    props.daemonUrl.replace(/^https?:\/\//, "").replace(/\/+$/, "") || "127.0.0.1:8787";
  return (
    <View
      style={{
        height: 60,
        flexDirection: "row",
        alignItems: "center",
        gap: 16,
        paddingHorizontal: 24,
        backgroundColor: palette.bg,
        borderBottomWidth: 1,
        borderBottomColor: palette.line,
      }}
    >
      <View style={{ flexDirection: "row", alignItems: "center", gap: 8, minWidth: 0 }}>
        <T style={{ fontSize: 12.5, color: palette.text3 }} numberOfLines={1}>
          林舟的工作区
        </T>
        <T style={{ fontSize: 12.5, color: "#4A525C" }}>/</T>
        <T style={{ fontSize: 12.5, fontWeight: 500, color: palette.text2 }} numberOfLines={1}>
          {desktopTitles[props.active]}
        </T>
      </View>
      <View style={{ flex: 1 }} />
      <Pressable
        role="button"
        label="快速指令"
        testID="top-quick"
        onPress={props.onSearch}
        style={{
          width: 250,
          height: 32,
          flexShrink: 1,
          minWidth: 170,
          flexDirection: "row",
          alignItems: "center",
          gap: 8,
          paddingHorizontal: 10,
          backgroundColor: palette.surface,
          borderRadius: 7,
          borderWidth: 1,
          borderColor: palette.line,
        }}
      >
        <Icon name="search" size={15} color={palette.text3} />
        <T style={{ flex: 1, fontSize: 12.5, color: palette.text3 }} numberOfLines={1}>
          搜索任务、项目或记忆
        </T>
        <View
          style={{
            borderWidth: 1,
            borderColor: palette.line,
            borderRadius: 4,
            paddingHorizontal: 4,
            paddingVertical: 1,
          }}
        >
          <Mono style={{ fontSize: 10, color: palette.text3 }}>⌘K</Mono>
        </View>
      </Pressable>
      <Pressable
        role="button"
        label="远程控制配对"
        testID="top-remote"
        onPress={props.onRemote}
        tooltip={railTip(
          "连接状态",
          `${props.model ? `模型 ${props.model} · ` : ""}${props.tunnelReady ? "TLS 已连接" : "仅本机"} · ${props.daemonUrl}`,
          "bottom",
        )}
        style={{
          minHeight: 28,
          minWidth: 0,
          height: 28,
          flexDirection: "row",
          alignItems: "center",
          gap: 7,
          paddingHorizontal: 10,
          borderRadius: 999,
          borderWidth: 1,
          borderColor: palette.line,
        }}
      >
        <StatusDot color={props.tunnelReady ? palette.green : palette.text3} size={6} />
        <T style={{ fontSize: 11.5, color: palette.text2 }}>{endpoint}</T>
      </Pressable>
      <View style={{ minWidth: 32, height: 32, justifyContent: "center", alignItems: "center" }}>
        <IconButton icon="bell" label={`通知 ${props.needsYou} 项`} color={palette.text2} />
        {props.needsYou > 0 ? (
          <StatusDot
            color={palette.wait}
            size={5}
            style={{ position: "absolute", top: 7, right: 8 }}
          />
        ) : null}
      </View>
      <Avatar initial="林" size={30} />
    </View>
  );
}

function NavRail(props: {
  active: DesktopTab;
  onSelect: (tab: DesktopTab) => void;
  inboxCount: number;
  taskCount: number;
  approvals: number;
  devicesOnline: number;
  todayCost: string;
  tunnelReady: boolean;
  daemonUrl: string;
}) {
  const collapsed = railCollapsed();
  const spent = Number.parseFloat(props.todayCost.replace(/[^0-9.]/g, "")) || 0;
  const ratio = Math.max(4, Math.min(100, Math.round((spent / 8) * 100)));
  return (
    <View
      testID="desktop-rail"
      style={{
        width: collapsed ? 64 : 236,
        flexShrink: 0,
        backgroundColor: palette.bg,
        borderRightWidth: 1,
        borderRightColor: palette.line,
        paddingHorizontal: collapsed ? 8 : 14,
        paddingTop: 18,
        paddingBottom: 16,
        gap: collapsed ? 10 : 16,
        alignItems: "stretch",
      }}
    >
      <View
        style={{
          flexDirection: collapsed ? "column" : "row",
          alignItems: "center",
          gap: collapsed ? 8 : 10,
          paddingTop: 2,
          paddingHorizontal: collapsed ? 0 : 8,
          paddingBottom: 4,
        }}
      >
        <BrandMark />
        {collapsed ? null : (
          <View style={{ flex: 1, minWidth: 0, gap: 3 }}>
            <T
              style={{
                fontFamily: displayFamily,
                fontSize: 17,
                fontWeight: 700,
                letterSpacing: 2.4,
              }}
            >
              SBOT
            </T>
            <T style={{ fontSize: 9.5, letterSpacing: 0.6, color: palette.text3 }} numberOfLines={1}>
              SUPER-AGENT RUNTIME
            </T>
          </View>
        )}
        <Pressable
          role="button"
          label={collapsed ? "展开导航" : "收起导航"}
          onPress={() => railCollapsed.set(!collapsed)}
          style={{
            width: 28,
            height: 28,
            minWidth: 28,
            minHeight: 28,
            marginLeft: collapsed ? 0 : "auto",
            borderRadius: 6,
            alignItems: "center",
            justifyContent: "center",
          }}
          hoverStyle={{ backgroundColor: palette.surface2 }}
        >
          <Icon name={collapsed ? "chevron-right" : "chevron-left"} size={16} color={palette.text3} />
        </Pressable>
      </View>

      <Pressable
        role="button"
        label="切换工作区"
        style={{
          width: collapsed ? 40 : "100%",
          height: 40,
          minHeight: 0,
          minWidth: 0,
          alignSelf: collapsed ? "center" : "auto",
          flexDirection: "row",
          alignItems: "center",
          justifyContent: collapsed ? "center" : "flex-start",
          gap: 8,
          paddingHorizontal: collapsed ? 0 : 10,
          backgroundColor: palette.surface,
          borderWidth: 1,
          borderColor: palette.line,
          borderRadius: 8,
        }}
        hoverStyle={{ backgroundColor: palette.surface2 }}
      >
        <View
          style={{
            width: 22,
            height: 22,
            borderRadius: 5,
            backgroundColor: palette.surface3,
            alignItems: "center",
            justifyContent: "center",
            flexShrink: 0,
          }}
        >
          <T style={{ fontSize: 11, fontWeight: 600, color: palette.text2 }}>林</T>
        </View>
        {collapsed ? null : (
          <>
            <T style={{ flex: 1, fontSize: 13.5, color: palette.text }} numberOfLines={1}>
              林舟的工作区
            </T>
            <Icon name="chevron-down" size={14} color={palette.text3} />
          </>
        )}
      </Pressable>

      <View style={{ flex: 1, minHeight: 0, gap: collapsed ? 10 : 16 }}>
        {desktopGroups.map((group) => (
          <View key={group.label} style={{ gap: 2 }}>
            {collapsed ? null : (
              <T
                style={{
                  paddingHorizontal: 10,
                  marginBottom: 5,
                  fontSize: 10.5,
                  letterSpacing: 1.2,
                  color: palette.text3,
                }}
              >
                {group.label}
              </T>
            )}
            {group.items.map((item) => (
              <NavItem
                key={item.id}
                testID={`nav-${item.id}`}
                label={item.label}
                icon={item.icon}
                active={
                  item.id === "settings"
                    ? isDesktopSettingsArea(props.active)
                    : props.active === item.id
                }
                collapsed={collapsed}
                count={
                  item.badge === "inbox"
                    ? props.inboxCount
                    : item.badge === "tasks"
                      ? props.taskCount
                      : item.badge === "approvals"
                        ? props.approvals
                        : undefined
                }
                countTone={item.badge === "tasks" ? "default" : "wait"}
                onPress={() => props.onSelect(item.id)}
              />
            ))}
          </View>
        ))}
      </View>

      <View
        style={{
          marginTop: "auto",
          gap: 10,
          borderTopWidth: 1,
          borderTopColor: palette.line,
          paddingTop: 14,
          paddingHorizontal: collapsed ? 0 : 4,
        }}
      >
        {collapsed ? null : (
          <View style={{ gap: 5 }}>
            <View style={{ flexDirection: "row", justifyContent: "space-between" }}>
              <T style={{ fontSize: 11, color: palette.text3 }}>今日预算</T>
              <Mono style={{ fontSize: 11, color: palette.text2 }}>
                {`${props.todayCost} / $8.00`}
              </Mono>
            </View>
            <View
              style={{
                height: 4,
                borderRadius: 2,
                backgroundColor: palette.surface3,
                overflow: "hidden",
              }}
            >
              <View
                style={{
                  width: `${ratio}%`,
                  height: 4,
                  borderRadius: 2,
                  backgroundColor: palette.accent,
                }}
              />
            </View>
          </View>
        )}
        <View
          style={{
            flexDirection: "row",
            alignItems: "center",
            justifyContent: collapsed ? "center" : "flex-start",
            gap: 7,
          }}
        >
          <StatusDot color={palette.green} size={6} />
          {collapsed ? null : (
            <>
              <T style={{ fontSize: 11.5, color: palette.text3 }}>sbotd 0.1.0</T>
              <View style={{ flex: 1 }} />
              <T style={{ fontSize: 11.5, fontWeight: 500, color: palette.text2 }}>
                {props.tunnelReady ? "已连接" : "仅本机"}
              </T>
            </>
          )}
        </View>
        <View
          style={{
            flexDirection: "row",
            alignItems: "center",
            justifyContent: collapsed ? "center" : "flex-start",
            gap: 9,
            paddingTop: 8,
            paddingHorizontal: collapsed ? 0 : 6,
            borderTopWidth: 1,
            borderTopColor: palette.line,
          }}
        >
          <Avatar initial="林" size={24} />
          {collapsed ? null : (
            <>
              <T style={{ flex: 1, fontSize: 12.5, color: palette.text2 }}>林舟</T>
              <Mono style={{ fontSize: 9.5, color: palette.text3 }}>OWNER</Mono>
            </>
          )}
        </View>
      </View>
    </View>
  );
}

export function DesktopShell(props: {
  active: DesktopTab;
  onSelect: (tab: DesktopTab) => void;
  onRemote: () => void;
  running: number;
  needsYou: number;
  inboxCount: number;
  taskCount: number;
  devicesOnline: number;
  todayCost: string;
  tunnelReady: boolean;
  daemonUrl: string;
  model?: string;
  children: JSX.Element;
}) {
  return (
    <View
      style={{
        flex: 1,
        backgroundColor: palette.bg,
        flexDirection: "row",
        minHeight: 0,
      }}
    >
      <NavRail
        active={props.active}
        onSelect={props.onSelect}
        inboxCount={props.inboxCount}
        taskCount={props.taskCount}
        approvals={props.needsYou}
        devicesOnline={props.devicesOnline}
        todayCost={props.todayCost}
        tunnelReady={props.tunnelReady}
        daemonUrl={props.daemonUrl}
      />
      <View style={{ flex: 1, minWidth: 0, minHeight: 0, flexDirection: "column" }}>
        <TopBar
          active={props.active}
          onRemote={props.onRemote}
          onSearch={() => props.onSelect("new")}
          needsYou={props.needsYou}
          daemonUrl={props.daemonUrl}
          tunnelReady={props.tunnelReady}
          model={props.model}
        />
        <View style={{ flex: 1, minHeight: 0, minWidth: 0 }}>{props.children}</View>
      </View>
    </View>
  );
}

export type MobileTab =
  | "inbox"
  | "projects"
  | "tasks"
  | "devices"
  | "me"
  | "bots"
  | "approvals"
  | "receipts"
  | "memory"
  | "monitoring"
  | "settings";

const mobileTabs: { id: MobileTab; label: string; icon: IconName }[] = [
  { id: "inbox", label: "收件箱", icon: "inbox" },
  { id: "projects", label: "项目", icon: "folder" },
  { id: "tasks", label: "任务", icon: "list-checks" },
  { id: "devices", label: "设备", icon: "monitor-smartphone" },
  { id: "me", label: "我", icon: "user-round" },
];

const mobileTitles: Record<MobileTab, string> = {
  inbox: "收件箱",
  projects: "项目",
  tasks: "任务",
  devices: "设备",
  me: "我",
  bots: "Bot 对话",
  approvals: "审批",
  receipts: "回执",
  memory: "记忆",
  monitoring: "监控",
  settings: "设置",
};

const activeMobileTab = signal<MobileTab>("inbox");
const mobileDrawerOpen = signal(false);

function MobileAppBar(props: { device?: string; onBell?: () => void }) {
  return (
    <View
      style={{
        minHeight: 52,
        flexDirection: "row",
        alignItems: "center",
        gap: 8,
        paddingLeft: 6,
        paddingRight: 10,
        borderBottomWidth: 1,
        borderBottomColor: palette.line,
        backgroundColor: palette.bg,
        zIndex: 6,
      }}
    >
      <Pressable
        role="button"
        label="打开导航"
        testID="mobile-menu"
        onPress={() => mobileDrawerOpen.set(true)}
        style={{
          width: 44,
          height: 44,
          minWidth: 44,
          minHeight: 44,
          borderRadius: 8,
          alignItems: "center",
          justifyContent: "center",
        }}
        hoverStyle={{ backgroundColor: palette.surface2 }}
      >
        <Icon name="menu" size={20} color={palette.text2} />
      </Pressable>
      <View style={{ flexDirection: "row", alignItems: "center", gap: 7, flexShrink: 0 }}>
        <BrandMark size={22} />
        <T
          style={{
            fontFamily: displayFamily,
            fontSize: 12,
            fontWeight: 700,
            letterSpacing: 1.4,
          }}
        >
          SBOT
        </T>
      </View>
      <T
        style={{
          fontSize: 12.5,
          color: palette.text2,
          paddingLeft: 9,
          borderLeftWidth: 1,
          borderLeftColor: palette.line,
        }}
        numberOfLines={1}
      >
        {mobileTitles[activeMobileTab()]}
      </T>
      <View style={{ flex: 1 }} />
      <T style={{ fontSize: 10.5, color: palette.text3 }} numberOfLines={1}>
        林舟
      </T>
      <Pressable
        role="button"
        label="搜索"
        onPress={props.onBell}
        style={{
          width: 44,
          height: 44,
          minWidth: 44,
          minHeight: 44,
          borderRadius: 8,
          alignItems: "center",
          justifyContent: "center",
        }}
      >
        <Icon name="search" size={18} color={palette.text3} />
      </Pressable>
    </View>
  );
}

function DrawerItem(props: {
  label: string;
  icon: IconName;
  active: boolean;
  count?: number;
  onPress: () => void;
}) {
  return (
    <Pressable
      role="tab"
      selected={props.active}
      label={props.label}
      onPress={props.onPress}
      style={{
        minHeight: 44,
        height: 44,
        paddingHorizontal: 10,
        borderRadius: 8,
        flexDirection: "row",
        alignItems: "center",
        gap: 10,
        backgroundColor: props.active ? palette.accentSoft : "transparent",
        ...(props.active ? { boxShadow: `inset 2px 0 0 ${palette.accent}` } : {}),
      }}
      hoverStyle={{ backgroundColor: props.active ? palette.accentSoft : palette.surface2 }}
    >
      <Icon name={props.icon} size={18} color={props.active ? palette.accent : palette.text3} />
      <T style={{ flex: 1, fontSize: 13, color: props.active ? palette.text : palette.text2 }}>
        {props.label}
      </T>
      {props.count && props.count > 0 ? (
        <Mono style={{ fontSize: 10, color: palette.text3 }}>{String(props.count)}</Mono>
      ) : null}
    </Pressable>
  );
}

function MobileDrawer(props: {
  active: MobileTab;
  onSelect: (tab: MobileTab) => void;
  badges?: Partial<Record<MobileTab, number>>;
}) {
  const groups: { label: string; items: { id: MobileTab; label: string; icon: IconName }[] }[] = [
    {
      label: "工作",
      items: [
        { id: "bots", label: "Bot 对话", icon: "message-square" },
        { id: "inbox", label: "收件箱", icon: "inbox" },
        { id: "projects", label: "项目", icon: "folder" },
        { id: "tasks", label: "任务", icon: "list-checks" },
      ],
    },
    {
      label: "审阅",
      items: [
        { id: "approvals", label: "审批", icon: "shield" },
        { id: "receipts", label: "回执", icon: "undo-2" },
        { id: "memory", label: "记忆", icon: "brain" },
        { id: "devices", label: "设备", icon: "monitor-smartphone" },
      ],
    },
    {
      label: "系统",
      items: [
        { id: "monitoring", label: "监控", icon: "activity" },
        { id: "settings", label: "设置", icon: "settings" },
      ],
    },
  ];
  return (
    <View style={{ position: "absolute", left: 0, right: 0, top: 0, bottom: 0, zIndex: 30 }}>
      <Pressable
        label="关闭导航"
        onPress={() => mobileDrawerOpen.set(false)}
        style={{
          position: "absolute",
          left: 0,
          right: 0,
          top: 0,
          bottom: 0,
          minHeight: 0,
          minWidth: 0,
          backgroundColor: "#06080BA3",
        }}
      />
      <View
        style={{
          position: "absolute",
          left: 0,
          top: 0,
          bottom: 0,
          width: 300,
          maxWidth: "86%",
          backgroundColor: palette.surface,
          borderRightWidth: 1,
          borderRightColor: palette.line,
          boxShadow: "18px 0 48px -24px #00000099",
        }}
      >
        <View
          style={{
            flexDirection: "row",
            alignItems: "center",
            gap: 9,
            paddingTop: 14,
            paddingBottom: 12,
            paddingLeft: 14,
            paddingRight: 12,
            borderBottomWidth: 1,
            borderBottomColor: palette.line,
          }}
        >
          <BrandMark size={24} />
          <View style={{ flex: 1, minWidth: 0, gap: 3 }}>
            <T
              style={{
                fontFamily: displayFamily,
                fontSize: 13,
                fontWeight: 700,
                letterSpacing: 1.2,
              }}
            >
              林舟的工作区
            </T>
            <T style={{ fontSize: 10, color: palette.text3 }}>SBOT · 远程控制</T>
          </View>
          <Pressable
            role="button"
            label="关闭导航"
            onPress={() => mobileDrawerOpen.set(false)}
            style={{
              width: 44,
              height: 44,
              minWidth: 44,
              minHeight: 44,
              borderRadius: 8,
              alignItems: "center",
              justifyContent: "center",
            }}
            hoverStyle={{ backgroundColor: palette.surface2 }}
          >
            <Icon name="x" size={18} color={palette.text3} />
          </Pressable>
        </View>
        <View style={{ padding: 10, paddingHorizontal: 8, paddingBottom: 14, gap: 14 }}>
          {groups.map((group) => (
            <View key={group.label} style={{ gap: 2 }}>
              <T
                style={{
                  paddingHorizontal: 10,
                  paddingBottom: 5,
                  fontSize: 10,
                  letterSpacing: 1.2,
                  color: palette.text3,
                }}
              >
                {group.label}
              </T>
              {group.items.map((item) => (
                <DrawerItem
                  key={item.id}
                  label={item.label}
                  icon={item.icon}
                  active={props.active === item.id}
                  count={props.badges?.[item.id]}
                  onPress={() => {
                    mobileDrawerOpen.set(false);
                    props.onSelect(item.id);
                  }}
                />
              ))}
            </View>
          ))}
        </View>
        <View
          style={{
            marginTop: "auto",
            padding: 14,
            borderTopWidth: 1,
            borderTopColor: palette.line,
            gap: 7,
          }}
        >
          <View style={{ flexDirection: "row", justifyContent: "space-between" }}>
            <T style={{ fontSize: 11, color: palette.text3 }}>今日预算</T>
            <Mono style={{ fontSize: 11, color: palette.text2 }}>$1.84 / $8.00</Mono>
          </View>
          <View
            style={{
              height: 4,
              borderRadius: 2,
              backgroundColor: palette.surface3,
              overflow: "hidden",
            }}
          >
            <View
              style={{ width: "23%", height: 4, borderRadius: 2, backgroundColor: palette.accent }}
            />
          </View>
          <View style={{ flexDirection: "row", alignItems: "center", gap: 7, marginTop: 3 }}>
            <StatusDot color={palette.green} size={6} />
            <T style={{ fontSize: 11, color: palette.text3 }}>sbotd 0.1.0</T>
          </View>
        </View>
      </View>
    </View>
  );
}

export function MobileTabBar(props: {
  active: MobileTab;
  onSelect: (tab: MobileTab) => void;
  badges?: Partial<Record<MobileTab, number>>;
}) {
  return (
    <View
      testID="tab-bar"
      style={{
        position: "absolute",
        left: 0,
        right: 0,
        bottom: 0,
        zIndex: 25,
        paddingTop: 7,
        paddingBottom: 8,
        paddingHorizontal: 6,
        backgroundColor: palette.bg,
        borderTopWidth: 1,
        borderTopColor: palette.line,
        flexDirection: "row",
      }}
    >
      {mobileTabs.map((item) => {
        const active = props.active === item.id;
        const badge = props.badges?.[item.id] ?? 0;
        return (
          <Pressable
            testID={`tab-${item.id}`}
            role="tab"
            selected={active}
            label={item.label}
            onPress={() => props.onSelect(item.id)}
            style={{
              flex: 1,
              minHeight: 44,
              height: 44,
              borderRadius: 8,
              alignItems: "center",
              justifyContent: "center",
              gap: 4,
            }}
            hoverStyle={{ backgroundColor: palette.surface }}
          >
            <View style={{ position: "relative" }}>
              <Icon name={item.icon} size={21} color={active ? palette.accent : palette.text3} />
              {badge > 0 ? (
                <View
                  style={{
                    position: "absolute",
                    top: -4,
                    right: -9,
                    minWidth: 14,
                    height: 14,
                    borderRadius: 7,
                    paddingHorizontal: 3,
                    backgroundColor: palette.wait,
                    alignItems: "center",
                    justifyContent: "center",
                  }}
                >
                  <Mono style={{ fontSize: 8.5, fontWeight: 600, color: "#1C1509" }}>
                    {badge > 9 ? "9+" : String(badge)}
                  </Mono>
                </View>
              ) : null}
            </View>
            <T style={{ fontSize: 10.5, color: active ? palette.accent : palette.text3 }}>
              {item.label}
            </T>
          </Pressable>
        );
      })}
    </View>
  );
}

export function MobileShell(props: {
  active: MobileTab;
  onSelect: (tab: MobileTab) => void;
  badges?: Partial<Record<MobileTab, number>>;
  children: JSX.Element;
}) {
  effect(() => {
    activeMobileTab.set(props.active);
  });
  return (
    <View style={{ flex: 1, backgroundColor: palette.bg, minHeight: 0 }}>
      <View style={{ flex: 1, minHeight: 0, paddingBottom: 84 }}>{props.children}</View>
      <MobileTabBar active={props.active} onSelect={props.onSelect} badges={props.badges} />
      {mobileDrawerOpen() ? (
        <MobileDrawer active={props.active} onSelect={props.onSelect} badges={props.badges} />
      ) : null}
    </View>
  );
}

export function MobileHeader(props: {
  onBell?: () => void;
  device?: string;
  children?: JSX.Element;
}) {
  return <MobileAppBar device={props.device} onBell={props.onBell} />;
}

export function MobileTitle(props: {
  title: string;
  meta?: string;
  metaTone?: "green" | "muted";
}) {
  return (
    <View style={{ paddingHorizontal: 18, paddingTop: 14, paddingBottom: 10, gap: 5 }}>
      <T
        style={{
          fontFamily: displayFamily,
          fontSize: 28,
          lineHeight: 32,
          fontWeight: 600,
          letterSpacing: -0.3,
          color: palette.text,
        }}
      >
        {props.title}
      </T>
      {props.meta ? (
        <View style={{ flexDirection: "row", alignItems: "center", gap: 6 }}>
          {props.metaTone === "green" ? <StatusDot color={palette.green} size={6} /> : null}
          <T style={{ fontSize: 13.5, color: palette.text2 }}>{props.meta}</T>
        </View>
      ) : null}
    </View>
  );
}

export function MobileHeaderBar(props: {
  title: string;
  onBack?: () => void;
  right?: JSX.Element;
  subtitle?: string;
}) {
  return (
    <View
      style={{
        minHeight: 52,
        paddingVertical: 4,
        paddingHorizontal: 12,
        flexDirection: "row",
        alignItems: "center",
        gap: 8,
        borderBottomWidth: 1,
        borderBottomColor: palette.line,
      }}
    >
      {props.onBack ? (
        <Pressable
          role="button"
          label="返回"
          onPress={props.onBack}
          style={{
            width: 44,
            height: 44,
            minWidth: 44,
            minHeight: 44,
            borderRadius: 10,
            alignItems: "center",
            justifyContent: "center",
          }}
          hoverStyle={{ backgroundColor: palette.surface2 }}
        >
          <Icon name="chevron-left" size={20} color={palette.text2} />
        </Pressable>
      ) : null}
      <View style={{ flex: 1, minWidth: 0 }}>
        <T style={{ fontSize: 14, fontWeight: 600 }} numberOfLines={1}>
          {props.title}
        </T>
        {props.subtitle ? (
          <T style={{ fontSize: 10.5, color: palette.text3 }} numberOfLines={1}>
            {props.subtitle}
          </T>
        ) : null}
      </View>
      <View style={{ flexDirection: "row", alignItems: "center", gap: 4 }}>{props.right}</View>
    </View>
  );
}
