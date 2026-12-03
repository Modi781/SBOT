# SBOT packaging and operations

This directory contains the single-host packaging and supervision pieces for
M1-N1/N2/N3 and the operational side of M1-N6/M0-A2. It installs the two
release binaries (`sbot`, `sbotd`) and supervises the daemon with a per-user
service on Linux/macOS or a Windows service. Desktop bundles, auto-update, and
signed installers for the desktop shell are M2 work.

| Path | Purpose |
|---|---|
| `install.sh` | POSIX `sh` installer: binaries, config/data dirs, service |
| `uninstall.sh` | Stops/removes the service and binaries; `--purge` removes data |
| `systemd/sbotd.service` | systemd **user** unit template, rendered by the installer |
| `systemd/cloudflared-sbot.service` | systemd unit template for a named Cloudflare tunnel |
| `launchd/dev.sbot.sbotd.plist` | launchd user agent template, rendered by the installer |
| `launchd/dev.sbot.cloudflared.plist` | launchd template for cloudflared |
| `windows/install-service.ps1` | Windows service for `sbotd` (elevated PowerShell) |
| `windows/install-cloudflared-service.ps1` | Windows service for cloudflared |
| `logrotate/sbotd` | daily/14-day/compressed rotation for file logs |
| `sign-macos.sh` | codesign hardened runtime + optional notarization |
| `sign-windows.ps1` | signtool SHA-256 + RFC 3161 timestamp |

Templates use `@@NAME@@` placeholders. `install.sh` renders them; for the
cloudflared and logrotate templates, substitute them manually as shown below.
Do not commit rendered files containing real tokens, usernames, or paths.

## Build prerequisites

- Rust stable (edition 2024, `rust-version = 1.85`): `rustup show` should match
  `rust-toolchain.toml`. Build with:

  ```bash
  cargo build --release
  ```

  This produces `target/release/sbot` and `target/release/sbotd`.
- Node 24+ only for the web logic tests (`node --test`). It is not needed to
  run the daemon.
- Linux: `systemctl --user` (systemd) for the user service. On headless hosts,
  `loginctl enable-linger "$USER"` keeps the user manager (and sbotd) running
  after logout.
- macOS: Xcode command line tools (`codesign`, `xcrun`, `ditto`, `stapler`) for
  signing/notarization; `launchctl` for the agent.
- Windows: PowerShell 5.1+ for service installation; the Windows SDK
  (`signtool.exe`) only for signing.
- `cloudflared` is **not** bundled. Install it separately only if you need a
  named tunnel or remote access.

## Install and upgrade

Preview first; the installer changes nothing in dry-run mode:

```bash
./packaging/install.sh --dry-run
./packaging/install.sh
```

Options:

| Flag | Default | Meaning |
|---|---|---|
| `--prefix <dir>` | `~/.local` | Binaries go to `<dir>/bin` |
| `--data-dir <dir>` | `~/.local/share/sbot` | SQLite DB, `local.token`, backups, logs |
| `--binary-dir <dir>` | `<repo>/target/release` | Where the built binaries are |
| `--no-service` | off | Install files only; do not install/start a service |
| `--dry-run` | off | Print actions without executing them |

The installer:

1. Verifies `sbot` and `sbotd` exist and are executable; it fails with a
   "run cargo build --release" hint otherwise.
2. Creates `<config-dir>`, the data directory, `logs/`, and the workspace
   directory with mode `0700` (`<config-dir>` defaults to
   `$XDG_CONFIG_HOME/sbot` or `~/.config/sbot`).
3. Installs the binaries with mode `0755`.
4. Copies `config/sbot.example.toml` to `<config-dir>/sbot.toml` with mode
   `0600` **only if the file does not exist**. Re-running the installer is the
   supported upgrade path and never overwrites local config.
5. Renders the service template with absolute paths and installs it in the
   per-user location. On Linux it runs `systemctl --user daemon-reload` and
   `systemctl --user enable --now sbotd`; on macOS it bootstraps and enables
   the launchd agent. Both steps are skipped with `--no-service` and are only
   printed with `--dry-run`.
6. Prints next steps and log/token locations.

Environment overrides: `XDG_CONFIG_HOME`, `SBOT_WORKSPACE_ROOT` (default
`~/sbot-workspace`), and `SBOT_BIND` (default `127.0.0.1:8787`).

Manual start without a service:

```bash
~/.local/bin/sbotd \
  --config ~/.config/sbot/sbot.toml \
  --data-dir ~/.local/share/sbot \
  --workspace-root ~/sbot-workspace \
  --bind 127.0.0.1:8787
```

Provider keys belong in `~/.config/sbot/sbotd.env` (mode `0600`), which the
systemd unit loads if present, or in the environment of the process. Never put
keys in `sbot.toml`, the unit file, or the repository:

```bash
umask 077
printf 'OPENCODE_API_KEY=%s\n' '<key>' > ~/.config/sbot/sbotd.env
```

## Uninstall

```bash
./packaging/uninstall.sh --dry-run
./packaging/uninstall.sh             # keeps config and data
./packaging/uninstall.sh --purge     # DESTRUCTIVE: deletes config and data
```

The uninstaller stops and disables the systemd user unit or bootouts the
launchd agent, removes the unit/agent and `sbot`/`sbotd`, and leaves config,
the SQLite database, `local.token`, and backups alone unless `--purge` is
given. `--purge` never deletes the workspace directory. Override paths with
`--prefix`, `--data-dir`, and `--config-dir` if they were installed elsewhere.

## Services

### Linux: systemd user unit

```bash
systemctl --user status sbotd
systemctl --user restart sbotd
journalctl --user -u sbotd -f
loginctl enable-linger "$USER"   # start at boot without an interactive login
```

The unit runs `sbotd` with `Restart=on-failure`, `RestartSec=2`, `UMask=0077`,
and a graceful `SIGTERM` stop. It uses `ProtectSystem=strict`,
`ProtectHome=read-only`, and `ReadWritePaths=` for only the data directory and
workspace. If you move either directory, re-run the installer so the unit is
re-rendered.

### macOS: launchd user agent

```bash
launchctl print "gui/$(id -u)/dev.sbot.sbotd"
launchctl kickstart -k "gui/$(id -u)/dev.sbot.sbotd"
tail -f ~/.local/share/sbot/logs/sbotd.err.log
```

The plist is installed to `~/Library/LaunchAgents/dev.sbot.sbotd.plist`.
`RunAtLoad` starts it on login; `KeepAlive` restarts it if it exits
unsuccessfully; `ThrottleInterval=10` prevents a tight crash loop. Logs go to
`<data-dir>/logs/sbotd.{out,err}.log` because launchd does not use journald.

### Windows: service

Run an elevated PowerShell from the repository root:

```powershell
cargo build --release
.\packaging\windows\install-service.ps1 `
  -Sbotd "$PWD\target\release\sbotd.exe" `
  -DataDir "C:\ProgramData\SBOT\data" `
  -WorkspaceRoot "C:\ProgramData\SBOT\workspace"
Get-Service SBOTD
sc.exe qfailure SBOTD
```

The script registers an automatic service with restart failure actions
(2s/5s/10s, daily counter reset). Windows services run as LocalSystem by
default; use an explicit `DataDir` under `C:\ProgramData` rather than a user
profile, and adjust the service account with `sc.exe config` if it must access
a user's files. Remove it with `sc.exe stop SBOTD` and `sc.exe delete SBOTD`.

### cloudflared supervision

A named Cloudflare tunnel is optional. Use `cloudflared` in front of the local
`127.0.0.1:8787` listener; the daemon itself never needs a public bind address.
The tunnel token is supplied through the environment or a mode-0600 file, never
in a unit, plist, service command line, or repository.

Linux (systemd user unit):

```bash
# One-time: create the tunnel/token in the Cloudflare dashboard, then store it.
mkdir -p ~/.config/sbot
umask 077
printf 'TUNNEL_TOKEN=%s\n' '<token>' > ~/.config/sbot/cloudflared.env

unit=~/.config/systemd/user/cloudflared-sbot.service
sed -e "s|@@CLOUDFLARED_BIN@@|/usr/local/bin/cloudflared|g" \
    -e "s|@@CONFIG_DIR@@|$HOME/.config/sbot|g" \
    packaging/systemd/cloudflared-sbot.service > "$unit"
chmod 0644 "$unit"
systemctl --user daemon-reload
systemctl --user enable --now cloudflared-sbot
journalctl --user -u cloudflared-sbot -f
```

The unit has `Restart=on-failure`/`RestartSec=5`, starts after
`network-online.target`, and loads `cloudflared.env` if present. It does not
contain the token.

macOS (launchd):

```bash
umask 077
printf '%s\n' '<token>' > ~/.config/sbot/cloudflared.token
sed -e "s|@@CLOUDFLARED_BIN@@|/usr/local/bin/cloudflared|g" \
    -e "s|@@CONFIG_DIR@@|$HOME/.config/sbot|g" \
    -e "s|@@DATA_DIR@@|$HOME/.local/share/sbot|g" \
    packaging/launchd/dev.sbot.cloudflared.plist \
    > ~/Library/LaunchAgents/dev.sbot.cloudflared.plist
launchctl bootstrap "gui/$(id -u)" ~/Library/LaunchAgents/dev.sbot.cloudflared.plist
launchctl enable "gui/$(id -u)/dev.sbot.cloudflared"
```

The plist sets `TUNNEL_TOKEN_FILE`, `KeepAlive=true`, and
`ThrottleInterval=10`. Put the token file at mode `0600`.

Windows (elevated PowerShell):

```powershell
[Environment]::SetEnvironmentVariable('TUNNEL_TOKEN', '<token>', 'Machine')
# Open a NEW elevated shell so the service manager sees the variable.
.\packaging\windows\install-cloudflared-service.ps1
Get-Service SBOTCloudflared
sc.exe qfailure SBOTCloudflared
```

The service command line contains only `cloudflared tunnel --no-autoupdate
run`; the token stays in the machine environment. Failure actions restart it
after 5s/10s/30s with a daily reset.

If you do not have a domain, use a Cloudflare Quick Tunnel instead of a named
tunnel: set `[tunnel] mode = "quick"` and `auto_start = true` in
`sbot.toml`, or start `sbotd --tunnel`. The URL is random, temporary, and TLS
is terminated at Cloudflare. For a fully offline deployment, leave the tunnel
off and use the browser from the same host or a trusted local network.

## Logs and rotation

- systemd: logs go to journald by default. Follow with
  `journalctl --user -u sbotd -f`; cap usage with
  `journalctl --user --vacuum-time=14d` and/or `SystemMaxUse=500M` in
  `journald.conf`. If you prefer files, add
  `StandardOutput=append:%h/.local/share/sbot/logs/sbotd.out.log` (and the
  matching `StandardError`) to a drop-in.
- launchd/manual: files are written to `<data-dir>/logs/`. `logrotate/sbotd`
  rotates `sbotd.{out,err}.log` and `cloudflared.{out,err}.log` daily, keeps
  14 compressed generations, uses `copytruncate` (no reopen signal needed), and
  creates files with mode `0640`:

  ```bash
  sed -e "s|@@DATA_DIR@@|$HOME/.local/share/sbot|g" \
      -e "s|@@USER@@|$USER|g" \
      -e "s|@@GROUP@@|$(id -gn)|g" \
      packaging/logrotate/sbotd | sudo tee /etc/logrotate.d/sbotd >/dev/null
  sudo chmod 0644 /etc/logrotate.d/sbotd
  sudo logrotate -d /etc/logrotate.d/sbotd   # debug, changes nothing
  ```

Keep log retention at 14 days for the M1-N6 disk budget; the idle-memory
(<80MB, excluding model calls) and cold-start (<2s) targets should be checked
with `ps -o rss=` and `time` on the target host.

## Backup and restore

`data-dir` contains the SQLite database, `local.token`, and backups
(`.sbotmem`). The daemon change that adds `--backup-to` and `--restore-from`
exposes them (check `sbotd --help`; builds predating that change should use the
filesystem fallback below):

```bash
# Stop the service for a consistent snapshot, then back up.
systemctl --user stop sbotd
sbotd --data-dir ~/.local/share/sbot \
      --backup-to ~/sbot-backups/2026-12-03
systemctl --user start sbotd

# Restore with the daemon stopped. --force is required because restore
# replaces existing state.
systemctl --user stop sbotd
sbotd --data-dir ~/.local/share/sbot \
      --restore-from ~/sbot-backups/2026-12-03 --force
systemctl --user start sbotd
```

Fallback without those flags: with the service stopped, archive the whole data
directory (`tar -C ~/.local/share -czf sbot-data.tgz sbot`) and restore it to an
empty data directory with the service stopped. Backups contain `local.token`
and conversation/memory data; keep them mode `0600` and encrypt them at rest.
Verify a restore by opening the console, checking task history, and sending a
mock-mode message before trusting it.

## Signing and notarization

No certificate, password, API key, or notary credential is stored in this
repository. Scripts refuse to run when required variables are absent.

macOS (requires a Developer ID Application certificate in the login keychain):

```bash
security find-identity -v -p codesigning
# One-time notary profile (app-specific password recommended):
xcrun notarytool store-credentials SBOT_NOTARY \
  --apple-id "<apple-id>" --team-id "<TEAMID>" --password "<app-specific-password>"

SBOT_MACOS_SIGN_IDENTITY="Developer ID Application: Example (TEAMID)" \
SBOT_MACOS_NOTARY_PROFILE=SBOT_NOTARY \
./packaging/sign-macos.sh target/release/sbot target/release/sbotd
```

`sign-macos.sh` signs every binary with `--options runtime --timestamp`, then,
when `SBOT_MACOS_NOTARY_PROFILE` is set, creates `dist/sbot-macos.zip`, runs
`xcrun notarytool submit --wait`, attempts `xcrun stapler staple` on each
binary (warning if the format cannot hold a ticket), and re-creates the
archive. It finishes with `codesign --verify --strict` and `spctl -a -vv`.
Without the profile it only signs and verifies. Downloaded unsigned builds
show the usual macOS "unidentified developer" prompt; signed/notarized builds
do not (Gatekeeper may still ask for network validation if the ticket is only
online).

Windows (requires the Windows SDK and a `.pfx`):

```powershell
$env:SBOT_WINDOWS_CERT_PATH = "C:\secure\sbot-codesign.pfx"
$cred = Get-Credential -UserName "pfx" -Message "PFX password"
$env:SBOT_WINDOWS_CERT_PASSWORD = $cred.GetNetworkCredential().Password
.\packaging\sign-windows.ps1
# or: .\packaging\sign-windows.ps1 -Path target\release\sbot.exe,target\release\sbotd.exe
```

The script requires both variables, signs with `/fd SHA256` and an RFC 3161
timestamp (`/tr ... /td SHA256`), and verifies with `signtool verify /pa /v`.
It never embeds the password in a file; note that `signtool` itself takes it on
its command line, so run it only on a trusted single-user machine. SmartScreen
reputation builds over time even with a valid signature.

In CI, pass the certificate and identity from encrypted repository secrets;
never commit `.pfx`, `.p12`, keychain exports, or notary passwords.

## CI and security gates (M0-A2)

`.github/workflows/ci.yml` runs:

- `cargo fmt --all -- --check`, `cargo clippy --workspace --all-targets -- -D
  warnings`, and `cargo test --workspace --all-targets` on Ubuntu, macOS, and
  Windows.
- A `web` job on Ubuntu with Node 24 running
  `node --test crates/sbot-server/web/logic.test.mjs`.

`.github/workflows/security.yml` runs on pushes to `main`, pull requests,
weekly (Monday 06:00 UTC), and manually:

- **cargo audit** via `rustsec/audit-check@v2.0.0` against `Cargo.lock`.
- **gitleaks** via `gitleaks/gitleaks-action@v2` with full history
  (`fetch-depth: 0`). Organization-owned repositories must add a
  `GITLEAKS_LICENSE` secret.
- **cargo deny** via `EmbarkStudios/cargo-deny-action@v2` using the root
  `deny.toml`: yanked and unknown-registry/git sources are denied, licenses are
  allow-listed (MIT, Apache-2.0, BSD-2/3-Clause, ISC, Unicode-3.0, Zlib,
  MPL-2.0, CDLA-Permissive-2.0, OpenSSL, and a few other permissive licenses),
  unlicensed/unknown licenses are denied, vulnerabilities are denied by default,
  and unmaintained direct dependencies fail. The config targets cargo-deny
  0.22 used by the action; legacy `vulnerability` and `licenses.unlicensed`
  keys were removed upstream, and `unmaintained` has no `warn` level.

Run the same checks locally if the tools are installed:

```bash
cargo audit
cargo deny check
gitleaks detect --source . --redact
```

## M1-N5 first-run checklist (target: 10 minutes, after the build)

| # | Time | Action | Expected |
|---|---|---|---|
| 1 | 1 min | `./packaging/install.sh --dry-run` then without `--dry-run` | Binaries + config installed, service enabled (or use `--no-service`) |
| 2 | 1 min | `systemctl --user status sbotd` / `launchctl print gui/$(id -u)/dev.sbot.sbotd` / `Get-Service SBOTD` | Running, no crash loop |
| 3 | 1 min | `curl -fsS http://127.0.0.1:8787/health` | HTTP 200 |
| 4 | 1 min | Open <http://127.0.0.1:8787> | Console loads; local browser obtains the token from `/api/session` |
| 5 | 2 min | Submit a task using the default `mock/echo` model | Task moves through running to receipt, no provider key needed |
| 6 | 2 min | Optionally copy `config/providers.example.toml`, set a key in `sbotd.env`, add `model.config_path`, restart | Real model selected; without a key the daemon falls back to mock (`mock_if_missing = true`) |
| 7 | 1 min | `journalctl --user -u sbotd -n 50` or tail the launchd log | Actionable errors, no secrets printed |
| 8 | 1 min | `./packaging/uninstall.sh --dry-run` | Shows only binaries/unit; config and data retained |

Fallbacks for the acceptance run:

| Constraint | Fallback |
|---|---|
| Offline / no network | `--mock` or default `mock/echo`; tunnel off; localhost only |
| No API key | `mock/echo`; `mock_if_missing = true` keeps the console usable |
| No domain / no Cloudflare | leave `[tunnel] mode = "off"`, or use a Quick Tunnel (`--tunnel`) for a temporary URL |
| No systemd/launchd | `--no-service` and run `sbotd` manually; logs to `<data-dir>/logs` when redirected |
| No `cloudflared` | daemon runs normally; only remote access is unavailable |

Errors should name the missing path, variable, or flag and the next command to
run; the installer, signing scripts, and service managers are expected to fail
closed without exposing tokens.

## Troubleshooting

- `sbotd` exits immediately: check `journalctl --user -u sbotd` or
  `<data-dir>/logs/sbotd.err.log`; a bind conflict on `127.0.0.1:8787` is the
  most common cause.
- Service starts but the console cannot connect: confirm `--bind` and the
  rendered `ExecStart` with `systemctl --user cat sbotd`.
- Permission errors after changing `--data-dir`: re-run the installer so the
  unit's `ReadWritePaths=` and the directory modes are updated.
- macOS keeps restarting the agent: inspect `sbotd.err.log`; launchd throttles
  restarts to every 10s.
- Windows service cannot see the tunnel token: set `TUNNEL_TOKEN` at machine
  scope, open a new shell, and restart the service (`Restart-Service
  SBOTCloudflared`).
