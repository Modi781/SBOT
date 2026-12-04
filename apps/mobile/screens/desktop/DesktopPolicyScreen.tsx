// 12 · 桌面 · 策略与自治 — 谁能做什么、何时需要审批。读取 policy.get，
// 模拟走 policy.preview；规则写入仍由本机策略文件完成，本页不做假写入。

import { Scroll, View, signal, windowSize, type JSX } from "nsh";
import { Icon } from "../../components/icons";
import {
  Badge,
  Button,
  Chip,
  EmptyState,
  ErrorBanner,
  LoadingState,
  Mono,
  Pressable,
  T,
} from "../../components/design";
import { RpcClient, RpcError } from "../../lib/rpc";
import { usePolling } from "../../lib/poll";
import { fontSize, palette } from "../../theme";

interface PolicyRuleView {
  id: string;
  effect: string;
  risk: string;
  reason?: string | null;
  approvers?: string[];
  hits: number;
}

interface PolicyGetResult {
  version: number;
  policy?: Record<string, unknown>;
  rules?: PolicyRuleView[];
}

interface PolicyPreviewResult {
  decision: string;
  rule_id: string;
  reason?: string | null;
  ttl_secs?: number | null;
}

type RuleFilter = "all" | "allow" | "ask" | "deny";

const autonomyLevels = [
  { code: "L0", name: "观察", desc: "只读、总结、提醒，不执行副作用" },
  { code: "L1", name: "建议", desc: "输出方案与草稿，由人执行" },
  { code: "L2", name: "审批执行", desc: "低风险自动，高风险逐步审批" },
  { code: "L3", name: "自治", desc: "策略范围内自主执行，事后汇报" },
  { code: "L4", name: "主动", desc: "根据 Trigger 主动发起任务" },
];

const ruleTitles: Record<string, string> = {
  "allow-fs-read": "fs.read · 读取文件",
  "allow-fs-list": "fs.list · 列出目录",
  "allow-http-get": "http.request · 只读请求",
  "allow-fs-write-workspace": "fs.write · 工作区写入",
  "ask-shell-exec": "shell.exec · 终端命令",
  "ask-http-mutation": "http.request · 写操作",
  "ask-email-send": "email.send · 外部邮件发送",
};

function asObject(value: unknown): Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value)
    ? (value as Record<string, unknown>)
    : {};
}

function asText(value: unknown, fallback: string): string {
  return typeof value === "string" && value.trim() ? value : fallback;
}

function ruleTitle(id: string): string {
  if (ruleTitles[id]) return ruleTitles[id];
  if (id.startsWith("deny-shell")) return `${id} · 危险终端命令`;
  return id;
}

function ruleScope(id: string): string {
  if (id.includes("fs.")) return "工作区文件";
  if (id.includes("http")) return "网络请求";
  if (id.includes("email")) return "邮件";
  if (id.includes("shell")) return "设备终端";
  return "全局";
}

function effectLabel(effect: string): string {
  if (effect === "allow") return "自动";
  if (effect === "ask") return "询问";
  if (effect === "deny") return "禁止";
  return effect || "未知";
}

function effectColor(effect: string): string {
  if (effect === "allow") return palette.green;
  if (effect === "ask") return palette.accent;
  if (effect === "deny") return palette.red;
  return palette.text3;
}

function effectBackground(effect: string): string {
  if (effect === "allow") return palette.greenSoft;
  if (effect === "ask") return palette.accentSoft;
  if (effect === "deny") return palette.redSoft;
  return palette.surface3;
}

function riskRank(risk: string): number {
  if (risk === "R4") return 4;
  if (risk === "R3") return 3;
  if (risk === "R2") return 2;
  if (risk === "R1") return 1;
  return 0;
}

function riskColor(risk: string): string {
  return risk === "R3" || risk === "R4" ? palette.red : palette.accent;
}

function riskBackground(risk: string): string {
  return risk === "R3" || risk === "R4" ? palette.redSoft : palette.accentSoft;
}

function MiniToggle(props: { value: boolean; onChange: () => void; label: string }) {
  return (
    <Pressable
      label={props.label}
      onPress={props.onChange}
      style={{ minHeight: 0, minWidth: 0, width: 26, height: 16 }}
    >
      <View
        style={{
          width: 26,
          height: 14,
          borderRadius: 7,
          backgroundColor: props.value ? palette.accent : palette.surface3,
          borderWidth: 1,
          borderColor: props.value ? palette.accent : palette.lineStrong,
          flexDirection: "row",
          alignItems: "center",
          justifyContent: props.value ? "flex-end" : "flex-start",
          paddingHorizontal: 1,
        }}
      >
        <View
          style={{
            width: 10,
            height: 10,
            borderRadius: 5,
            backgroundColor: props.value ? palette.accentInk : palette.text2,
          }}
        />
      </View>
    </Pressable>
  );
}

function NoteLine(props: { text: string }) {
  return (
    <View
      style={{
        width: "100%",
        maxWidth: 852,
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
      <View style={{ flexDirection: "row", alignItems: "center", gap: 8 }}>
        <T style={{ flex: 1, fontSize: fontSize.body, fontWeight: 600, color: palette.text2, letterSpacing: 0.6 }}>
          {props.title}
        </T>
        <Icon name="chevron-right" size={11} color={palette.text3} />
      </View>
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
      <T style={{ width: 82, fontSize: fontSize.caption, color: palette.text3 }}>{props.label}</T>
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

export function DesktopPolicyScreen(props: {
  rpc: RpcClient;
  onBack?: () => void;
  onAuthRequired: () => void;
}) {
  const loading = signal(true);
  const loaded = signal(false);
  const error = signal<string | null>(null);
  const actionError = signal<string | null>(null);
  const notice = signal<string | null>(null);
  const policy = signal<PolicyGetResult | null>(null);
  const filter = signal<RuleFilter>("all");
  const autonomy = signal("L2");
  const selectedRuleId = signal<string | null>(null);
  const disabledRules = signal<Record<string, boolean>>({});
  const previewing = signal(false);
  const preview = signal<PolicyPreviewResult | null>(null);
  let inFlight = false;

  async function load() {
    if (inFlight) return;
    inFlight = true;
    if (!loaded()) loading.set(true);
    try {
      const result = await props.rpc.call<PolicyGetResult>("policy.get", {});
      if (!loaded()) {
        const defaults = asObject(asObject(result.policy).defaults);
        autonomy.set(asText(defaults.autonomy, "L2"));
      }
      policy.set(result);
      if (!selectedRuleId() && result.rules?.length) {
        const sorted = [...result.rules].sort(
          (left, right) => riskRank(right.risk) - riskRank(left.risk),
        );
        selectedRuleId.set(sorted[0].id);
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

  async function runPreview() {
    previewing.set(true);
    actionError.set(null);
    preview.set(null);
    try {
      const rule = selectedRule();
      const result = await props.rpc.call<PolicyPreviewResult>("policy.preview", {
        tool: "email.send",
        arguments: { to: "external@example.com", subject: "weekly report" },
        risk: rule?.risk ?? "R2",
        autonomy: autonomy(),
      });
      preview.set(result);
    } catch (caught) {
      report(caught);
    } finally {
      previewing.set(false);
    }
  }

  const showInspector = () => windowSize().width >= 1240;
  const rules = () => policy()?.rules ?? [];
  const selectedRule = () => rules().find((rule) => rule.id === selectedRuleId()) ?? null;
  const version = () => policy()?.version ?? 1;
  const defaults = () => asObject(asObject(policy()?.policy).defaults);
  const isEnabled = (id: string) => disabledRules()[id] !== true;
  const filteredRules = () => {
    const active = filter();
    const list = rules().filter((rule) => active === "all" || rule.effect === active);
    return [...list].sort((left, right) => riskRank(right.risk) - riskRank(left.risk));
  };
  const countEffect = (effect: string) => rules().filter((rule) => rule.effect === effect).length;
  const highRiskCount = () => rules().filter((rule) => riskRank(rule.risk) >= 3).length;
  const defaultAutonomy = () => asText(defaults().autonomy, "L2");
  const timeoutFor = (risk: string) => {
    const value = asObject(defaults());
    const ttl = risk === "R3" || risk === "R4" ? value.ttl_r3_secs : value.ttl_r2_secs;
    return typeof ttl === "number" ? `${ttl} 秒` : "由风险等级决定";
  };

  return (
    <View style={{ flex: 1, flexDirection: "row", minHeight: 0 }}>
      <View style={{ flex: 1, minWidth: 0, paddingHorizontal: 24, paddingVertical: 20, gap: 12 }}>
        <View
          style={{
            width: "100%",
            maxWidth: 852,
            flexDirection: "row",
            alignItems: "flex-end",
            gap: 12,
          }}
        >
          <View style={{ flex: 1, minWidth: 0, gap: 5 }}>
            <T role="header" style={{ fontSize: 25, fontWeight: 600, letterSpacing: -0.5 }}>
              策略与自治
            </T>
            <T style={{ fontSize: 11.5, color: palette.text2, numberOfLines: 2 }}>
              {`谁、在哪个信道、能做什么、需要什么审批。策略版本 v${version()} · 自动放行与审批由风险等级决定。`}
            </T>
          </View>
          <View style={{ flexDirection: "row", alignItems: "center", gap: 8 }}>
            {props.onBack ? (
              <Button
                label="返回设置"
                kind="secondary"
                size="sm"
                icon="arrow-left"
                onPress={props.onBack}
              />
            ) : null}
            <Button
              label="策略模拟器"
              kind="secondary"
              size="sm"
              onPress={() => {
                void runPreview();
              }}
            />
            <Button
              label="新建策略"
              kind="primary"
              size="sm"
              onPress={() => notice.set("策略写入需编辑本机 policy.toml；RPC 未提供策略创建。")}
            />
          </View>
        </View>

        {loading() && !loaded() ? <LoadingState compact /> : null}
        {error() ? <ErrorBanner message={error()!} onRetry={() => void load()} /> : null}
        {actionError() ? <ErrorBanner message={actionError()!} /> : null}
        {notice() ? <NoteLine text={notice()!} /> : null}

        <Scroll style={{ flex: 1 }}>
          <View style={{ width: "100%", maxWidth: 852, gap: 12, paddingBottom: 16 }}>
            <View style={{ width: "100%", maxWidth: 852, gap: 7 }}>
              <View style={{ flexDirection: "row", alignItems: "center", gap: 8 }}>
                <T style={{ fontSize: fontSize.caption, fontWeight: 600, color: palette.text2 }}>
                  默认自治等级
                </T>
                <View style={{ flex: 1 }} />
                <T style={{ fontSize: 7.5, color: palette.text3, numberOfLines: 1 }}>
                  可按工作区 / 信道 / 任务类型覆盖
                </T>
              </View>
              <View style={{ flexDirection: "row", gap: 8 }}>
                {autonomyLevels.map((level) => {
                  const active = autonomy() === level.code;
                  return (
                    <Pressable
                      key={level.code}
                      label={`自治等级 ${level.name}`}
                      onPress={() => {
                        autonomy.set(level.code);
                        preview.set(null);
                      }}
                      style={{
                        flex: 1,
                        minWidth: 0,
                        minHeight: 62,
                        borderRadius: 8,
                        borderWidth: 1,
                        borderColor: active ? palette.accent : palette.line,
                        backgroundColor: active ? palette.surface2 : palette.surface,
                        paddingHorizontal: 8,
                        paddingVertical: 7,
                        gap: 2,
                      }}
                    >
                      <View style={{ flexDirection: "row", alignItems: "center", gap: 4 }}>
                        <Mono
                          style={{
                            fontSize: 8.5,
                            color: active ? palette.accent : palette.text3,
                          }}
                        >
                          {level.code}
                        </Mono>
                        <View style={{ flex: 1 }} />
                        {level.code === defaultAutonomy() ? (
                          <Badge
                            label="默认"
                            color={palette.accentInk}
                            background={palette.accent}
                            style={{ paddingHorizontal: 4, paddingVertical: 1 }}
                          />
                        ) : null}
                      </View>
                      <T style={{ fontSize: 10.5, fontWeight: 600, color: active ? palette.text : palette.text2 }}>
                        {level.name}
                      </T>
                      <T style={{ fontSize: 8, color: palette.text3, numberOfLines: 2 }}>
                        {level.desc}
                      </T>
                    </Pressable>
                  );
                })}
              </View>
            </View>

            <View
              style={{
                width: "100%",
                maxWidth: 852,
                minHeight: 42,
                borderRadius: 9,
                borderWidth: 1,
                borderColor: palette.line,
                backgroundColor: palette.surface,
                paddingHorizontal: 12,
                paddingVertical: 8,
                flexDirection: "row",
                alignItems: "center",
                gap: 16,
              }}
            >
              <View style={{ flexDirection: "row", alignItems: "center", gap: 4 }}>
                <T style={{ fontSize: 12, fontWeight: 600, color: palette.green }}>{countEffect("allow")}</T>
                <T style={{ fontSize: 8, color: palette.text2 }}>自动放行</T>
              </View>
              <View style={{ flexDirection: "row", alignItems: "center", gap: 4 }}>
                <T style={{ fontSize: 12, fontWeight: 600, color: palette.accent }}>{countEffect("ask")}</T>
                <T style={{ fontSize: 8, color: palette.text2 }}>询问规则</T>
              </View>
              <View style={{ flexDirection: "row", alignItems: "center", gap: 4 }}>
                <T style={{ fontSize: 12, fontWeight: 600, color: palette.red }}>{countEffect("deny")}</T>
                <T style={{ fontSize: 8, color: palette.text2 }}>拒绝规则</T>
              </View>
              <View style={{ flexDirection: "row", alignItems: "center", gap: 4 }}>
                <T style={{ fontSize: 12, fontWeight: 600, color: palette.green }}>{highRiskCount()}</T>
                <T style={{ fontSize: 8, color: palette.text2 }}>高风险规则</T>
              </View>
              <View style={{ flex: 1 }} />
              <T style={{ fontSize: 7.5, color: palette.text3, numberOfLines: 1 }}>
                高风险动作 100% 有审批或策略执行记录
              </T>
            </View>

            <View style={{ flexDirection: "row", alignItems: "center", gap: 6 }}>
              <Chip
                label="全部"
                count={rules().length}
                active={filter() === "all"}
                onPress={() => filter.set("all")}
              />
              <Chip
                label="自动"
                count={countEffect("allow")}
                active={filter() === "allow"}
                onPress={() => filter.set("allow")}
              />
              <Chip
                label="询问"
                count={countEffect("ask")}
                active={filter() === "ask"}
                onPress={() => filter.set("ask")}
              />
              <Chip
                label="禁止"
                count={countEffect("deny")}
                active={filter() === "deny"}
                onPress={() => filter.set("deny")}
              />
              <View style={{ flex: 1 }} />
              <T style={{ fontSize: 7.5, color: palette.text3 }}>按风险排序</T>
            </View>

            {filteredRules().length ? (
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
                {filteredRules().map((rule, index) => {
                  const active = selectedRuleId() === rule.id;
                  const enabled = isEnabled(rule.id);
                  return (
                    <View
                      key={rule.id}
                      style={{
                        flexDirection: "row",
                        alignItems: "center",
                        gap: 9,
                        minHeight: 41,
                        paddingHorizontal: 10,
                        paddingVertical: 5,
                        borderTopWidth: index > 0 ? 1 : 0,
                        borderTopColor: palette.line,
                        backgroundColor: active ? palette.surface2 : "transparent",
                        opacity: enabled ? 1 : 0.55,
                      }}
                    >
                      <Pressable
                        label={`选择规则 ${rule.id}`}
                        onPress={() => {
                          selectedRuleId.set(rule.id);
                          preview.set(null);
                        }}
                        style={{
                          minHeight: 0,
                          minWidth: 0,
                          flex: 1,
                          flexDirection: "row",
                          alignItems: "center",
                          gap: 9,
                        }}
                      >
                        <View
                          style={{
                            width: 24,
                            height: 14,
                            borderRadius: 4,
                            backgroundColor: riskBackground(rule.risk),
                            alignItems: "center",
                            justifyContent: "center",
                          }}
                        >
                          <Mono style={{ fontSize: 7.5, color: riskColor(rule.risk) }}>{rule.risk}</Mono>
                        </View>
                        <View style={{ flex: 1, minWidth: 0, gap: 1 }}>
                          <View style={{ flexDirection: "row", alignItems: "center", gap: 7 }}>
                            <T style={{ fontSize: 10.5, fontWeight: 500, numberOfLines: 1 }}>
                              {ruleTitle(rule.id)}
                            </T>
                            <T style={{ fontSize: 8, color: palette.text3, numberOfLines: 1 }}>
                              {ruleScope(rule.id)}
                            </T>
                          </View>
                          <T style={{ fontSize: 7.5, color: palette.text3, numberOfLines: 1 }}>
                            {`命中 ${rule.hits} 次${rule.approvers?.length ? ` · 审批人 ${rule.approvers.join("、")}` : ""}`}
                          </T>
                        </View>
                      </Pressable>
                      <View
                        style={{
                          width: 30,
                          height: 14,
                          borderRadius: 4,
                          backgroundColor: effectBackground(rule.effect),
                          alignItems: "center",
                          justifyContent: "center",
                        }}
                      >
                        <T style={{ fontSize: 7.5, fontWeight: 600, color: effectColor(rule.effect) }}>
                          {effectLabel(rule.effect)}
                        </T>
                      </View>
                      <MiniToggle
                        value={enabled}
                        label={`启用规则 ${rule.id}`}
                        onChange={() => {
                          selectedRuleId.set(rule.id);
                          disabledRules.set({ ...disabledRules(), [rule.id]: enabled });
                          notice.set("规则启停仅本地预览；写入需编辑本机 policy.toml。");
                        }}
                      />
                    </View>
                  );
                })}
              </View>
            ) : (
              <EmptyState
                icon="shield-check"
                title="没有匹配的策略规则"
                detail="调整筛选条件，或在本机 policy.toml 中添加规则后刷新。"
                compact
              />
            )}
            <T style={{ fontSize: 7, color: palette.text3, numberOfLines: 1 }}>
              策略写入需编辑本机 ~/.config/sbot/policy.toml；本页启停只作预览。
            </T>
          </View>
        </Scroll>
      </View>

      {showInspector() ? (
        <Inspector
          title="策略详情"
          footer={
            <>
              <Button
                label="复制策略"
                kind="secondary"
                size="sm"
                onPress={() => notice.set("剪贴板不可用；策略版本与规则仅在本页查看。")}
              />
              <Button
                label="编辑策略"
                kind="primary"
                size="sm"
                onPress={() => notice.set("策略编辑需在本机 policy.toml 中完成。")}
              />
            </>
          }
        >
          <InspectorCard>
            <View style={{ flexDirection: "row", alignItems: "center", gap: 6 }}>
              <Mono style={{ flex: 1, fontSize: 8, color: palette.text3, numberOfLines: 1 }}>
                {selectedRule() ? selectedRule()!.id : `policy-v${version()}`}
              </Mono>
              {selectedRule() ? (
                <Badge
                  label={selectedRule()!.risk}
                  color={riskColor(selectedRule()!.risk)}
                  background={riskBackground(selectedRule()!.risk)}
                  mono
                />
              ) : null}
              {selectedRule() ? (
                <Badge
                  label={effectLabel(selectedRule()!.effect)}
                  color={effectColor(selectedRule()!.effect)}
                  background={effectBackground(selectedRule()!.effect)}
                  style={{ paddingHorizontal: 5, paddingVertical: 2 }}
                />
              ) : null}
            </View>
            <T style={{ fontSize: 13, fontWeight: 600, numberOfLines: 2 }}>
              {selectedRule() ? ruleTitle(selectedRule()!.id) : "默认策略"}
            </T>
            <T style={{ fontSize: 8.5, color: palette.text2, numberOfLines: 3 }}>
              {selectedRule()?.reason || "由策略引擎按风险等级与默认自治水平评估。"}
            </T>
            <FactRow label="适用范围" value="工作区 · 全部任务" />
            <FactRow label="适用风险" value={selectedRule() ? `≤ ${selectedRule()!.risk}` : `${asText(defaults().risk_ceiling, "R2")} 上限`} />
            <FactRow label="审批人" value={selectedRule()?.approvers?.join("、") || "Owner"} />
            <FactRow label="超时策略" value={timeoutFor(selectedRule()?.risk ?? "R2")} />
            <FactRow label="命中" value={`${selectedRule()?.hits ?? 0} 次`} />
          </InspectorCard>

          <InspectorCard>
            <T style={{ fontSize: fontSize.caption, fontWeight: 600, color: palette.text2 }}>策略模拟器</T>
            <View
              style={{
                borderRadius: 7,
                borderWidth: 1,
                borderColor: palette.line,
                backgroundColor: palette.bg,
                padding: 8,
                gap: 4,
              }}
            >
              <Mono style={{ fontSize: 7.5, color: palette.text2, numberOfLines: 2 }}>
                email.send → 外部域名 · 1 个收件人 · 附件 1
              </Mono>
              <View style={{ flexDirection: "row", alignItems: "center", gap: 5 }}>
                <T style={{ fontSize: 7.5, color: palette.text3 }}>结果：</T>
                <T
                  style={{
                    flex: 1,
                    fontSize: 7.5,
                    color: preview() ? effectColor(preview()!.decision) : palette.text3,
                    numberOfLines: 1,
                  }}
                >
                  {preview()
                    ? `${effectLabel(preview()!.decision)} · ${preview()!.rule_id}`
                    : previewing()
                      ? "模拟中…"
                      : "尚未运行"}
                </T>
                <Button
                  label={previewing() ? "…" : "试运行"}
                  kind="secondary"
                  size="sm"
                  disabled={previewing()}
                  onPress={() => void runPreview()}
                />
              </View>
              {preview()?.reason ? (
                <T style={{ fontSize: 7, color: palette.text3, numberOfLines: 2 }}>
                  {preview()!.reason}
                </T>
              ) : null}
            </View>
          </InspectorCard>

          <InspectorCard>
            <T style={{ fontSize: fontSize.caption, fontWeight: 600, color: palette.text2 }}>版本</T>
            <FactRow label="策略版本" value={`v${version()}`} />
            <FactRow label="自治等级" value={autonomy()} />
            <FactRow label="风险上限" value={asText(defaults().risk_ceiling, "R2")} />
            <FactRow label="R2 超时" value={timeoutFor("R2")} />
            <FactRow label="R3 超时" value={timeoutFor("R3")} />
          </InspectorCard>
        </Inspector>
      ) : null}
    </View>
  );
}
