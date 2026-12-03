# ADR-0033：Watchdog 控制台

| 项目 | 内容 |
|---|---|
| 状态 | Accepted |
| 日期 | 2026-12-04 |
| 关联 | M1-J6、ADR-0019、ADR-0032 |

## 背景

M1-J5 在设置页增加了 Watchdog 告警卡和诊断弹窗，但设置页把守护状态、告警、成本、
策略和诊断导出混在一起。操作者要回答“守护是否在跑”“最近有没有重启/终止”
“当前阈值和宽限期是多少”时，需要跨页查找，也没有地方查看干预记录。原型 28
要求一个独立的 Watchdog 视图，集中展示守护状态、告警、干预记录、规则与宽限期。

M1 仍不允许在线修改规则：规则与宽限期只来自配置，修改后需要本地重启并由操作者
批准。因此新视图必须是只读的。

## 决策

1. 新增独立路由 `#/watchdog`，导航项位于 Devices 与 Settings 之间，glyph 为
   `Wd`；`NAV_ITEMS` 同时驱动桌面侧栏和移动底栏，不额外维护移动端入口。
   Settings 页保留原有 Watchdog 概要，方便一次性查看系统全貌。
2. 数据来自两个只读 RPC，并行加载：
   - `watchdog.status`：`running`、`last_tick_at`、`active_runs`、`alerts` 与
     `config`。
   - `audit.list`，参数 `{ action: "watchdog", limit: 50 }`：读取
     `watchdog_alert`、`watchdog_restart`、`watchdog_terminate` 等干预审计记录。
   任一请求失败不会阻塞另一个：状态失败进入整屏错误块并提供重试；审计失败只在
   “干预记录”分区显示错误块和重试，状态、告警和规则仍可查看。
3. `watchdog.status` 暴露 `WatchdogConfigView`：五个时长阈值统一换算为秒
   （`no_progress_secs`、`prompt_secs`、`restart_secs`、`terminate_secs`、
   `long_task_grace_secs`），其余为计数阈值；`long_task_tools` 排序后输出，保证
   快照稳定可比较。`WatchdogSnapshot.config` 带 `#[serde(default)]`，旧 payload
   和测试 FakeEngine 无需提供该字段。
4. 告警分区按最新在前展示每个告警的 action、reason、相对时间、task/run 引用。
   含 `task_id` 时提供 “Open task”（跳转 `#/tasks/<id>`）和 “Diagnose” 按钮。
   Diagnose 复用设置页已有的 `openDiagnosis(taskId)` 弹窗，调用
   `watchdog.diagnose`，两处不重复实现 RPC 或结果渲染。
5. 干预记录以表格展示时间、action、actor、target 和截断后的 detail 摘要；空状态
   固定为 “No watchdog interventions recorded.”。摘要优先取 detail 中的
   `reason`/`summary`/`message`，否则截断序列化后的 detail。
6. 规则与宽限期以 kv 网格展示：秒数转换为 `5m`、`15m`、`1h` 等人类可读时长；
   阈值展示数值；`long_task_tools` 以 chips 展示。页面明确提示：
   “Threshold changes are configuration-only in M1; a local restart and operator
   approval are required.”
7. 页面为只读。不提供规则编辑、启停守护或手动干预入口；刷新按钮只重新执行路由
   加载器，等价于其他页面的 Refresh。
8. 屏幕挂载时把 `state.watchdog` 和 `state.watchdogInterventions` 填充为最新值；
   登出/会话重置时与 `watchdogAlerts` 一起清空，避免跨工作区泄漏。

## 后果

- Watchdog 相关操作集中在一个页面，操作者无需在 Settings 中翻找；Settings 仍保留
  概要，信息不丢失但存在少量重复展示。
- 干预记录依赖审计保留策略和 `audit.list` 的 `limit`；只显示最近 50 条，完整历史
  仍需审计导出。
- `watchdog.status` 的 config 是启动时配置的快照，不会反映运行中的配置变化；
  修改阈值必须改配置并本地重启，页面不会假装支持热更新。
- 旧 daemon 不返回 `config` 时，前端显示 “—”，不会报错；新 daemon 返回排序后的
  `long_task_tools`，契约稳定。
- 审计失败时仍能看到实时告警和阈值，但无法确认是否发生过重启/终止；页面会明确
  提示该分区加载失败并可单独重试。
