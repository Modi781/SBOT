# ADR-0032：Watchdog 自然语言诊断

| 项目 | 内容 |
|---|---|
| 状态 | Accepted |
| 日期 | 2026-12-03 |
| 关联 | M1-J5、ADR-0014、ADR-0031 |

## 背景

Watchdog 已经能发现无进展、重复工具、连续模型错误、队列积压和基础设施异常，并在
告警中给出 `action`/`reason`。但告警是给机器看的：操作者看到
`prompt_run: no progress for 300s` 时，仍不知道任务在等审批、设备离线、预算耗尽
还是某个工具失败。已有的任务 trace 提供了脱敏的工具、审批与状态步骤，但它面向
“任务做了什么”，而不是“现在为什么卡住、下一步做什么”。

M1-J5 要求用户可以与 Watchdog 对话询问故障原因，同时明确在线调整规则仍需审批。
M1 不引入在线规则编辑：规则与宽限期只来自配置，修改后需要本地重启并由操作者确认。

## 决策

1. 诊断以确定性规则为先。`diagnose_task` 读取任务（不存在返回 NotFound）、全部
   Run、按任务过滤的审批、任务绑定的设备（如有）以及进程内 Watchdog 告警环形缓冲
   （最近 50 条），并复用 `build_task_trace` 生成脱敏 trace；receipt 存在时一并加载
   以补全成本，artifacts 不参与诊断。
2. 状态规则始终先执行，覆盖全部 `TaskState`：
   - `WaitingApproval`：指出待批工具、风险等级与请求时间；事实包含审批 id 与
     policy rule；动作包含“在收件箱批准/拒绝”和“R3 需要一次性二次确认码”。
   - `WaitingInput`：从 trace 中查找含 budget/rejected/needs input 的步骤或错误步骤，
     说明暂停原因；建议回复后重跑或重试。
   - `Blocked`：说明任务被阻塞；绑定设备时指出设备名称与状态，离线时建议重连并
     发送心跳，否则等待阻塞条件解除。
   - `Failed`：优先使用最新 Run 的报告摘要，其次使用最后一个 error/失败工具步骤；
     建议重试并打开 trace/receipt 定位失败步骤。
   - `Running`：给出距最后一个 trace 步骤的时长；若存在该任务的 Watchdog 告警，
     附带 `action: reason`；建议等待长任务或停止后重试。
   - `Done`：给出 Run 数、工具调用次数与 trace 成本；建议通过 receipt 撤销可逆操作。
   - `Cancelled/Rejected/Proposed/Paused`：各给出一句明确结论和下一步动作。
3. 公共事实固定收集：`trace.why`、匹配 `task_id` 的 Watchdog 告警
   （`action: reason at time`，字段宽松解析）、重复工具提示（同一工具出现 ≥3 次）、
   绑定设备状态、预算命中提示，以及最近 3 条已脱敏 trace 步骤（kind/时间/摘要）。
   建议动作去重后最多 5 条。
4. 模型只负责改写摘要，不参与事实与动作生成。配置
   `SBOT_DIAGNOSIS_MODEL`（角色名或 `provider/model`）后，发送
   `CompletionRequest`：system prompt 固定为“向非技术操作者解释失败，2-4 句，只使用
   提供的事实，不得编造动作，返回纯文本”；user 消息只含任务标题、状态、规则摘要和
   上述脱敏事实。绝不发送任务输入、原始 prompt、工具参数、工具输出或密钥。
5. 模型调用有 10 秒硬超时。成功且返回非空文本时，摘要改为模型文本，
   `generated_by="model"`、`model=<名称>`；任何错误、超时或空文本都保留规则摘要，
   `generated_by="rules"`、`model=null`。诊断不会因模型不可用而失败。
6. 不提供在线规则编辑。Watchdog 规则、宽限期和动作阈值在 M1 仍是配置项，修改后
   需要本地重启，并需操作者批准；RPC/CLI/Web 只展示诊断，不写入规则。Web 设置页
   与 CLI `watchdog` 命令会明确提示这一点。在线调整规则留待后续版本，并必须经过
   审批流程。
7. 对外接口：
   - RPC `watchdog.diagnose`，参数 `{ task_id }`，需要 `task.read` 能力；结果包含
     `task_id/state/generated_by/model/summary/facts/suggested_actions`。
   - CLI `sbot watchdog status` 查看守护状态与告警；`sbot watchdog diagnose <task_id>`
     输出摘要、事实和建议动作；`--json` 返回原始结果。
   - Web 设置页 Watchdog 告警卡片在告警含 `task_id` 时提供 “Diagnose” 按钮，弹窗
     展示摘要、事实、建议动作以及 `generated_by/model` 说明；错误通过
     `errorBlock`/`reportError` 呈现。
8. 诊断是只读操作：不改变任务状态、不写入规则、不产生新的告警或审批。

## 后果

- 没有配置模型时诊断仍完整可用，且结果可重复；模型只改善可读性，失败时无感降级。
- 规则摘要与事实完全基于既有脱敏投影，不会因为诊断而扩大数据暴露面；模型提示中
  也只有标题、状态、摘要和事实。
- 告警环形缓冲是进程内状态，daemon 重启后为空；此时诊断仍可依赖 trace、审批与设备
  状态给出结论，但不会补发历史 Watchdog 告警。
- trace 每 Run 最多渲染 200 步，最近 3 步事实可能不包含更早的根因；深度排查仍需
  `task.trace` 或 receipt。
- 诊断不加载 artifacts，Done 摘要只反映 Run 数与工具调用数，不枚举交付物。
- 规则与宽限期仍不能在运行时修改；修改配置后必须本地重启并经操作者批准，因此
  在线自愈和在线调参不在 M1 范围内。
