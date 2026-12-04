import { Text, View } from "nsh";
import type { Task } from "../lib/types";
import { formatAgo, stateColor, stateLabel } from "../lib/labels";
import { fontSize, palette, radius, space } from "../theme";
import { Badge, Pressable } from "./ui";

export function TaskRow(props: { task: Task; onPress: () => void; testID?: string }) {
  return (
    <Pressable
      testID={props.testID ?? `task-row-${props.task.id}`}
      label={`打开任务：${props.task.title}`}
      onPress={props.onPress}
      style={{
        flexDirection: "row",
        alignItems: "center",
        gap: space.md,
        padding: space.md,
        borderRadius: radius.md,
        backgroundColor: palette.surface,
        borderWidth: 1,
        borderColor: palette.line,
      }}
    >
      <View style={{ flex: 1, minWidth: 0, gap: 4 }}>
        <Text
          style={{
            fontSize: fontSize.body + 1,
            fontWeight: 600,
            color: palette.text,
            numberOfLines: 2,
          }}
        >
          {props.task.title}
        </Text>
        <View style={{ flexDirection: "row", alignItems: "center", gap: space.sm }}>
          <Badge
            text={stateLabel(props.task.state)}
            color={stateColor(props.task.state)}
            background={palette.surface3}
          />
          <Text style={{ fontSize: fontSize.caption, color: palette.text3 }}>
            {formatAgo(props.task.created_at)}
          </Text>
        </View>
      </View>
      <Text style={{ fontSize: 18, color: palette.text3 }}>›</Text>
    </Pressable>
  );
}
