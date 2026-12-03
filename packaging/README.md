# SBOT 服务与打包（M1-N1/N2 基线）

当前仓库提供单机服务托管模板；安装包签名、公证与自动更新属于后续里程碑。

## Linux (systemd/user)

```bash
cargo build --release
install -m 0755 target/release/sbotd ~/.local/bin/sbotd
mkdir -p ~/.config/systemd/user
cp packaging/systemd/sbotd.service ~/.config/systemd/user/
systemctl --user daemon-reload
systemctl --user enable --now sbotd
systemctl --user status sbotd
journalctl --user -u sbotd -f
```

将 Provider Key 放在 `~/.sbot/sbotd.env`（`chmod 600`）并在 unit 中取消
`EnvironmentFile=` 注释，不要把密钥写进仓库或 unit。

## macOS (launchd)

```bash
cargo build --release
install -m 0755 target/release/sbotd /usr/local/bin/sbotd
mkdir -p ~/.sbot/logs
cp packaging/launchd/dev.sbot.sbotd.plist ~/Library/LaunchAgents/
launchctl load -w ~/Library/LaunchAgents/dev.sbot.sbotd.plist
launchctl list | grep sbotd
```

## Windows (Service)

以管理员 PowerShell 运行：

```powershell
cargo build --release
.\packaging\windows\install-service.ps1 -Sbotd "$PWD\target\release\sbotd.exe"
Get-Service SBOTD
```

## 数据目录

- SQLite、`local.token`（0600）、`.sbotmem` 备份：`~/.sbot`（`$SBOT_DATA_DIR` 可覆盖）。
- 工具可读写范围：`--workspace-root`；不会自动上传文件内容。
- 重启 daemon 后事件日志恢复；未完成 Run 由 Watchdog 检测/标记。
