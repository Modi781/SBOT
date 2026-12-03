# ADR-0010：注意力投递 / 摘要 / 静默语义

| 项目 | 内容 |
|---|---|
| 状态 | Accepted |
| 日期 | 2026-12-03 |
| 关联 | M1-I1/I2/I3/I7、PRD §7.8 |

## 背景

M1 要求每日打断预算、免打扰、稍后提醒、批量审批与每日简报。文档定义了“需要你决定/
补充/待批准/已静默/已完成/异常”六类，但没有规定超预算或 DND 时通知的存储形态与计数口径。

## 决策

1. 所有通知先入库，永不因预算/DND 丢弃；`payload` 增加：
   - `attention: "deliver" | "digest" | "silenced"`
   - `digest: bool`
2. `AttentionGate::decide` 规则：
   - `Silenced` 类 -> silenced（不计数）。
   - `Completed` -> digest（信息性，不打断）。
   - 显式 payload `emergency=true` 且带原因 -> deliver，即使超预算/在 DND 内。
   - DND 或当日已投递数 >= 预算 -> digest。
   - 其余 -> deliver 并计入当日打断数。
3. 打断计数只统计 `needs_decision|needs_input|pending_approval|anomaly` 且
   `payload.digest` 不为 true 的通知；`digest` 通知仍出现在收件箱分组与每日简报中。
4. 紧急标记只能由调用方显式设置，绝不从风险等级推断；`risk=R3` 本身不构成 emergency。
5. 预算/DND 状态在 Engine 实例内维护；重启重置当日已投递计数。M1 接受该限制，已投递
   记录本身仍在 SQLite 中，后续可持久化计数器。
6. 免打扰使用固定 UTC 偏移（daemon 取本地时区偏移）；跨时区/夏令时调整在 M2 处理。
7. 稍后提醒/已读/批量审批仍由通知存储与 UI 处理；`digest` 不改变这些状态机。

## 后果

- 收件箱不会因为“超预算”丢信息，简报可完整汇总；打断指标与用户实际看到的打断一致。
- 重启后当日预算可能重新计算，属已知 M1 取舍。
- `emergency` 是审计敏感字段：调用方必须给出原因，UI/日志不得回显消息正文。
