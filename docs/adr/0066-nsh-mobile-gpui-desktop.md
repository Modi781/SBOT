# ADR-0066：NSH 移动网页端与 GPUI 桌面端共享同一份 app

| 项目 | 内容 |
|---|---|
| 状态 | Accepted |
| 日期 | 2026-12-04 |
| 关联 | M0-E、M1-K10、M1-L、ADR-0002、`apps/mobile`、`apps/desktop`、`crates/sbot-server`、`crates/sbot-daemon`、`scripts/build-mobile-web.sh`、`scripts/build-desktop.sh`、`.github/workflows/ui.yml`、`docs/plan/IMPLEMENTATION-PLAN.md` |
| 范围 | NSH 移动网页端（`/m/`）、GPUI 桌面壳、共享 app/主题/协议复用、构建与 CI。不含 iOS/Android 原生打包、APNs/FCM、生物识别与离线推送。 |

## 背景

ADR-0002 在 2026-12-03 决定 Web 优先，把 GPUI 桌面与 NSH 原生壳后移，理由是 `nshm`/`nsh-platform-gpui` 当时不是可直接依赖的公开包、嵌入 API 未验证。2026-12-04 复核时前提已变化：

- `longbridge/nsh` v0.8.0 提供预构建 CLI（macOS/Linux/Windows）与公开的 `nsh-platform-gpui 0.8.0`、`nsh-platform-web 0.8.0`、`nsh-base` 等 crate；
- 本机 WSL2/WSLg 上，`nsh-platform-gpui 0.8.0` + `gpui-fast-platform 0.1.19` 的最小 GPUI 宿主可以编译并跑到首帧（Vulkan llvmpipe），无需 GTK/WebKit；
- 现有 `packages/ui-tokens`/`ui-core` 已经可被不同 shell 复用，`crates/sbot-server` 已能提供 `/rpc`、`/api/session` 与静态资源。

因此恢复产品要求的“桌面 GPUI + 移动 NSH Web”交付，同时保持 Web 控制台不变。

## 决策

| 决策 | 内容 |
|---|---|
| 单一 app 源 | `apps/mobile` 是移动网页端与桌面端的**同一份** NSH TSX app：`App.tsx`、screens、`lib/rpc.ts`、`lib/auth.ts`。桌面不再重写屏幕；桌面只提供窗口、host 参数与平台能力。 |
| NSH 版本 | 锁定 **0.8.0**（CLI 与 crate 同版本）。产品文档原先的 0.7.x 版本要求随本次实现升级；`nsh-platform-gpui` 的默认 `webview`/`video` 特性关闭，只启用 `js`，避免引入 GTK/WebKit/GStreamer。 |
| 移动网页端 | `nsh package --target web` 产出静态站点，daemon 在 `/m/`、`/m/` 子路径提供：`index.html` 与 SPA 路由不缓存、内容哈希资源长缓存、`application/wasm` 正确 MIME、路径穿越拒绝、目录缺失返回 503 并提示构建命令。 |
| 静态资源位置 | 运行时目录而非编译期嵌入：`--mobile-web-dir` / `SBOT_MOBILE_WEB_DIR`，默认 `<data_dir>/mobile-web`。构建脚本输出 `apps/mobile/dist`；CI 作为工件上传。这样 `cargo build` 不依赖 NSH 工具链，仓库也不提交 6.5 MB 生成物。 |
| CSP | `/m/` 使用独立 CSP：`script-src 'self' 'wasm-unsafe-eval' blob: 'unsafe-inline'`、`connect-src 'self'`；原 Web 控制台 CSP 不变。 |
| 桌面壳 | `apps/desktop` 是独立的 GPUI 二进制（不加入根 workspace，避免把 GPUI 依赖拖进 `cargo test --workspace`）：`nsh-platform-gpui 0.8.0` + `gpui-fast-platform 0.1.19` + `zed-font-kit`（`source-fontconfig-dlopen`），一个窗口内嵌一个 `AppView`。 |
| 桌面加载 | `nsh build apps/mobile/App.tsx --release` 生成的 `bundle.js` 由桌面 host 读取（`SBOT_NSH_BUNDLE` → exe 旁 → `apps/desktop/assets` → `apps/mobile/.nsh/out`），通过 `Bundle::source` 交给 `AppView`。 |
| 桌面 host 参数 | host 在加载前 `set_params({daemon_url, token})`；app 的 `resolveDaemonBase()` 优先使用 `host.params.daemon_url`，`resolveInitialToken()` 优先使用 `host.params.token`。令牌来源：`SBOT_TOKEN` → `$SBOT_DATA_DIR/local.token` → `~/.sbot/local.token` → XDG data dir；只记录来源名，不记录值。 |
| Web 鉴权与 URL | 移动网页在浏览器中与 daemon 同源：本机从 `/api/session` 自动取得本地令牌；远程访问显示配对/令牌输入页。NSH Web 的 app 代码运行在不透明 origin（`"null"`）的 sandbox realm，因此有 location 但 origin 非 http(s) 时使用根绝对路径 `/rpc`；无 location（headless 测试）回退 `http://127.0.0.1:8787`。 |
| 共享资源 | 主题由 `scripts/gen-nsh-theme.mjs` 从 `packages/ui-tokens/tokens.json` 生成 `theme.ts`/`theme.json`（`--check` 进 CI）；`lib/labels.ts` 直接复用 `packages/ui-core/src/format.mjs` 的 `formatCost/formatDuration/formatCount/countdown`；两端共用 `sbot-client` 的 JSON-RPC 协议与 `/api/session`。 |
| 页面范围（本期） | 收件箱（安静时段/待决策/待补充/待批准/完成/异常）、任务列表与详情（时间线/停止/回执撤销）、审批详情（R2/R3 二次码）、新建任务、设备、我的、每日简报、项目 M2 占位、配对/令牌。产品 M1-L 的桌面原生专属项与 M1-K10 的推送/离线缓存留给后续。 |
| 设计对齐 | 视觉按 `design/preview/` 的深色驾驶舱实现：响应式字号（手机 32/22/15，桌面 25/17/12.5）、线图标、分组卡、风险徽章、预算条与底部浮层导航。窗口 ≥1040pt 时同一份屏幕切换为三栏 Shell（顶栏/侧栏/主区/上下文检查器/状态栏），窄屏回落为五个底部标签。没有数据来源的进度、成员和项目指标不伪造；M2 入口明确标注“M2”。 |
| CI | `UI` workflow 增加 `apps/mobile` job：安装 NSH `v0.8.0`、`gen-nsh-theme --check`、`nsh test`、构建 dist、上传工件。桌面构建单独 job（GPUI 依赖与系统库较重），不阻塞现有 Rust 门禁。 |
| ADR-0002 关系 | ADR-0002 关于“GPUI/NSH 后移”的结论由本 ADR 取代；Web 控制台仍保留为桌面浏览器与兼容入口，`/m/` 是手机优先入口。 |

## 实现补充（2026-12-04）

- 桌面与手机共用 `components/ui.tsx` 的响应式组件：`isWide()` 读取 NSH 的 `windowSize()`，在 GPUI 窗口与浏览器里使用同一断点（1040pt）。
- 底部导航固定为：收件箱、项目（M2）、任务、设备、我。审批不再单独占 Tab，而是从收件箱卡片、任务“去审批”或任务详情进入审批详情；每日简报从收件箱安静时段卡与“我”进入。
- 详情页隐藏底部标签，保留返回头与底部动作区；桌面详情保留侧栏与状态栏。
- 配对页支持三种路径：`/api/session` 本机自动配对、桌面配对链接（含 `sid`）+ 6 位确认码、能力令牌粘贴。二维码扫描仍属 M2。
- Playwright 以 390×844 与 1180×780 两种视口、以及 `nsh test` 的宽视口回归测试验证了布局切换。

## 后果

- 手机与桌面共用同一份 TSX 屏幕与 RPC 逻辑，避免“桌面重写一遍”的架构违规；代价是 GPUI 桌面完全依赖 NSH 的 GPUI 后端，NSH 升级需要回归。
- 移动 Web 首包约 6.5 MB（未压缩 wasm/js），由 daemon 本机/隧道传输；后续可启用 gzip/br 或裁剪运行时。本轮不做，以免增加静态服务的复杂度。
- 桌面调试构建很重（GPUI 依赖约 13 分钟、target 数 GB）；CI 使用缓存并单独 job。桌面发布包尚未生成安装器/签名，本轮交付可运行二进制。
- 运行时目录方案让 `cargo build` 与 NSH 解耦；代价是安装器/发布包必须显式携带 `apps/mobile/dist`（已写入 README，打包脚本后续补）。
- 远程手机仍是“浏览器 + 配对令牌”，没有 PWA/推送/生物识别；这些属于 M2-C。
- 不引入 iOS/Android 原生工程；`apps/mobile` 的 TSX 可继续作为 M2 NSH 原生壳的源，但需要在 macOS/Xcode 与 Android SDK 环境验证。
- 本 ADR 不修改 `docs/plan/IMPLEMENTATION-PLAN.md` 的既有勾选项；桌面/移动进度由计划顶部新增的 D1–D6 跟踪。
