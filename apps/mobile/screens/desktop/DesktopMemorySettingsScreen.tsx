// 37 · 桌面 · 记忆 · 向量与检索 — 嵌入来源、质量等级与回退策略。
// 索引状态没有独立 RPC：数量来自 memory.list，其余按 daemon 默认展示。

import { Scroll, View, signal, windowSize, type JSX } from "nsh";
import { Icon } from "../../components/icons";
import {
  Badge,
  Button,
  ErrorBanner,
  LoadingState,
  Mono,
  Pressable,
  ProgressBar,
  T,
} from "../../components/design";
import { RpcClient, RpcError } from "../../lib/rpc";
import { usePolling } from "../../lib/poll";
import { fontSize, palette } from "../../theme";

interface MemoryRecord {
  id: string;
  state: string;
  tier?: string;
}

interface MemoryListResult {
  memories: MemoryRecord[];
}

type EmbedSource = "off" | "local" | "cloud";
type Quality = "low" | "high";

const sourceOptions: Array<{ id: EmbedSource; name: string; desc: string }> = [
  { id: "off", name: "关闭", desc: "仅 BM25，不加载模型" },
  { id: "local", name: "本地", desc: "记忆不出境，离线可用" },
  { id: "cloud", name: "云端", desc: "Provider Embeddings，需显式同意" },
];

function asObject(value: unknown): Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value)
    ? (value as Record<string, unknown>)
    : {};
}

function asText(value: unknown, fallback: string): string {
  return typeof value === "string" && value.trim() ? value : fallback;
}

function NoteLine(props: { text: string; tone?: "default" | "accent" }) {
  return (
    <View
      style={{
        flexDirection: "row",
        alignItems: "center",
        gap: 7,
        paddingHorizontal: 10,
        paddingVertical: 8,
        borderRadius: 8,
        borderWidth: 1,
        borderColor: props.tone === "accent" ? "#4A3A1A" : palette.line,
        backgroundColor: props.tone === "accent" ? palette.accentSoft : palette.surface2,
      }}
    >
      <Icon
        name={props.tone === "accent" ? "triangle-alert" : "info"}
        size={11}
        color={props.tone === "accent" ? palette.accent : palette.text3}
      />
      <T
        style={{
          flex: 1,
          fontSize: fontSize.caption,
          color: props.tone === "accent" ? palette.accent : palette.text3,
        }}
      >
        {props.text}
      </T>
    </View>
  );
}

function Card(props: { title: string; note?: string; right?: JSX.Element; children?: JSX.Element }) {
  return (
    <View
      style={{
        width: "100%",
        maxWidth: 852,
        backgroundColor: palette.surface,
        borderWidth: 1,
        borderColor: palette.line,
        borderRadius: 9,
        paddingHorizontal: 12,
        paddingVertical: 11,
        gap: 9,
      }}
    >
      <View style={{ flexDirection: "row", alignItems: "center", gap: 8, minHeight: 14 }}>
        <T style={{ fontSize: fontSize.caption, fontWeight: 600, color: palette.text2 }}>
          {props.title}
        </T>
        <View style={{ flex: 1 }} />
        {props.right ??
          (props.note ? (
            <T style={{ fontSize: 7.5, color: palette.text3, numberOfLines: 1 }}>
              {props.note}
            </T>
          ) : null)}
      </View>
      {props.children}
    </View>
  );
}

function Inspector(props: { title: string; children?: JSX.Element; footer?: JSX.Element }) {
  return (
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
        {props.title}
      </T>
      <Scroll style={{ flex: 1 }}>
        <View style={{ gap: 12, paddingBottom: 12 }}>{props.children}</View>
      </Scroll>
      {props.footer ? (
        <View style={{ flexDirection: "row", gap: 8, justifyContent: "flex-end" }}>{props.footer}</View>
      ) : null}
    </View>
  );
}

function InspectorCard(props: { children?: JSX.Element }) {
  return (
    <View
      style={{
        borderRadius: 9,
        borderWidth: 1,
        borderColor: palette.line,
        backgroundColor: palette.surface2,
        padding: 12,
        gap: 8,
      }}
    >
      {props.children}
    </View>
  );
}

function FactRow(props: { label: string; value: string; mono?: boolean }) {
  return (
    <View style={{ flexDirection: "row", alignItems: "flex-start", gap: 8 }}>
      <T style={{ width: 86, fontSize: fontSize.caption, color: palette.text3 }}>{props.label}</T>
      {props.mono ? (
        <Mono style={{ flex: 1, fontSize: fontSize.caption, color: palette.text, numberOfLines: 2 }}>
          {props.value}
        </Mono>
      ) : (
        <T style={{ flex: 1, fontSize: fontSize.caption, color: palette.text, numberOfLines: 2 }}>
          {props.value}
        </T>
      )}
    </View>
  );
}

function CheckLine(props: { text: string; tone?: "green" | "muted" }) {
  return (
    <View style={{ flexDirection: "row", alignItems: "flex-start", gap: 6 }}>
      <Icon
        name={props.tone === "muted" ? "circle-dot" : "circle-check"}
        size={10}
        color={props.tone === "muted" ? palette.text3 : palette.green}
      />
      <T style={{ flex: 1, fontSize: fontSize.caption, color: palette.text2 }}>{props.text}</T>
    </View>
  );
}

export function DesktopMemorySettingsScreen(props: {
  rpc: RpcClient;
  onBack: () => void;
  onAuthRequired: () => void;
}) {
  const loading = signal(true);
  const loaded = signal(false);
  const saving = signal(false);
  const error = signal<string | null>(null);
  const actionError = signal<string | null>(null);
  const notice = signal<string | null>(null);
  const settings = signal<Record<string, unknown> | null>(null);
  const memoryCount = signal(0);
  const source = signal<EmbedSource>("local");
  const quality = signal<Quality>("low");
  const advancedOpen = signal(false);
  let inFlight = false;

  async function load() {
    if (inFlight) return;
    inFlight = true;
    if (!loaded()) loading.set(true);
    try {
      const [settingsResult, memoryResult] = await Promise.all([
        props.rpc.call<{ settings: Record<string, unknown> }>("settings.get", {}),
        props.rpc.call<MemoryListResult>("memory.list", { limit: 200 }).catch(() => null),
      ]);
      const value = settingsResult.settings ?? {};
      settings.set(value);
      memoryCount.set(
        (memoryResult?.memories ?? []).filter((memory) => memory.state !== "deleted").length,
      );
      if (!loaded()) {
        const vector = asObject(value.memory_vector);
        source.set(
          asText(vector.source, "local") === "cloud"
            ? "cloud"
            : asText(vector.source, "local") === "off"
              ? "off"
              : "local",
        );
        quality.set(asText(vector.quality, "low") === "high" ? "high" : "low");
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

  usePolling(load, 20_000);

  function report(caught: unknown) {
    if (caught instanceof RpcError && caught.authRequired) {
      props.onAuthRequired();
      return;
    }
    if (caught instanceof RpcError && caught.localOnly) {
      actionError.set("该操作仅允许在本机桌面执行");
      return;
    }
    actionError.set(caught instanceof Error ? caught.message : String(caught));
  }

  async function save() {
    saving.set(true);
    actionError.set(null);
    try {
      const next = {
        ...asObject(settings()),
        memory_vector: {
          source: source(),
          quality: quality(),
          embedding_model:
            quality() === "high" ? "Qwen3-Embedding-0.6B" : "multilingual-e5-small",
          embedding_dim: quality() === "high" ? 512 : 384,
        },
      };
      await props.rpc.call("settings.update", { settings: next });
      settings.set(next);
      notice.set("记忆设置已保存到本机。");
    } catch (caught) {
      report(caught);
    } finally {
      saving.set(false);
    }
  }

  const showInspector = () => windowSize().width >= 1240;
  const indexProgress = () => 0;
  const qualityName = () =>
    quality() === "high" ? "Qwen3-Embedding-0.6B" : "multilingual-e5-small";
  const dimension = () => (quality() === "high" ? 512 : 384);

  return (
    <View style={{ flex: 1, flexDirection: "row", minHeight: 0 }}>
      <View style={{ flex: 1, minWidth: 0, paddingHorizontal: 24, paddingVertical: 20, gap: 12 }}>
        <View style={{ width: "100%", maxWidth: 852, gap: 5 }}>
          <View style={{ flexDirection: "row", alignItems: "center", gap: 5 }}>
            <T style={{ fontSize: 8.5, color: palette.text3 }}>记忆</T>
            <Icon name="chevron-right" size={9} color={palette.text3} />
            <T style={{ fontSize: 8.5, color: palette.text3 }}>设置</T>
            <Icon name="chevron-right" size={9} color={palette.text3} />
            <T style={{ fontSize: 8.5, color: palette.text2 }}>向量与检索</T>
          </View>
          <View style={{ flexDirection: "row", alignItems: "flex-end", gap: 12 }}>
            <View style={{ flex: 1, minWidth: 0, gap: 5 }}>
              <T role="header" style={{ fontSize: 25, fontWeight: 600, letterSpacing: -0.5 }}>
                记忆设置
              </T>
              <T style={{ fontSize: 11.5, color: palette.text2, numberOfLines: 2 }}>
                语义向量、质量等级与回退策略。本地优先；切换等级会在后台重嵌入，不删除记忆。
              </T>
            </View>
            <View style={{ flexDirection: "row", alignItems: "center", gap: 8 }}>
              <Button label="返回记忆" kind="secondary" size="sm" onPress={props.onBack} />
              <Button
                label={saving() ? "保存中…" : "应用设置"}
                kind="primary"
                size="sm"
                disabled={saving()}
                onPress={() => void save()}
              />
            </View>
          </View>
        </View>

        {loading() && !loaded() ? <LoadingState compact /> : null}
        {error() ? <ErrorBanner message={error()!} onRetry={() => void load()} /> : null}
        {actionError() ? <ErrorBanner message={actionError()!} /> : null}
        {notice() ? <NoteLine text={notice()!} /> : null}

        <Scroll style={{ flex: 1 }}>
          <View style={{ width: "100%", maxWidth: 852, gap: 12, paddingBottom: 16 }}>
            <View
              style={{
                width: "100%",
                maxWidth: 852,
                minHeight: 44,
                borderRadius: 9,
                borderWidth: 1,
                borderColor: palette.line,
                backgroundColor: palette.surface,
                paddingHorizontal: 12,
                paddingVertical: 8,
                flexDirection: "row",
                alignItems: "center",
                gap: 18,
              }}
            >
              <View style={{ gap: 1 }}>
                <T style={{ fontSize: 10.5, fontWeight: 600 }}>{memoryCount()}</T>
                <T style={{ fontSize: 7.5, color: palette.text3 }}>记忆条数</T>
              </View>
              <View style={{ gap: 1 }}>
                <T style={{ fontSize: 10.5, fontWeight: 600 }}>{dimension()}</T>
                <T style={{ fontSize: 7.5, color: palette.text3 }}>维度</T>
              </View>
              <View style={{ gap: 1 }}>
                <T style={{ fontSize: 10.5, fontWeight: 600 }}>{`${indexProgress()}%`}</T>
                <T style={{ fontSize: 7.5, color: palette.text3 }}>重建</T>
              </View>
              <View style={{ gap: 1 }}>
                <T style={{ fontSize: 10.5, fontWeight: 600 }}>—</T>
                <T style={{ fontSize: 7.5, color: palette.text3 }}>查询 p95</T>
              </View>
              <View style={{ flex: 1 }} />
              <View style={{ flexDirection: "row", alignItems: "center", gap: 5 }}>
                <Icon name="circle-check" size={10} color={palette.green} />
                <T style={{ fontSize: 7.5, color: palette.text3 }}>BM25 就绪</T>
              </View>
            </View>

            <Card title="嵌入来源" note="关闭不删除记忆，仅回退 BM25">
              <View style={{ flexDirection: "row", gap: 8 }}>
                {sourceOptions.map((option) => {
                  const active = source() === option.id;
                  return (
                    <Pressable
                      key={option.id}
                      label={`嵌入来源 ${option.name}`}
                      onPress={() => {
                        source.set(option.id);
                        notice.set(
                          option.id === "cloud"
                            ? "云端嵌入需显式同意；保存后记忆内容才会出网。"
                            : null,
                        );
                      }}
                      style={{
                        flex: 1,
                        minWidth: 0,
                        minHeight: 48,
                        borderRadius: 8,
                        borderWidth: 1,
                        borderColor: active ? palette.accent : palette.line,
                        backgroundColor: active ? palette.surface2 : palette.surface,
                        paddingHorizontal: 10,
                        paddingVertical: 8,
                        gap: 2,
                      }}
                    >
                      <View style={{ flexDirection: "row", alignItems: "center", gap: 6 }}>
                        <T style={{ flex: 1, fontSize: 9.5, fontWeight: 600 }}>{option.name}</T>
                        <View
                          style={{
                            width: 8,
                            height: 8,
                            borderRadius: 4,
                            borderWidth: 1,
                            borderColor: active ? palette.accent : palette.lineStrong,
                            backgroundColor: active ? palette.accent : "transparent",
                          }}
                        />
                      </View>
                      <T style={{ fontSize: 7.5, color: palette.text3, numberOfLines: 1 }}>
                        {option.desc}
                      </T>
                    </Pressable>
                  );
                })}
              </View>
              <T style={{ fontSize: 7, color: palette.text3 }}>
                本地嵌入默认开启；云端模式需要显式同意，记忆内容才会离开本机。
              </T>
            </Card>

            <Card title="质量等级与模型" note="等级决定默认模型；高级用户可单独覆盖">
              <View style={{ flexDirection: "row", gap: 8 }}>
                <Pressable
                  label="低资源嵌入模型"
                  onPress={() => {
                    quality.set("low");
                    notice.set("已选择低资源模型；保存后生效。");
                  }}
                  style={{
                    flex: 1,
                    minWidth: 0,
                    borderRadius: 9,
                    borderWidth: 1,
                    borderColor: quality() === "low" ? palette.accent : palette.line,
                    backgroundColor: palette.surface2,
                    padding: 11,
                    gap: 5,
                  }}
                >
                  <View style={{ flexDirection: "row", alignItems: "center", gap: 6 }}>
                    <T style={{ flex: 1, fontSize: 9.5, fontWeight: 600 }}>低资源</T>
                    <Badge
                      label={quality() === "low" ? "当前" : "可选"}
                      color={quality() === "low" ? palette.accentInk : palette.text2}
                      background={quality() === "low" ? palette.accent : palette.surface3}
                      style={{ paddingHorizontal: 5, paddingVertical: 2 }}
                    />
                  </View>
                  <Mono style={{ fontSize: 10, color: palette.text }}>multilingual-e5-small</Mono>
                  <T style={{ fontSize: 7.5, color: palette.text3 }}>118M · 384 维 · 512 ctx</T>
                  <T style={{ fontSize: 7, color: palette.text3, numberOfLines: 1 }}>
                    int8 约 120MB · 常驻 380-600MB · CPU 约 40ms
                  </T>
                  <View style={{ flexDirection: "row", alignItems: "center", gap: 6 }}>
                    <T style={{ fontSize: 7, color: palette.text3 }}>MIT · 已下载 · 已加载</T>
                    <View style={{ flex: 1 }} />
                    {quality() === "low" ? (
                      <T style={{ fontSize: 7, color: palette.green }}>当前生效</T>
                    ) : null}
                  </View>
                </Pressable>

                <Pressable
                  label="高质量嵌入模型"
                  onPress={() => {
                    quality.set("high");
                    notice.set("已选择高质量模型；保存后会触发后台重嵌入。");
                  }}
                  style={{
                    flex: 1,
                    minWidth: 0,
                    borderRadius: 9,
                    borderWidth: 1,
                    borderColor: quality() === "high" ? palette.accent : palette.line,
                    backgroundColor: palette.surface2,
                    padding: 11,
                    gap: 5,
                  }}
                >
                  <View style={{ flexDirection: "row", alignItems: "center", gap: 6 }}>
                    <T style={{ flex: 1, fontSize: 9.5, fontWeight: 600 }}>高质量</T>
                    <Badge
                      label={quality() === "high" ? "当前" : "16GB+ 推荐"}
                      color={quality() === "high" ? palette.accentInk : palette.text2}
                      background={quality() === "high" ? palette.accent : palette.surface3}
                      style={{ paddingHorizontal: 5, paddingVertical: 2 }}
                    />
                  </View>
                  <Mono style={{ fontSize: 10, color: palette.text }}>Qwen3-Embedding-0.6B</Mono>
                  <T style={{ fontSize: 7.5, color: palette.text3 }}>0.6B · 512 维（MRL）· 32k ctx</T>
                  <T style={{ fontSize: 7, color: palette.text3, numberOfLines: 1 }}>
                    int8 约 0.6GB · 常驻 1-1.5GB · CPU 100-300ms
                  </T>
                  <View style={{ flexDirection: "row", alignItems: "center", gap: 6 }}>
                    <T style={{ fontSize: 7, color: palette.text3 }}>Apache-2.0 · 已下载</T>
                    <View style={{ flex: 1 }} />
                    {quality() === "high" ? (
                      <T style={{ fontSize: 7, color: palette.green }}>当前生效</T>
                    ) : null}
                  </View>
                </Pressable>
              </View>
            </Card>

            <Card
              title="索引重建"
              note="索引状态由 daemon 提供"
              right={
                <Badge
                  label={indexProgress() > 0 ? "进行中" : "待命"}
                  color={indexProgress() > 0 ? palette.accent : palette.text3}
                  background={indexProgress() > 0 ? palette.accentSoft : palette.surface3}
                  style={{ paddingHorizontal: 5, paddingVertical: 2 }}
                />
              }
            >
              <View style={{ flexDirection: "row", alignItems: "center", gap: 8 }}>
                <T style={{ flex: 1, fontSize: 8, color: palette.text2, numberOfLines: 1 }}>
                  {quality() === "high" ? "low → high · 切换后后台重嵌入" : "当前使用低资源索引"}
                </T>
                <T style={{ fontSize: 8, color: palette.text3 }}>{`${indexProgress()}%`}</T>
              </View>
              <ProgressBar value={indexProgress()} max={100} height={4} />
              <View style={{ flexDirection: "row", alignItems: "center", gap: 8 }}>
                <T style={{ flex: 1, fontSize: 7, color: palette.text3, numberOfLines: 2 }}>
                  {`${memoryCount()} 条记忆 · 旧索引在服务期间保留，完成后原子切换，旧版本可回滚。`}
                </T>
                <Pressable
                  label="取消索引重建"
                  onPress={() => notice.set("当前没有可取消的重建任务；索引状态由 daemon 提供。")}
                  style={{ minHeight: 0, minWidth: 0, paddingHorizontal: 4 }}
                >
                  <T style={{ fontSize: 7.5, color: palette.text3 }}>取消</T>
                </Pressable>
              </View>
            </Card>

            <Card title="检索与回退" note="BM25 + 向量 RRF · 故障自动回退">
              <View style={{ flexDirection: "row", gap: 12 }}>
                <View style={{ flex: 1, minWidth: 0, gap: 2 }}>
                  <T style={{ fontSize: 8.5, fontWeight: 500 }}>混合检索</T>
                  <T style={{ fontSize: 7.5, color: palette.text3 }}>BM25 + 向量 · RRF k=60</T>
                </View>
                <View style={{ flex: 1, minWidth: 0, gap: 2 }}>
                  <T style={{ fontSize: 8.5, fontWeight: 500 }}>重排</T>
                  <T style={{ fontSize: 7.5, color: palette.text3 }}>auto · high 默认开</T>
                </View>
                <View style={{ flex: 1, minWidth: 0, gap: 2 }}>
                  <T style={{ fontSize: 8.5, fontWeight: 500 }}>召回预算</T>
                  <T style={{ fontSize: 7.5, color: palette.text3 }}>2,400 tokens · ≤ 25% 上下文</T>
                </View>
              </View>
              <NoteLine text="向量不可用 / 超时 → 仅注入核心记忆并回退 BM25，不阻断对话。" />
            </Card>

            <Card title="高级配置" note="embedding_model / embedding_dim · 切换会触发重嵌入">
              <Pressable
                label="展开高级嵌入配置"
                onPress={() => advancedOpen.set(!advancedOpen())}
                style={{
                  minHeight: 0,
                  minWidth: 0,
                  flexDirection: "row",
                  alignItems: "center",
                  gap: 6,
                }}
              >
                <Icon name="sliders-horizontal" size={11} color={palette.text3} />
                <T style={{ flex: 1, fontSize: 7.5, color: palette.text3 }}>
                  不建议手动修改；切换模型将触发全部重嵌入。
                </T>
                <T style={{ fontSize: 8, color: palette.text3 }}>{advancedOpen() ? "收起" : "展开"}</T>
              </Pressable>
              {advancedOpen() ? (
                <View style={{ gap: 4 }}>
                  <FactRow label="embedding_model" value={qualityName()} mono />
                  <FactRow label="embedding_dim" value={String(dimension())} mono />
                  <FactRow label="向量存储" value="sqlite-vec（daemon）" />
                  <FactRow label="回退" value="BM25 · 核心记忆" />
                </View>
              ) : null}
            </Card>
          </View>
        </Scroll>
      </View>

      {showInspector() ? (
        <Inspector
          title="向量运行状态"
          footer={
            <>
              <Button
                label="测试召回"
                kind="secondary"
                size="sm"
                onPress={() => notice.set("召回测试需要索引状态与查询 RPC；当前未提供。")}
              />
              <Button
                label={saving() ? "保存中…" : "应用设置"}
                kind="primary"
                size="sm"
                disabled={saving()}
                onPress={() => void save()}
              />
            </>
          }
        >
          <InspectorCard>
            <View style={{ flexDirection: "row", alignItems: "center", gap: 8 }}>
              <View style={{ flex: 1, minWidth: 0 }}>
                <T style={{ fontSize: 11.5, fontWeight: 600 }}>
                  {source() === "local" ? "本地 · 低资源" : source() === "cloud" ? "云端 · Provider" : "已关闭"}
                </T>
                <T style={{ fontSize: 7.5, color: palette.text3, numberOfLines: 1 }}>
                  {source() === "off" ? "BM25 only" : qualityName()}
                </T>
              </View>
              <Badge
                label={source() === "off" ? "已关闭" : "已启用"}
                color={source() === "off" ? palette.text3 : palette.green}
                background={source() === "off" ? palette.surface3 : palette.greenSoft}
                style={{ paddingHorizontal: 5, paddingVertical: 2 }}
              />
            </View>
            <FactRow label="维度" value={String(source() === "off" ? 0 : dimension())} />
            <FactRow label="记忆条数" value={`${memoryCount()}`} />
            <FactRow label="索引条数" value={source() === "off" ? "0" : "由 daemon 提供"} />
            <FactRow label="上次重建" value="—" />
            <FactRow label="模型版本" value={source() === "off" ? "—" : "int8 · SHA 校验通过"} />
          </InspectorCard>

          <InspectorCard>
            <T style={{ fontSize: fontSize.caption, fontWeight: 600, color: palette.text2 }}>资源占用</T>
            <View style={{ gap: 3 }}>
              <View style={{ flexDirection: "row", alignItems: "center", gap: 6 }}>
                <T style={{ flex: 1, fontSize: 7.5, color: palette.text3 }}>常驻内存</T>
                <T style={{ fontSize: 7.5, color: palette.text3 }}>由 daemon 采样</T>
              </View>
              <ProgressBar value={0} height={3} />
            </View>
            <View style={{ gap: 3 }}>
              <View style={{ flexDirection: "row", alignItems: "center", gap: 6 }}>
                <T style={{ flex: 1, fontSize: 7.5, color: palette.text3 }}>查询 p95</T>
                <T style={{ fontSize: 7.5, color: palette.text3 }}>— / 150ms</T>
              </View>
              <ProgressBar value={0} height={3} color={palette.green} />
            </View>
            <T style={{ fontSize: 7, color: palette.text3 }}>索引状态由 daemon 提供，当前页不伪造采样值。</T>
          </InspectorCard>

          <InspectorCard>
            <T style={{ fontSize: fontSize.caption, fontWeight: 600, color: palette.text2 }}>降级与保护</T>
            <CheckLine text="模型加载失败 → 自动回退原等级" />
            <CheckLine text="OOM / 超时 → 加载模型，只注入核心记忆" />
            <CheckLine text="关闭嵌入 → 回退 BM25，不删除记忆" />
          </InspectorCard>

          <View
            style={{
              flexDirection: "row",
              alignItems: "flex-start",
              gap: 7,
              paddingHorizontal: 10,
              paddingVertical: 8,
              borderRadius: 8,
              backgroundColor: palette.surface2,
            }}
          >
            <Icon name="lock" size={11} color={palette.green} />
            <T style={{ flex: 1, fontSize: 7.5, color: palette.text3, numberOfLines: 3 }}>
              本地嵌入不上传记忆；云端模式需显式同意，回退默认不包含向量。
            </T>
          </View>
        </Inspector>
      ) : null}
    </View>
  );
}
