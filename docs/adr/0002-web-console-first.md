# ADR-0002：M1 先交付浏览器控制台，NSH/GPUI 作为后续壳

| 项目 | 内容 |
|---|---|
| 状态 | Superseded in part by [ADR-0066](0066-nsh-mobile-gpui-desktop.md)（GPUI/NSH 后移结论已由 NSH 0.8 实现取代；Web 控制台仍保留） |
| 日期 | 2026-12-03 |
| 关联 | UI-ARCHITECTURE、PRD 8、IMPLEMENTATION-PLAN M0-E/M1-P、ADR-0066 |

## 背景

文档规划 NSH 0.7.x 共享 TSX 屏幕 + GPUI Kit 0.12.x 桌面壳，但仓库初始只有设计稿；
`nshm` 并非可直接依赖的 crates.io 包，GPUI/NSH 的 Web 嵌入与 API 稳定性尚未在本仓库验证。
M1 验收只要求手机浏览器 Web（不装 App/PWA）与桌面驾驶舱。

## 决策

1. M1 首先交付由 Core 直接托管的响应式 Web 控制台：静态 HTML/CSS/JS，通过
   WebSocket + JSON-RPC 同步事件，不依赖 SSE、Node 构建或外部 CDN。
2. UI 采用与 `ui-tokens / ui-core / ui-kit` 对应的逻辑分层：
   - 设计令牌集中在 `crates/sbot-server/web/tokens.css`；
   - 无头状态（连接、游标、断线重连、命令幂等）在 `web/app.js` 中独立于视图；
   - 屏幕组件（收件箱、任务、审批、回执、设备、设置、配对、记忆）只消费 ViewModel。
3. 同一 Web 控制台同时服务桌面宽屏与手机浏览器（compact / medium / wide 三档），
   满足 M1 “手机浏览器即可配对、审批、停止”的要求。
4. GPUI 桌面壳与 NSH 原生壳推迟到 M2；届时复用相同 JSON-RPC 契约与设计令牌，
   不在 Core 中引入 UI 依赖。

## 后果

- M1 可在无 NSH/GPUI 工具链的环境直接运行与验收。
- 与文档的“共享 TSX 屏幕”存在实现差异，需要在 M2 的复用审计中登记；
  本 ADR 即该差异的登记项。
- Web 控制台不是 PWA、不提供后台推送；页面恢复时通过 `sync.since` 拉齐事件。
