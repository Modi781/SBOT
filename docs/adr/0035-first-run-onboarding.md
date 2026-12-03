# ADR-0035：首次配置向导与可测量验收

| 项目 | 内容 |
|---|---|
| 状态 | Accepted |
| 日期 | 2026-12-04 |
| 关联 | M1-N5、ADR-0024、ADR-0030、ADR-0034 |

## 背景

M1-N5 要求首次配置（含信道与模型）可在 10 分钟内完成，错误提示必须可操作，并且
离线、无域名、无 API Key 三种场景都有明确降级路径。此前首次运行信息分散在
`server.info`、Settings、Devices 和 CLI 中：操作者无法判断“还差什么”，也无法
测量从开始到完成实际用了多久。

首次配置发生在本地控制台，但配对的手机应能只读查看进度；只有控制器可以开始或
完成配置。模型/Provider 的热切换涉及网关、角色模型与运行中任务，M1 不在运行时
替换这些配置，而是把可操作的 `env`/`--model`/配置文件提示交给操作者，并提供
`--mock` 离线路径。

## 决策

1. **状态持久化**：首次配置状态写入工作区 settings 的 `"onboarding"` 键：
   `{"started_at": <rfc3339>, "completed_at": <rfc3339|null>, "completed": <bool>}`。
   时间戳使用 UTC RFC3339；`started_at` 只写第一次，`completed_at` 只写第一次，
   重复调用不覆盖，因此耗时测量稳定。读取或解析失败按“未开始”处理并允许重新写入，
   不让损坏的设置阻塞首次运行。
2. **RPC 方法**：新增 `onboarding.status`（`task.read`）、`onboarding.start` 与
   `onboarding.complete`（`task.write` + controller）。三者均按 token 绑定或
   `workspace_id` 参数解析工作区，不设为 local-only：配对手机可以查看，只有控制器
   可以开始/完成。完成失败使用 `BAD_PARAMS`/`model_not_configured`，并在 `data.action`
   中返回与 checklist 相同的可操作提示。
3. **必选与可选步骤**：
   | 步骤 | 必选 | 判定 | 降级 |
   |---|---|---|---|
   | `workspace` | 是 | 默认工作区存在 | 无 |
   | `model` | 是 | `state.model_name` 非空 | 缺失时 pending/degraded；提示 `SBOT_MODEL`/`--model`/config 或 `sbotd --mock` |
   | `channel` | 否 | `list_channels` 非空 | 无信道为 optional，CLI 仍可用 |
   | `remote` | 否 | 未撤销的配对客户端数 > 0 | 无公网端点/域名时提示 local 模式与 Quick Tunnel demo |
   | `complete` | 是 | 已完成标记 | 完成前为 optional，不阻塞可选步骤 |
   `complete` 只要求 `model` 步骤不为 pending；信道、远程缺失永远不导致 status/start/
   complete 失败。`mock/*` 或名称含 `mock` 的模型标记为 done/degraded，表示离线可运行
   但非真实 Provider。
4. **可测量耗时**：`status` 在 `started_at` 存在时返回 `elapsed_secs`；未完成时为
   `now - started_at`，完成后冻结为 `completed_at - started_at`，便于事后复核“≤10 分钟”。
   `start` 幂等；`complete` 在未调用 `start` 时也会补记 `started_at`。
5. **不做运行时热切换**：Provider、API Key、角色模型和默认模型仍由启动配置决定。
   向导只提示 `SBOT_MODEL`、`--model`、配置文件位置和 `sbotd --mock`，不通过 RPC
   改写运行中的网关。这样避免在任务执行中切换模型导致计费、上下文和回执不一致。
6. **Web 首次运行向导**：新增 `#/welcome` 路由（不进入 `NAV_ITEMS`）。仅当首次以
   默认 `#/inbox`/空 hash 进入且 `onboarding.status` 未完成时替换到 `#/welcome`；
   每个会话最多自动跳转一次，之后从导航返回 Inbox 不受影响。页面展示每步状态、
   详情、操作建议与 degraded 警告，提供 Settings/Devices/Refresh/Finish setup；
   首次渲染以 fire-and-forget 调用 `onboarding.start`，完成按钮在 model 未 done 时
   禁用，完成后跳回 `#/inbox`。状态加载失败显示整页错误与重试；完成失败用现有
   `reportError` 保留页面。
7. **CLI**：新增 `sbot onboard [--complete] [--json]`。默认打印 `onboarding.status`
   的逐步状态、操作项与已耗时；`--complete` 调用 `onboarding.complete`，模型缺失时
   原样返回可操作的 RPC 错误。

## 后果

- 操作者和配对手机都能看到同一份工作区级首次配置进度，完成判定与耗时字段可审计、
  可自动化验收。
- 信道与远程被明确为可选，离线用户不需要伪造通道或域名即可完成配置；没有公网
  端点时仍可使用 local/loopback 和 Quick Tunnel demo。
- 首个必需步骤是模型：无 API Key 的用户被引导到 `sbotd --mock`，真实 Provider 的
  配置仍需重启，避免运行时热切换带来的状态不一致。
- `onboarding.start`/`complete` 需要 controller 且不是 local-only，配对查看者不能
  代替所有者推进或完成配置；本地控制台保持完全控制。
- 自动跳转仅限默认入口且每会话一次；已有书签直接访问其他页面不会被劫持。
- 首次配置状态保存在工作区 settings 中，会随工作区设置一起导出/审计；不新增数据库
  表或迁移。损坏的 onboarding JSON 会被视为未开始，最多丢失计时，不影响任务执行。
