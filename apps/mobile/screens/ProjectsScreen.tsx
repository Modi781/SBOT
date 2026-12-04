import { Scroll, Text, View } from "nsh";
import {
  BrandHeader,
  Button,
  Card,
  EmptyState,
  Icon,
  PageHeader,
  StatCard,
  captionSize,
  color,
  isWide,
  pagePadding,
  palette,
  smallSize,
  space,
} from "../components/ui";

/**
 * Project spaces are an M2 capability. The screen keeps the navigation and
 * visual language complete without inventing project data the daemon cannot
 * persist yet.
 */
export function ProjectsScreen(props: { onOpenTasks: () => void; onNewTask: () => void }) {
  const wide = isWide();
  return (
    <View testID="projects-screen" style={{ flex: 1, backgroundColor: palette.bg }}>
      <BrandHeader device="本机" />
      <PageHeader
        title="项目"
        subtitle="按目标组织任务、预算与交付物 · M2"
        live={!wide}
      />
      <Scroll style={{ flex: 1 }}>
        <View
          style={{
            width: "100%",
            maxWidth: wide ? 760 : undefined,
            alignSelf: "center",
            paddingHorizontal: pagePadding(wide),
            paddingBottom: wide ? 30 : 104,
            gap: wide ? space.sm : space.md,
          }}
        >
          <View style={{ flexDirection: "row", gap: space.sm }}>
            <StatCard value={0} label="进行中" tone={palette.green} />
            <StatCard value={0} label="待决策" tone={palette.accent} />
            <StatCard value={0} label="已完成" />
          </View>

          <Card tone="accent">
            <View style={{ flexDirection: "row", alignItems: "center", gap: 10 }}>
              <Icon name="folder" size={wide ? 18 : 22} color={palette.accent} />
              <Text style={{ flex: 1, fontSize: smallSize(wide) + 1, fontWeight: 600, color: palette.text }}>
                项目空间将在 M2 开放
              </Text>
            </View>
            <Text
              style={{
                fontSize: smallSize(wide),
                lineHeight: smallSize(wide) + 6,
                color: palette.text2,
              }}
            >
              当前版本已支持收件箱、任务、审批、回执和设备。项目会把多个任务、预算、成员与交付物组织到同一个目标下；
              在它完成前，任务页已经能覆盖完整的执行与审批闭环。
            </Text>
          </Card>

          <EmptyState
            title="还没有项目"
            detail="M2 将支持项目级自治、共享上下文和批量交付。现在可以先把工作作为任务执行。"
            action={
              <View style={{ flexDirection: "row", gap: space.sm }}>
                <Button label="查看任务" onPress={props.onOpenTasks} />
                <Button label="新建任务" kind="primary" onPress={props.onNewTask} />
              </View>
            }
          />

          <Card tone="quiet">
            <Text style={{ fontSize: captionSize(wide), color: palette.text3, lineHeight: captionSize(wide) + 5 }}>
              设计稿中的项目卡会显示进度、成员、交付时间与预算；这些字段需要项目聚合与归属数据，当前 daemon
              尚未提供，因此不做假数据填充。
            </Text>
          </Card>
        </View>
      </Scroll>
    </View>
  );
}
