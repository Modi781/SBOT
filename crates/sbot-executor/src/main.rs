//! `sbot-executor` CLI: enroll once, then run a stateless device executor.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use clap::{Parser, Subcommand};
use sbot_domain::{DeviceId, WorkspaceId};
use sbot_executor::{EnrollmentConfig, ExecutorRuntimeConfig, enroll_executor, run_executor};
use sbot_tools::ToolRegistry;
use tokio_util::sync::CancellationToken;

#[derive(Debug, Parser)]
#[command(name = "sbot-executor", version, about = "SBOT remote device executor")]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Debug, Subcommand)]
enum Command {
    /// Run the executor, connecting to Core and reconnecting automatically.
    Run(RunArgs),
    /// Enroll with a one-time ticket and write the certificate material.
    Enroll(EnrollArgs),
}

#[derive(Debug, clap::Args)]
struct RunArgs {
    /// Core executor listener, e.g. `127.0.0.1:8788`.
    #[arg(long)]
    core: String,
    /// TLS server name (the Core executor certificate covers `localhost`).
    #[arg(long, default_value = "localhost")]
    server_name: String,
    #[arg(long)]
    device_id: String,
    #[arg(long)]
    workspace_id: String,
    /// Directory that file/process tools are confined to.
    #[arg(long)]
    workspace_root: PathBuf,
    /// Core executor CA certificate PEM.
    #[arg(long)]
    ca_cert: PathBuf,
    /// Device client certificate PEM.
    #[arg(long)]
    cert: PathBuf,
    /// Device client private key PEM.
    #[arg(long)]
    key: PathBuf,
    #[arg(long, default_value = "sbot-executor")]
    name: String,
    #[arg(long, default_value = std::env::consts::OS)]
    platform: String,
    /// Comma-separated tool allowlist; defaults to every built-in tool.
    #[arg(long)]
    tools: Option<String>,
    /// Comma-separated HTTP egress allowlist; empty allows any public host.
    #[arg(long, value_delimiter = ',')]
    network_allowlist: Vec<String>,
}

#[derive(Debug, clap::Args)]
struct EnrollArgs {
    #[arg(long)]
    core: String,
    #[arg(long, default_value = "localhost")]
    server_name: String,
    /// One-time enrollment ticket issued by Core.
    #[arg(long)]
    token: String,
    #[arg(long)]
    device_id: String,
    #[arg(long)]
    workspace_id: String,
    /// Core executor CA certificate PEM.
    #[arg(long)]
    ca_cert: PathBuf,
    /// Directory to write `cert.pem`, `key.pem` and `ca.pem`.
    #[arg(long)]
    out_dir: PathBuf,
    #[arg(long, default_value = "sbot-executor")]
    name: String,
    #[arg(long, default_value = std::env::consts::OS)]
    platform: String,
    #[arg(long)]
    force: bool,
}

#[tokio::main]
async fn main() -> Result<()> {
    let cli = Cli::parse();
    match cli.command {
        Command::Run(args) => run(args).await,
        Command::Enroll(args) => enroll(args).await,
    }
}

async fn run(args: RunArgs) -> Result<()> {
    let device_id: DeviceId = args.device_id.parse().context("invalid --device-id")?;
    let workspace_id: WorkspaceId = args
        .workspace_id
        .parse()
        .context("invalid --workspace-id")?;
    let ca_pem = read_pem(&args.ca_cert)?;
    let client_cert_pem = read_pem(&args.cert)?;
    let client_key_pem = read_pem(&args.key)?;

    let mut registry = ToolRegistry::builtin();
    if let Some(allowed) = args.tools.as_deref() {
        let allowed: BTreeSet<&str> = allowed
            .split(',')
            .map(str::trim)
            .filter(|name| !name.is_empty())
            .collect();
        let base = ToolRegistry::builtin();
        let mut filtered = ToolRegistry::new();
        for name in allowed {
            let Some(tool) = base.get(name) else {
                bail!("unknown tool in --tools: {name}");
            };
            filtered.register_arc(tool);
        }
        registry = filtered;
    }

    let config = ExecutorRuntimeConfig {
        core: args.core.clone(),
        server_name: args.server_name,
        device_id,
        workspace_id,
        name: args.name,
        platform: args.platform,
        version: env!("CARGO_PKG_VERSION").to_owned(),
        workspace_root: args.workspace_root.clone(),
        ca_pem,
        client_cert_pem,
        client_key_pem,
        network_allowlist: args.network_allowlist.clone(),
        tools: std::sync::Arc::new(registry),
    };
    let cancel = CancellationToken::new();
    let shutdown = cancel.clone();
    tokio::spawn(async move {
        if tokio::signal::ctrl_c().await.is_ok() {
            tracing::info!("shutdown requested");
            shutdown.cancel();
        }
    });
    tracing::info!(
        core = %args.core,
        device = %device_id,
        workspace = %args.workspace_root.display(),
        "starting executor"
    );
    run_executor(config, cancel).await?;
    Ok(())
}

async fn enroll(args: EnrollArgs) -> Result<()> {
    let device_id: DeviceId = args.device_id.parse().context("invalid --device-id")?;
    let workspace_id: WorkspaceId = args
        .workspace_id
        .parse()
        .context("invalid --workspace-id")?;
    let ca_pem = read_pem(&args.ca_cert)?;
    let config = EnrollmentConfig {
        core: args.core,
        server_name: args.server_name,
        ca_pem,
        token: args.token,
        device_id,
        workspace_id,
        name: args.name,
        platform: args.platform,
        version: env!("CARGO_PKG_VERSION").to_owned(),
    };
    let material = enroll_executor(config).await?;
    std::fs::create_dir_all(&args.out_dir)
        .with_context(|| format!("creating {}", args.out_dir.display()))?;
    write_file(
        &args.out_dir.join("cert.pem"),
        &material.certificate_pem,
        false,
        args.force,
    )?;
    write_file(
        &args.out_dir.join("key.pem"),
        &material.key_pem,
        true,
        args.force,
    )?;
    write_file(
        &args.out_dir.join("ca.pem"),
        &material.ca_pem,
        false,
        args.force,
    )?;
    println!(
        "enrolled device {device_id}; certificates written to {} (expires at unix {})",
        args.out_dir.display(),
        material.expires_at
    );
    println!(
        "run: sbot-executor run --core <host:port> --device-id {device_id} --workspace-id {workspace_id} \
         --workspace-root <dir> --ca-cert {}/ca.pem --cert {}/cert.pem --key {}/key.pem",
        args.out_dir.display(),
        args.out_dir.display(),
        args.out_dir.display()
    );
    Ok(())
}

fn read_pem(path: &Path) -> Result<String> {
    std::fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))
}

fn write_file(path: &Path, value: &str, secret: bool, force: bool) -> Result<()> {
    if path.exists() && !force {
        bail!(
            "{} already exists; pass --force to overwrite",
            path.display()
        );
    }
    std::fs::write(path, value).with_context(|| format!("writing {}", path.display()))?;
    #[cfg(unix)]
    if secret {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))
            .with_context(|| format!("restricting {}", path.display()))?;
    }
    #[cfg(not(unix))]
    let _ = secret;
    Ok(())
}
