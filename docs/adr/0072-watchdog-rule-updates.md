# ADR-0072：Watchdog 规则热更新与策略预览

| 项目 | 内容 |
|---|---|
| 状态 | Accepted |
| 日期 | 2026-12-05 |
| 关联 | ARCHITECTURE §4.10、ADR-0071 |

## 背景

Watchdog 的观察阈值原先只来自启动配置 `EngineConfig.watchdog`：修改规则必须改配置并重启。
原文要求 Watchdog 能在线调整规则，且高风险变更需要确认。规则不是某个 Task 的工具动作，
现有 `Approval` 表要求 `task_id/run_id`，直接复用会把运维操作伪装成任务审批。

## 决策

1. **两步确认**：`watchdog.rules.propose` 接收部分字段（时长、阈值、长任务白名单），与当前
   规则合并、校验（`terminate > restart`、阈值下界、工具名非空），返回 10 分钟有效的
   `proposal_id` 与 current/proposed 视图；不修改运行中的规则。
2. **单次应用**：`watchdog.rules.apply` 消费 proposal，先持久化到新的进程级
   `app_settings` 表（迁移 0021），再替换 `Watchdog` 与状态视图。重复应用失败，过期 proposal
   失败。
3. **权限**：两个方法只允许本机控制器（`settings.write`，local-only），不暴露给手机配对
   客户端；应用后写 `watchdog_rules_updated` 审计，包含完整规则视图与 proposal id。
4. **重启恢复**：`Engine::start` 读取 `app_settings.watchdog_rules`，校验后覆盖启动配置；
   损坏的值只记警告，不阻止启动。
5. **策略预览**：Watchdog 工具集新增 `policy.preview {tool, arguments?, risk?, autonomy?}`，
   返回 `allow/ask/deny` 与规则 id；它只调用 `PolicyEngine::evaluate`，不执行工具、不写回执。

## 后果

- 规则变更不再需要重启，但仍是显式运维动作；proposal 机制防止误触和并发覆盖。
- 规则是进程级而非工作区级，`app_settings` 只有一条记录；多工作区部署共享同一套阈值。
- 没有接入任务审批表，因此不会出现在审批收件箱；高风险确认由 local-only + 两步 proposal
  承担。若未来需要多管理员审批，可在 proposal 上扩展审批记录而不改规则执行路径。
- `policy.preview` 只反映当前策略版本与风险上限，不预测预算、配额或设备可用性。
