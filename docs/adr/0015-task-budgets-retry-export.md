# ADR-0015：任务预算、重试与导出

| 项目 | 内容 |
|---|---|
| 状态 | Accepted |
| 日期 | 2026-12-03 |
| 关联 | M1-A7/A9、PRD 任务预算 |

## 背景

M1 要求任务有 Token/成本/工具调用预算，超限暂停请示；失败任务可重试；任务可导出回执与
时间线。现有引擎只有 Run 超时与步数上限，且没有重试/导出 API。

## 决策

1. `EngineConfig` 增加可选 `max_tokens_per_task`、`max_cost_micros_per_task`、
   `max_tool_calls_per_task`；None 表示不限制。daemon TOML 暴露同名可选键。
2. 预算按一次 Run/worker 尝试统计；每次 `run_worker` 重新计数。Token 取 Usage 的
   input+output；成本取模型价格（无价格按 0）；工具调用只计实际执行的调用（策略拒绝/
   参数错误不计）。
3. 检查点为每次模型调用前、模型用量返回后、每次工具执行后；使用严格大于上限
   （`used > limit`）。
4. 超限动作：写 `budget_exhausted` RunDelta 与审计（限额类型/used/limit），创建
   `NeedsInput` 通知（“reply to continue with a fresh run”），Task/Run 进入
   `WaitingInput`，停止 worker，不写 Done/Failed、不静默继续。用户回复后用新 Run 继续。
5. 重试只允许 `Failed/Cancelled/Rejected/Blocked`；创建一个全新 Task（`Retry: <title>`）
   与 Run，复用 mandate goal/scope/autonomy/risk，新 ID、无 thread 绑定、source=retry，
   写 `task_retried` 审计。Done 不可重试，避免重复交付。
6. 导出（`task.export`）本地专属，支持 markdown/json；内容为任务/运行/审批/回执/交付物/
   时间线摘要，原子写入、父目录必须存在、Unix 0600；不包含本地令牌、配置或请求头。
7. 预算/重试/导出均经协议与 CLI 暴露；Web 控制台后续补按钮（不改变语义）。

## 后果

- 超限不会静默烧钱/烧 token，用户明确看到原因并可继续。
- 预算按尝试重置意味着用户可以多次回复绕过总预算；M1 接受，M2 可增加工作区级累计预算。
- 导出是本地专属，避免远程用户读取任务正文/事件细节。
