// Platform shells: the desktop cockpit chrome and the phone remote-control
// chrome. Screens only render their content; navigation and status live here.

import { View, type JSX, windowSize } from "nsh";
import { Tooltip } from "nsh/base";
import { Icon, type IconName } from "./icons";
import { Avatar, IconButton, Mono, Pressable, StatusDot, T } from "./design";
import { fontFamily, fontSize, palette, radius, space } from "../theme";

export type DesktopTab =
  | "bots"
  | "inbox"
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

const desktopRail: { id: DesktopTab; label: string; icon: IconName; badge?: "inbox" | "tasks" }[] = [
  { id: "bots", label: "Bot 对话", icon: "message-square" },
  { id: "inbox", label: "收件箱", icon: "inbox", badge: "inbox" },
  { id: "projects", label: "项目", icon: "folder" },
  { id: "tasks", label: "任务", icon: "list-checks", badge: "tasks" },
];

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
        <T style={{ fontSize: fontSize.caption, fontWeight: 600, color: palette.text }}>{label}</T>
        {detail ? (
          <T style={{ fontSize: fontSize.micro, color: palette.text3 }} numberOfLines={1}>
            {detail}
          </T>
        ) : null}
      </View>
    </Tooltip>
  );
}

function RailBadge(props: { count: number }) {
  return (
    <View
      style={{
        position: "absolute",
        top: 3,
        right: 3,
        minWidth: 15,
        height: 15,
        borderRadius: 8,
        paddingHorizontal: 3,
        backgroundColor: palette.accent,
        borderWidth: 2,
        borderColor: palette.surface,
        alignItems: "center",
        justifyContent: "center",
      }}
    >
      <T style={{ fontSize: 8, fontWeight: 700, color: palette.accentInk }}>
        {props.count > 99 ? "99+" : String(props.count)}
      </T>
    </View>
  );
}

function RailItem(props: {
  testID: string;
  label: string;
  detail?: string;
  icon: IconName;
  active: boolean;
  badge?: number;
  dot?: boolean;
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
        minHeight: 40,
        minWidth: 40,
        width: 40,
        height: 40,
        position: "relative",
        borderRadius: 9,
        alignItems: "center",
        justifyContent: "center",
        backgroundColor: props.active ? palette.surface3 : "transparent",
      }}
      hoverStyle={{ backgroundColor: props.active ? palette.surface3 : palette.surface2 }}
    >
      <Icon name={props.icon} size={18} color={props.active ? palette.accent : palette.text2} />
      {props.badge && props.badge > 0 ? <RailBadge count={props.badge} /> : null}
      {props.dot ? (
        <View
          style={{
            position: "absolute",
            right: 7,
            bottom: 7,
            width: 7,
            height: 7,
            borderRadius: 4,
            backgroundColor: palette.green,
            borderWidth: 2,
            borderColor: palette.surface,
          }}
        />
      ) : null}
    </Pressable>
  );
}

export function isDesktopLayout() {
  return windowSize().width >= 960;
}

function TopBar(props: {
  onRemote: () => void;
  onNewTask: () => void;
  running: number;
  needsYou: number;
  model?: string;
  daemonUrl: string;
  tunnelReady: boolean;
}) {
  return (
    <View
      style={{
        height: 56,
        flexDirection: "row",
        alignItems: "center",
        gap: 14,
        paddingHorizontal: 20,
        backgroundColor: palette.bg,
        borderBottomWidth: 1,
        borderBottomColor: palette.line,
      }}
    >
      <View
        style={{
          width: 26,
          height: 26,
          borderRadius: 7,
          backgroundColor: palette.accent,
          alignItems: "center",
          justifyContent: "center",
        }}
      >
        <Icon name="hexagon" size={14} color={palette.accentInk} />
      </View>
      <Pressable
        role="button"
        label="切换工作区"
        style={{
          minHeight: 0,
          minWidth: 0,
          height: 26,
          flexDirection: "row",
          alignItems: "center",
          gap: 6,
          paddingHorizontal: 8,
          backgroundColor: palette.surface,
          borderRadius: 7,
        }}
      >
        <T style={{ fontSize: 13, fontWeight: 500 }}>个人工作区</T>
        <Icon name="chevron-down" size={13} color={palette.text3} />
      </Pressable>
      <View
        tooltip={railTip(
          "Agent 状态",
          `${props.model ? `模型 ${props.model} · ` : ""}${props.tunnelReady ? "TLS 已连接" : "仅本机"} · ${props.daemonUrl}`,
          "bottom",
        )}
        style={{
          height: 23,
          flexDirection: "row",
          alignItems: "center",
          gap: 7,
          paddingHorizontal: 9,
          borderRadius: 7,
          backgroundColor: palette.greenSoft,
          borderWidth: 1,
          borderColor: "#1D3A2C",
        }}
      >
        <StatusDot color={palette.green} size={6} />
        <T style={{ fontSize: 11, fontWeight: 500, color: palette.green }}>
          {`Agent 在线 · ${props.running} 运行中`}
        </T>
      </View>
      <View style={{ flex: 1 }} />
      <Pressable
        role="button"
        label="快速指令"
        testID="top-quick"
        onPress={props.onNewTask}
        style={{
          width: 320,
          height: 32,
          flexShrink: 1,
          minWidth: 180,
          flexDirection: "row",
          alignItems: "center",
          gap: 8,
          paddingHorizontal: 10,
          backgroundColor: palette.surface,
          borderRadius: 8,
          borderWidth: 1,
          borderColor: palette.line,
        }}
      >
        <Icon name="search" size={14} color={palette.text3} />
        <T style={{ flex: 1, fontSize: 12, color: palette.text3 }} numberOfLines={1}>
          快速指令、任务或 @设备
        </T>
        <View
          style={{
            backgroundColor: palette.surface3,
            borderRadius: radius.xs,
            paddingHorizontal: 5,
            paddingVertical: 2,
          }}
        >
          <Mono style={{ fontSize: 10, color: palette.text3 }}>⌘K</Mono>
        </View>
      </Pressable>
      <Pressable
        role="button"
        label="打开远程控制配对"
        testID="top-remote"
        onPress={props.onRemote}
        style={{
          minHeight: 0,
          minWidth: 0,
          height: 27,
          flexDirection: "row",
          alignItems: "center",
          gap: 7,
          paddingHorizontal: 10,
          borderRadius: 7,
          borderWidth: 1,
          borderColor: palette.lineStrong,
        }}
      >
        <Icon name="smartphone" size={14} color={palette.accent} />
        <T style={{ fontSize: 12, fontWeight: 500 }}>远程控制</T>
        <StatusDot color={palette.green} />
      </Pressable>
      <View style={{ minWidth: 32, height: 32, justifyContent: "center", alignItems: "center" }}>
        <IconButton icon="bell" label={`通知 ${props.needsYou} 项`} />
        {props.needsYou > 0 ? (
          <StatusDot
            color={palette.accent}
            style={{ position: "absolute", top: 5, right: 5 }}
          />
        ) : null}
      </View>
      <Avatar initial="M" size={32} />
    </View>
  );
}

function NavRail(props: {
  active: DesktopTab;
  onSelect: (tab: DesktopTab) => void;
  inboxCount: number;
  taskCount: number;
  devicesOnline: number;
  todayCost: string;
  tunnelReady: boolean;
  daemonUrl: string;
}) {
  return (
    <View
      testID="desktop-rail"
      style={{
        width: 64,
        flexShrink: 0,
        backgroundColor: palette.surface,
        borderRightWidth: 1,
        borderRightColor: palette.line,
        paddingHorizontal: 12,
        paddingVertical: 14,
        gap: 6,
        alignItems: "center",
      }}
    >
      {desktopRail.map((item) => (
        <RailItem
          key={item.id}
          testID={`nav-${item.id}`}
          label={item.label}
          icon={item.icon}
          active={props.active === item.id}
          badge={
            item.badge === "inbox"
              ? props.inboxCount
              : item.badge === "tasks"
                ? props.taskCount
                : undefined
          }
          onPress={() => props.onSelect(item.id)}
        />
      ))}
      <View style={{ flex: 1 }} />
      <RailItem
        testID="nav-device-status"
        label="本机设备"
        detail={`${props.devicesOnline} 台在线 · 今日 ${props.todayCost} · ${props.tunnelReady ? "隧道已连接" : "仅本机"} · ${props.daemonUrl}`}
        icon="monitor"
        active={false}
        dot
        onPress={() => props.onSelect("devices")}
      />
      <RailItem
        testID="nav-settings"
        label="设置"
        detail="模型、信道、设备与工作区工具"
        icon="settings"
        active={isDesktopSettingsArea(props.active)}
        onPress={() => props.onSelect("settings")}
      />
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
    <View style={{ flex: 1, backgroundColor: palette.bg }}>
      <TopBar
        onRemote={props.onRemote}
        onNewTask={() => props.onSelect("new")}
        running={props.running}
        needsYou={props.needsYou}
        model={props.model}
        daemonUrl={props.daemonUrl}
        tunnelReady={props.tunnelReady}
      />
      <View style={{ flex: 1, flexDirection: "row" }}>
        <NavRail
          active={props.active}
          onSelect={props.onSelect}
          inboxCount={props.inboxCount}
          taskCount={props.taskCount}
          devicesOnline={props.devicesOnline}
          todayCost={props.todayCost}
          tunnelReady={props.tunnelReady}
          daemonUrl={props.daemonUrl}
        />
        <View style={{ flex: 1, minWidth: 0 }}>{props.children}</View>
      </View>
    </View>
  );
}

function PhoneStatusBar() {
  const now = new Date();
  const time = `${now.getHours()}:${String(now.getMinutes()).padStart(2, "0")}`;
  return (
    <View
      style={{
        height: 52,
        paddingHorizontal: 24,
        flexDirection: "row",
        alignItems: "center",
        justifyContent: "space-between",
      }}
    >
      <T style={{ fontSize: 13, fontWeight: 600, color: palette.text }}>{time}</T>
      <View style={{ flexDirection: "row", alignItems: "center", gap: 5 }}>
        <Icon name="signal" size={14} color={palette.text} />
        <Icon name="wifi" size={14} color={palette.text} />
        <Icon name="battery-full" size={14} color={palette.text} />
      </View>
    </View>
  );
}

export type MobileTab = "inbox" | "projects" | "tasks" | "devices" | "me";

const mobileTabs: { id: MobileTab; label: string; icon: IconName }[] = [
  { id: "inbox", label: "收件箱", icon: "inbox" },
  { id: "projects", label: "项目", icon: "folder" },
  { id: "tasks", label: "任务", icon: "list-checks" },
  { id: "devices", label: "设备", icon: "monitor-smartphone" },
  { id: "me", label: "我", icon: "user-round" },
];

export function MobileTabBar(props: {
  active: MobileTab;
  onSelect: (tab: MobileTab) => void;
  badges?: Partial<Record<MobileTab, number>>;
}) {
  return (
    <View
      style={{
        paddingHorizontal: 16,
        paddingTop: 8,
        paddingBottom: 14,
      }}
    >
      <View
        testID="tab-bar"
        style={{
          height: 56,
          backgroundColor: "#14171BF2",
          borderRadius: 28,
          padding: 6,
          flexDirection: "row",
          alignItems: "center",
          boxShadow: "0 8px 24px #00000099",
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
                height: 44,
                minHeight: 44,
                borderRadius: 22,
                backgroundColor: active ? palette.surface3 : "transparent",
                alignItems: "center",
                justifyContent: "center",
                gap: 2,
              }}
            >
              <View>
                <Icon name={item.icon} size={18} color={active ? palette.accent : palette.text2} />
                {badge > 0 ? (
                  <View
                    style={{
                      position: "absolute",
                      top: -3,
                      right: -8,
                      minWidth: 13,
                      height: 13,
                      borderRadius: 7,
                      paddingHorizontal: 3,
                      backgroundColor: palette.red,
                      alignItems: "center",
                      justifyContent: "center",
                    }}
                  >
                    <T style={{ fontSize: 8, fontWeight: 600, color: "#FFFFFF" }}>
                      {badge > 9 ? "9+" : String(badge)}
                    </T>
                  </View>
                ) : null}
              </View>
              <T
                style={{
                  fontSize: fontSize.micro,
                  fontWeight: active ? 600 : 400,
                  color: active ? palette.accent : palette.text2,
                }}
              >
                {item.label}
              </T>
            </Pressable>
          );
        })}
      </View>
    </View>
  );
}

export function MobileShell(props: {
  active: MobileTab;
  onSelect: (tab: MobileTab) => void;
  badges?: Partial<Record<MobileTab, number>>;
  children: JSX.Element;
}) {
  return (
    <View style={{ flex: 1, backgroundColor: palette.bg }}>
      <PhoneStatusBar />
      <View
        style={{
          width: 121,
          height: 27,
          borderRadius: 14,
          backgroundColor: "#000000",
          borderWidth: 1,
          borderColor: "#202329",
          position: "absolute",
          top: 9,
          alignSelf: "center",
        }}
      />
      <View style={{ flex: 1, minHeight: 0, paddingBottom: 82 }}>{props.children}</View>
      <View
        style={{
          position: "absolute",
          left: 0,
          right: 0,
          bottom: 0,
          paddingBottom: "env(safe-area-inset-bottom, 0px)",
        }}
      >
        <MobileTabBar active={props.active} onSelect={props.onSelect} badges={props.badges} />
      </View>
    </View>
  );
}

export function MobileHeader(props: {
  onBell?: () => void;
  device?: string;
  children?: JSX.Element;
}) {
  return (
    <View
      style={{
        height: 44,
        paddingHorizontal: 20,
        flexDirection: "row",
        alignItems: "center",
        justifyContent: "space-between",
      }}
    >
      <View style={{ flexDirection: "row", alignItems: "center", gap: 7 }}>
        <View
          style={{
            width: 22,
            height: 22,
            borderRadius: 6,
            backgroundColor: palette.accent,
            alignItems: "center",
            justifyContent: "center",
          }}
        >
          <Icon name="hexagon" size={12} color={palette.accentInk} />
        </View>
        <T style={{ fontSize: fontSize.wordmark, fontWeight: 700, letterSpacing: 0.3 }}>SBOT</T>
      </View>
      <View style={{ flexDirection: "row", alignItems: "center", gap: 8 }}>
        {props.device ? (
          <View
            style={{
              flexDirection: "row",
              alignItems: "center",
              gap: 5,
              backgroundColor: palette.surface2,
              borderRadius: 6,
              paddingHorizontal: 8,
              paddingVertical: 4,
            }}
          >
            <Icon name="monitor" size={11} color={palette.text3} />
            <T style={{ fontSize: fontSize.label, color: palette.text2 }}>{props.device}</T>
            <Icon name="chevron-down" size={10} color={palette.text3} />
          </View>
        ) : null}
        <Pressable
          role="button"
          label="通知"
          onPress={props.onBell}
          style={{
            width: 26,
            height: 26,
            minWidth: 26,
            minHeight: 26,
            borderRadius: 6,
            alignItems: "center",
            justifyContent: "center",
          }}
        >
          <Icon name="bell" size={15} color={palette.text2} />
        </Pressable>
      </View>
    </View>
  );
}

export function MobileTitle(props: {
  title: string;
  meta?: string;
  metaTone?: "green" | "muted";
}) {
  return (
    <View style={{ paddingHorizontal: 20, paddingTop: 8, gap: 5 }}>
      <T style={{ fontSize: fontSize.screen, fontWeight: 600, letterSpacing: -0.5, color: palette.text }}>
        {props.title}
      </T>
      {props.meta ? (
        <View style={{ flexDirection: "row", alignItems: "center", gap: 6 }}>
          {props.metaTone === "green" ? <StatusDot color={palette.green} /> : null}
          <T style={{ fontSize: fontSize.body, color: palette.text2 }}>{props.meta}</T>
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
        height: 44,
        paddingHorizontal: 20,
        flexDirection: "row",
        alignItems: "center",
        gap: 10,
      }}
    >
      {props.onBack ? (
        <IconButton
          icon="chevron-left"
          label="返回"
          onPress={props.onBack}
          style={{ marginLeft: -6 }}
        />
      ) : null}
      <View style={{ flex: 1 }}>
        <T style={{ fontSize: fontSize.card, fontWeight: 600 }}>{props.title}</T>
        {props.subtitle ? (
          <T style={{ fontSize: fontSize.micro, color: palette.text3 }}>{props.subtitle}</T>
        ) : null}
      </View>
      {props.right}
    </View>
  );
}
