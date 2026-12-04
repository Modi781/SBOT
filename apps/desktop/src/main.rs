//! SBOT desktop shell: one GPUI window embedding the shared NSH app from
//! `apps/mobile` through `nsh-platform-gpui`.
//!
//! The daemon address and the local token reach the app as host launch
//! parameters (`host.params` in JS), so the bundle stays the same one the
//! mobile web build uses. Without a token the app shows its pairing screen.

use std::path::{Path, PathBuf};
use std::process::ExitCode;

use nsh_platform_gpui::gpui::{
    AppContext, Bounds, TitlebarOptions, WindowBounds, WindowOptions, point, px, size,
};
use nsh_platform_gpui::{App, AppOptions, AppView, AssetBase, Bundle};

mod bridge;

const APP_ID: &str = "dev.sbot.desktop";
const WINDOW_TITLE: &str = "SBOT";
// The design's 1440x900 cockpit is capped by the display's usable area minus
// the titlebar/borders, so a 1440x900 display still shows the three-column
// layout (216 + main + 324).
const WINDOW_WIDTH: f32 = 1440.0;
const WINDOW_HEIGHT: f32 = 900.0;
const DEFAULT_DAEMON_URL: &str = "http://127.0.0.1:8787";
const TOKEN_FILE: &str = "local.token";

/// Where the local token came from. Logged as a word so the token's origin is
/// diagnosable without ever printing the token itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TokenSource {
    Env,
    DataDir,
    Home,
    Xdg,
    None,
}

impl TokenSource {
    fn as_str(self) -> &'static str {
        match self {
            TokenSource::Env => "env",
            TokenSource::DataDir => "data-dir",
            TokenSource::Home => "home",
            TokenSource::Xdg => "xdg",
            TokenSource::None => "none",
        }
    }
}

/// The candidate token files, in precedence order: `$SBOT_DATA_DIR`, the
/// per-user `~/.sbot`, then `$XDG_DATA_HOME` (default `~/.local/share`).
/// Pure: it only builds paths, so it can be unit tested without touching the
/// process environment or the filesystem.
fn token_candidates(
    data_dir: Option<&Path>,
    home_dir: Option<&Path>,
    xdg_data_home: Option<&Path>,
) -> Vec<(PathBuf, TokenSource)> {
    let mut candidates = Vec::new();
    if let Some(dir) = data_dir {
        candidates.push((dir.join(TOKEN_FILE), TokenSource::DataDir));
    }
    if let Some(home) = home_dir {
        candidates.push((home.join(".sbot").join(TOKEN_FILE), TokenSource::Home));
    }
    let xdg_base = match xdg_data_home {
        Some(dir) => Some(dir.to_path_buf()),
        None => home_dir.map(|home| home.join(".local").join("share")),
    };
    if let Some(base) = xdg_base {
        candidates.push((base.join("sbot").join(TOKEN_FILE), TokenSource::Xdg));
    }
    candidates
}

/// Picks the first non-empty value: the environment's, then the candidate
/// files in order. `read` supplies a file's contents (IO in the caller, a
/// table in tests), and whitespace-only values are ignored everywhere.
fn select_token(
    env_token: Option<String>,
    candidates: &[(PathBuf, TokenSource)],
    read: impl Fn(&Path) -> Option<String>,
) -> (Option<String>, TokenSource) {
    if let Some(value) = env_token
        .as_deref()
        .map(str::trim)
        .filter(|v| !v.is_empty())
    {
        return (Some(value.to_owned()), TokenSource::Env);
    }
    for (path, source) in candidates {
        let value = read(path).map(|text| text.trim().to_owned());
        if let Some(value) = value.filter(|v| !v.is_empty()) {
            return (Some(value), *source);
        }
    }
    (None, TokenSource::None)
}

/// The bundle locations to try, in precedence order: `SBOT_NSH_BUNDLE`, then
/// `<exe_dir>/bundle.js`, then the two in-repo build outputs relative to the
/// current directory. Pure path building for the unit test.
fn bundle_candidates(
    env_bundle: Option<&Path>,
    exe_dir: Option<&Path>,
    cwd: Option<&Path>,
) -> Vec<PathBuf> {
    let mut candidates = Vec::new();
    if let Some(path) = env_bundle {
        candidates.push(path.to_path_buf());
    }
    if let Some(dir) = exe_dir {
        candidates.push(dir.join("bundle.js"));
    }
    if let Some(dir) = cwd {
        candidates.push(
            dir.join("apps")
                .join("desktop")
                .join("assets")
                .join("bundle.js"),
        );
        candidates.push(
            dir.join("apps")
                .join("mobile")
                .join(".nsh")
                .join("out")
                .join("bundle.js"),
        );
    }
    candidates
}

fn find_bundle(candidates: &[PathBuf]) -> Option<PathBuf> {
    candidates.iter().find(|path| path.is_file()).cloned()
}

fn env_non_empty(name: &str) -> Option<String> {
    std::env::var(name)
        .ok()
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty())
}

fn load_token() -> (Option<String>, TokenSource) {
    let data_dir = env_non_empty("SBOT_DATA_DIR").map(PathBuf::from);
    let home_dir = env_non_empty("HOME").map(PathBuf::from);
    let xdg_data_home = env_non_empty("XDG_DATA_HOME").map(PathBuf::from);
    let candidates = token_candidates(
        data_dir.as_deref(),
        home_dir.as_deref(),
        xdg_data_home.as_deref(),
    );
    select_token(env_non_empty("SBOT_TOKEN"), &candidates, |path| {
        std::fs::read_to_string(path).ok()
    })
}

struct Logger;

impl log::Log for Logger {
    fn enabled(&self, metadata: &log::Metadata<'_>) -> bool {
        metadata.level() <= log::Level::Info
    }

    fn log(&self, record: &log::Record<'_>) {
        if self.enabled(record.metadata()) {
            eprintln!(
                "{:>5} {}: {}",
                record.level(),
                record.target(),
                record.args()
            );
        }
    }

    fn flush(&self) {}
}

static LOGGER: Logger = Logger;

fn install_logger() {
    let _ = log::set_logger(&LOGGER);
    log::set_max_level(log::LevelFilter::Info);
}

fn main() -> ExitCode {
    install_logger();

    let cwd = std::env::current_dir().ok();
    let exe_dir = std::env::current_exe()
        .ok()
        .and_then(|path| path.parent().map(Path::to_path_buf));
    let env_bundle = env_non_empty("SBOT_NSH_BUNDLE").map(PathBuf::from);
    let candidates = bundle_candidates(env_bundle.as_deref(), exe_dir.as_deref(), cwd.as_deref());
    let bundle_path = match find_bundle(&candidates) {
        Some(path) => path,
        None => {
            eprintln!("error: no NSH bundle found. Looked at:");
            for path in &candidates {
                eprintln!("  {}", path.display());
            }
            eprintln!();
            eprintln!("Build it first with: scripts/build-desktop.sh");
            eprintln!("or point SBOT_NSH_BUNDLE at an existing bundle.js.");
            return ExitCode::FAILURE;
        }
    };
    // `Bundle::read` also loads the sibling capabilities.json/app.json that
    // `nsh build` emits, so `capabilities.host` grants the bridge functions.
    let bundle = match Bundle::read(&bundle_path) {
        Ok(bundle) => bundle,
        Err(error) => {
            eprintln!(
                "error: cannot read the NSH bundle {}: {error}",
                bundle_path.display()
            );
            eprintln!("Rebuild it with: scripts/build-desktop.sh");
            return ExitCode::FAILURE;
        }
    };

    let daemon_url =
        env_non_empty("SBOT_DESKTOP_URL").unwrap_or_else(|| DEFAULT_DAEMON_URL.to_owned());
    let (token, token_source) = load_token();

    log::info!("daemon url: {daemon_url}");
    log::info!("token source: {}", token_source.as_str());
    log::info!("bundle: {}", bundle_path.display());
    if token.is_none() {
        log::warn!(
            "no local token found; the app will show the pairing screen \
             (set SBOT_TOKEN, SBOT_DATA_DIR, or pair in the app)"
        );
    }

    nsh_platform_gpui::set_ui_sets(vec![nsh_base::registry()]);

    let bundle = bundle.with_app_id(Some(APP_ID));
    let view_daemon_url = daemon_url.clone();
    let view_token = token.clone();
    // `asset:/...` URLs in the bundle resolve next to it: `nsh build`
    // emits a sibling `assets/` tree for icons and other bundled files.
    // `nsh build` writes the imported `assets/...` tree under an `assets/`
    // directory next to the bundle, so `asset:/assets/icons/x.svg` resolves
    // from `<bundle dir>/assets`.
    let view_asset_base = bundle_path
        .parent()
        .map(|dir| AssetBase::Directory(dir.join("assets")));

    gpui_platform::application().run(move |cx| {
        // Fit the design window to the display's usable area in points: DPI
        // scaling can make a 1440x900-point window larger than the screen.
        let display = cx
            .primary_display()
            .map(|display| display.visible_bounds())
            .unwrap_or_else(|| {
                Bounds::new(
                    point(px(0.0), px(0.0)),
                    size(px(WINDOW_WIDTH), px(WINDOW_HEIGHT)),
                )
            });
        // Leave room for the titlebar and window borders so the client area
        // still shows the full layout on a 1440x900 display.
        let window_width = (display.size.width.as_f32() - 48.0).clamp(960.0, WINDOW_WIDTH);
        let window_height = (display.size.height.as_f32() - 72.0).clamp(600.0, WINDOW_HEIGHT);
        log::info!(
            "window: {window_width}x{window_height} pt (display {:?})",
            display.size
        );
        let bounds = Bounds::centered(None, size(px(window_width), px(window_height)), cx);
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            titlebar: Some(TitlebarOptions {
                title: Some(WINDOW_TITLE.into()),
                ..Default::default()
            }),
            app_id: Some(APP_ID.to_owned()),
            ..Default::default()
        };

        let window_handle = match cx.open_window(options, move |window, cx| {
            log::debug!(
                "window scale factor: {} bounds: {:?} viewport: {:?}",
                window.scale_factor(),
                window.bounds(),
                window.viewport_size()
            );
            cx.new(|cx| {
                let options = AppOptions {
                    app_id: APP_ID.to_owned(),
                    title: WINDOW_TITLE.to_owned(),
                    size: (window_width as i32, window_height as i32),
                    inline_root: true,
                    asset_base: view_asset_base.clone(),
                    ..AppOptions::default()
                };
                let view = AppView::new(options, window, cx);
                view.on_error(|message| log::error!("nsh app error: {message}"));

                // Electron-style bridge: the shell owns the daemon token and
                // the event stream; the app calls `sbot.invoke` / `sbot.subscribe`
                // and hears `sbot.event` pushes.
                bridge::install(view.host(), view_daemon_url.clone(), view_token.clone());

                let mut params = serde_json::Map::new();
                params.insert(
                    "daemon_url".to_owned(),
                    serde_json::Value::String(view_daemon_url.clone()),
                );
                params.insert(
                    "transport".to_owned(),
                    serde_json::Value::String("ipc".to_owned()),
                );
                if let Some(token) = &view_token {
                    params.insert("token".to_owned(), serde_json::Value::String(token.clone()));
                }
                view.host().set_params(params);
                view.load(App::Js(bundle));
                log::info!("nsh app loaded in the SBOT window");
                view
            })
        }) {
            Ok(handle) => handle,
            Err(error) => {
                log::error!("could not open the SBOT window: {error}");
                cx.quit();
                return;
            }
        };

        // The app may open windows of its own; only this shell window's close
        // ends the process.
        let main_window = window_handle.window_id();
        cx.on_window_closed(move |cx, id| {
            if id == main_window {
                cx.quit();
            }
        })
        .detach();
    });

    ExitCode::SUCCESS
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn token_candidates_follow_the_documented_precedence() {
        let candidates = token_candidates(
            Some(Path::new("/data")),
            Some(Path::new("/home/me")),
            Some(Path::new("/xdg")),
        );
        let paths: Vec<_> = candidates.iter().map(|(path, _)| path.clone()).collect();
        assert_eq!(
            paths,
            vec![
                PathBuf::from("/data/local.token"),
                PathBuf::from("/home/me/.sbot/local.token"),
                PathBuf::from("/xdg/sbot/local.token"),
            ]
        );
        let sources: Vec<_> = candidates.iter().map(|(_, source)| *source).collect();
        assert_eq!(
            sources,
            vec![TokenSource::DataDir, TokenSource::Home, TokenSource::Xdg]
        );
    }

    #[test]
    fn token_candidates_default_xdg_to_the_home_directory() {
        let candidates = token_candidates(None, Some(Path::new("/home/me")), None);
        assert_eq!(
            candidates,
            vec![
                (
                    PathBuf::from("/home/me/.sbot/local.token"),
                    TokenSource::Home
                ),
                (
                    PathBuf::from("/home/me/.local/share/sbot/local.token"),
                    TokenSource::Xdg
                ),
            ]
        );
        assert!(token_candidates(None, None, None).is_empty());
    }

    #[test]
    fn token_selection_prefers_env_then_candidate_files() {
        let candidates = token_candidates(
            Some(Path::new("/data")),
            Some(Path::new("/home/me")),
            Some(Path::new("/xdg")),
        );

        let (token, source) = select_token(Some("  from-env  ".to_owned()), &candidates, |_| {
            Some("from-file".to_owned())
        });
        assert_eq!(token.as_deref(), Some("from-env"));
        assert_eq!(source, TokenSource::Env);

        let (token, source) = select_token(None, &candidates, |path| {
            (path == Path::new("/data/local.token")).then(|| "  from-data\n".to_owned())
        });
        assert_eq!(token.as_deref(), Some("from-data"));
        assert_eq!(source, TokenSource::DataDir);

        let (token, source) = select_token(Some("   ".to_owned()), &candidates, |path| {
            (path == Path::new("/home/me/.sbot/local.token")).then(|| "home-token".to_owned())
        });
        assert_eq!(token.as_deref(), Some("home-token"));
        assert_eq!(source, TokenSource::Home);

        let (token, source) = select_token(None, &candidates, |_| None);
        assert_eq!(token, None);
        assert_eq!(source, TokenSource::None);
    }

    #[test]
    fn bundle_candidates_follow_the_documented_precedence() {
        let candidates = bundle_candidates(
            Some(Path::new("/bundles/custom.js")),
            Some(Path::new("/opt/sbot")),
            Some(Path::new("/repo")),
        );
        assert_eq!(
            candidates,
            vec![
                PathBuf::from("/bundles/custom.js"),
                PathBuf::from("/opt/sbot/bundle.js"),
                PathBuf::from("/repo/apps/desktop/assets/bundle.js"),
                PathBuf::from("/repo/apps/mobile/.nsh/out/bundle.js"),
            ]
        );

        let no_env = bundle_candidates(None, Some(Path::new("/opt/sbot")), None);
        assert_eq!(no_env, vec![PathBuf::from("/opt/sbot/bundle.js")]);
        assert!(bundle_candidates(None, None, None).is_empty());
    }
}
