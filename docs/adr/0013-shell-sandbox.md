# ADR-0013：shell 沙箱与资源限制

| 项目 | 内容 |
|---|---|
| 状态 | Accepted |
| 日期 | 2026-12-03 |
| 关联 | M1-D5、ARCHITECTURE §4.7 |

## 背景

M1 要求文件系统仅工作区/临时目录、默认禁网、CPU/内存/进程/时长上限。跨平台机制差异大，
且 CI 需要在 Linux/macOS/Windows 上可重复。

## 决策

1. 沙箱默认开启，只作用于 `shell.exec` 子进程；不限制 Core 进程本身。
2. Linux 使用 Landlock（pre_exec 中 `restrict_self`）：`read_roots` 读+执行、`write_roots`
   读+写；ABI>=4 且策略为 Deny 时限制 TCP bind/connect。内核不支持时明确返回
   `supported=false`，命令仍带资源限制运行。
3. macOS 使用 `/usr/bin/sandbox-exec` + Seatbelt profile（deny default、allow process/
   sysctl/mach、按根目录 allow file-read/write、deny network）。执行用户命令前先用
   `/bin/sh -c 'exit 0'` 探测 profile；探测失败则显式回退并报告 `fallback=true`，避免
   “神秘失败”。仅允许按根目录而非按域名放行网络。
4. Windows 暂未实现 AppContainer/Job Object 隔离，状态明确 `supported=false`；不伪装隔离。
5. Unix 资源限制在 pre_exec 中设置：`RLIMIT_CPU`、`RLIMIT_NPROC`（按 UID 现有任务数 +
   1024 headroom）、`RLIMIT_AS` **仅 Linux**。macOS 的 dyld shared cache 会占用数 GB
   虚拟地址空间，1 GiB `RLIMIT_AS` 会让 `/bin/sh` 在 exec 前失败，因此 macOS 不设 AS 上限。
6. shell 结果 metadata 始终报告 `supported/mechanism/network/filesystem/limits/fallback/
   reason`；任何未强制执行的维度必须显式为 false/unsupported，不能静默。
7. 沙箱不是唯一边界：路径解析、HTTP 私网阻断、策略/审批与凭据脱敏仍然独立生效。

## 后果

- Linux/macOS 具备文件系统隔离与（部分）网络限制；Windows 目前只有进程级防护。
- macOS 内存上限不可用、Linux UDP/Unix socket 不受限、域名 allowlist 不可表达，这些均在
  metadata 与 README 中标注。
- profile 探测增加一次极短的子进程启动；换取可诊断的回退行为。
