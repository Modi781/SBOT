# SBOT desktop shell

A GPUI window that runs the same NSH app as the mobile client. The window
hosts one `nsh_platform_gpui::AppView`; the daemon URL and local token reach
the app as host launch parameters (`host.params`), so `apps/mobile` needs no
desktop-specific code.

The shell adapts its window to the display's usable area (the design is
1440x900; titlebar and DPI are accounted for), loads the bundle's SVG icons
from `<bundle dir>/assets`, and embeds the same NSH app the phone page runs.
On Windows the binary is `sbot-desktop.exe`.

This is a **standalone Cargo workspace** (`[workspace]` in its `Cargo.toml`):
building it does not touch the repository's root `Cargo.toml`, `Cargo.lock`
or `cargo test --workspace`. Its own `Cargo.lock` is committed.

## Prerequisites

- Rust stable (the GPUI stack needs a recent stable; tested with 1.99).
- Windows 10 1809+ or Windows 11 with a DirectX-capable GPU; the Windows
  build needs no X11/Wayland/fontconfig packages.
- `nsh` 0.8.0 on `PATH`, or via `NSH_BIN`, the first script argument, or the
  development install at `/tmp/sbot-nsh/dist/bin/nsh`.
- Node.js 20+ with npm: `nsh` resolves bare imports (for example `marked`)
  from `apps/mobile/node_modules`, installed from its `package-lock.json`.
- Linux X11/Wayland libraries. Linking needs the unversioned linker names
  `libxkbcommon-x11.so` and `libxcb-xkb.so` (plus `libxkbcommon.so` on some
  distributions). Install the `libxkbcommon-dev`/`libxkbcommon-x11-dev` and
  `libxcb-xkb-dev` packages, or let the build script create symlinks to the
  versioned runtime objects in `apps/desktop/.syslib`.
  `apps/desktop/build.rs` also adds that directory to the link search so
  plain `cargo build`/`cargo test` work after the script ran or the dev
  packages are installed.
- A working GPU stack. WSLg with Mesa llvmpipe (Vulkan) is known to work; the
  EGL probe may log a benign error before falling back to Vulkan.

## Build

Windows (PowerShell or Git Bash):

```sh
(cd apps/mobile && npm ci)
nsh build apps/mobile/App.tsx --release -o apps/desktop/assets
cargo build --manifest-path apps/desktop/Cargo.toml
```

Linux (the script also creates the `.syslib` link names):

```sh
scripts/build-desktop.sh                 # debug
scripts/build-desktop.sh --release       # release
scripts/build-desktop.sh /path/to/nsh --release
```

The script:

1. installs `apps/mobile` dependencies with `npm ci` when they are missing;
2. builds the shared app with `nsh build apps/mobile/App.tsx --release -o
   apps/desktop/assets` (producing `assets/bundle.js`);
3. creates the `.syslib` link names when the target libraries exist;
4. runs `cargo build --manifest-path apps/desktop/Cargo.toml` with
   `LIBRARY_PATH` set, forwarding extra arguments.

Unit tests (token/bundle selection; no display or daemon needed):

```sh
cargo test --manifest-path apps/desktop/Cargo.toml
```

## Run

The repository-level `scripts/start.sh` builds the daemon, the mobile web
bundle and this shell, then starts both; add `--tunnel` for the phone QR flow.

```sh
SBOT_DESKTOP_URL=http://127.0.0.1:8787 \
  apps/desktop/target/debug/sbot-desktop
```

Environment:

| Variable | Meaning |
| --- | --- |
| `SBOT_DESKTOP_URL` | Daemon base URL; default `http://127.0.0.1:8787`. |
| `SBOT_TOKEN` | Local daemon token, highest precedence. |
| `SBOT_DATA_DIR` | Data directory; its `local.token` is the next candidate. |
| `SBOT_NSH_BUNDLE` | Explicit `bundle.js` path. |

Token lookup: `SBOT_TOKEN`, `<SBOT_DATA_DIR>/local.token`,
`~/.sbot/local.token`, then `$XDG_DATA_HOME/sbot/local.token` (default
`~/.local/share/sbot/local.token`). Values are trimmed; the token is never
logged. Without a token the window still opens and the app shows its pairing
screen.

Bundle lookup: `SBOT_NSH_BUNDLE`, `<exe_dir>/bundle.js`,
`<cwd>/apps/desktop/assets/bundle.js`, then
`<cwd>/apps/mobile/.nsh/out/bundle.js`. If none exists the process prints the
looked-at paths, points at `scripts/build-desktop.sh` and exits non-zero.

## NSH features

`nsh-platform-gpui` is built with `default-features = false, features =
["js"]`. The `webview` and `video` features are intentionally off: SBOT's UI
needs neither, and leaving them out avoids the WebKitGTK/GStreamer runtime
and build dependencies.
