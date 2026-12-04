import { Scroll, Text, View, signal } from "nsh";
import { ApprovalCard } from "../components/ApprovalCard";
import { Button, EmptyState, ErrorState, LoadingState, ScreenHeader } from "../components/ui";
import { RpcError, type RpcClient } from "../lib/rpc";
import { usePolling } from "../lib/poll";
import type { Approval, ApprovalListResult } from "../lib/types";
import { fontSize, palette, space } from "../theme";

export function ApprovalsScreen(props: {
  rpc: RpcClient;
  onAuthRequired: () => void;
}) {
  const approvals = signal<Approval[]>([]);
  const loading = signal(true);
  const loaded = signal(false);
  const error = signal<string | null>(null);
  let inFlight = false;

  async function load() {
    if (inFlight) return;
    inFlight = true;
    if (!loaded()) loading.set(true);
    try {
      const result = await props.rpc.call<ApprovalListResult>("approval.list", {
        state: "pending",
        limit: 50,
      });
      approvals.set(result.approvals ?? []);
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

  return (
    <View testID="approvals-screen" style={{ flex: 1, backgroundColor: palette.bg }}>
      <ScreenHeader
        title="审批"
        subtitle={`${approvals().length} 个待处理请求`}
        right={<Button label="刷新" compact onPress={() => void load()} testID="approvals-refresh" />}
      />
      <Scroll style={{ flex: 1 }}>
        <View style={{ padding: space.lg, gap: space.md }}>
          <View
            style={{
              padding: space.md,
              borderRadius: space.sm,
              backgroundColor: palette.surface2,
              borderWidth: 1,
              borderColor: palette.line,
            }}
          >
            <Text style={{ fontSize: fontSize.caption + 1, color: palette.text2 }}>
              R2 动作可在此批准或拒绝；R3 动作还需要桌面控制台显示的 6 位二次确认码。审批过期后会自动拒绝。
            </Text>
          </View>

          {loading() && !loaded() ? <LoadingState /> : null}
          {error() && !loaded() ? <ErrorState message={error()!} onRetry={() => void load()} /> : null}
          {error() && loaded() ? (
            <Text style={{ fontSize: fontSize.caption + 1, color: palette.red }}>{error()}</Text>
          ) : null}

          {loaded() && approvals().length === 0 ? (
            <EmptyState
              title="没有待审批请求"
              detail="新的 R2/R3 动作会出现在这里。你可以在任务详情中查看已完成的审批。"
            />
          ) : null}

          {approvals().map((approval) => (
            <ApprovalCard
              approval={approval}
              rpc={props.rpc}
              onChanged={() => void load()}
              onAuthRequired={props.onAuthRequired}
              showTaskLink
            />
          ))}
        </View>
      </Scroll>
    </View>
  );
}
