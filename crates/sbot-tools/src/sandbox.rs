//! Process sandbox for tool child processes (M1-D5).
//!
//! The sandbox is applied only to the child process started by a tool; the
//! agent process itself is never restricted.
//!
//! Platform mechanisms:
//! - Linux: Landlock filesystem rules (read + execute on `read_roots`,
//!   read + write on `write_roots`) enforced from `CommandExt::pre_exec`.
//!   TCP bind/connect are denied when Landlock ABI >= 4 and the network policy
//!   is [`NetworkPolicy::Deny`]. UDP and Unix sockets are not restricted.
//! - macOS: `/usr/bin/sandbox-exec` with a generated Seatbelt profile. The
//!   profile cannot express a per-domain network allowlist, so allowlist
//!   policies leave the network unrestricted and are reported as unsupported.
//! - Windows: no OS sandbox is applied yet; the status is explicit so callers
//!   never assume isolation. The build still compiles on Windows.
//!
//! Unix resource limits (`RLIMIT_CPU`, `RLIMIT_AS`, `RLIMIT_NPROC`) are applied
//! in the same child hook. They are best-effort kernel limits, not a security
//! boundary on their own.

#[cfg(unix)]
use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::error::ToolError;

/// Default per-process address-space limit.
pub const DEFAULT_MAX_MEMORY_MB: u64 = 1024;
/// Default per-process CPU-time limit.
pub const DEFAULT_MAX_CPU_SECS: u64 = 60;
/// Default per-process tree limit (`RLIMIT_NPROC`).
pub const DEFAULT_MAX_PROCESSES: u32 = 256;

#[cfg(target_os = "linux")]
const SANDBOX_ERROR_PREFIX: &str = "sbot-sandbox:";

/// Network access policy for sandboxed children.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum NetworkPolicy {
    /// Deny all network access where the mechanism can express it.
    #[default]
    Deny,
    /// Host allowlist. Linux Landlock and macOS Seatbelt cannot enforce
    /// per-domain allowlists; such policies are reported as unsupported.
    Allowlist(Vec<String>),
}

impl NetworkPolicy {
    pub fn is_deny(&self) -> bool {
        matches!(self, Self::Deny)
    }

    pub fn hosts(&self) -> &[String] {
        match self {
            Self::Deny => &[],
            Self::Allowlist(hosts) => hosts,
        }
    }

    pub fn label(&self) -> &'static str {
        match self {
            Self::Deny => "deny",
            Self::Allowlist(_) => "allowlist",
        }
    }
}

/// Sandbox policy carried by [`crate::context::ToolContext`].
///
/// `Default` enables the sandbox with the platform default roots and limits.
/// A caller can disable it per invocation with `enabled = false`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SandboxPolicy {
    /// Enforce the sandbox when the platform mechanism is available.
    pub enabled: bool,
    /// Network policy; [`NetworkPolicy::Deny`] by default.
    pub network: NetworkPolicy,
    /// Roots readable (and executable when `allow_exec`) by the child.
    /// The workspace root is always added by [`Sandbox::build`].
    pub read_roots: Vec<PathBuf>,
    /// Roots writable by the child. The workspace root is always added by
    /// [`Sandbox::build`].
    pub write_roots: Vec<PathBuf>,
    /// `RLIMIT_AS` in MiB. `None` disables the limit.
    pub max_memory_mb: Option<u64>,
    /// `RLIMIT_CPU` in seconds. `None` disables the limit.
    pub max_cpu_secs: Option<u64>,
    /// `RLIMIT_NPROC`. `None` disables the limit.
    pub max_processes: Option<u32>,
    /// Grant execute access on `read_roots`. Disabling it also blocks the
    /// shell interpreter itself on Linux, so `shell.exec` fails closed.
    pub allow_exec: bool,
}

impl Default for SandboxPolicy {
    fn default() -> Self {
        Self {
            enabled: true,
            network: NetworkPolicy::Deny,
            read_roots: default_read_roots(),
            write_roots: default_write_roots(),
            max_memory_mb: Some(DEFAULT_MAX_MEMORY_MB),
            max_cpu_secs: Some(DEFAULT_MAX_CPU_SECS),
            max_processes: Some(DEFAULT_MAX_PROCESSES),
            allow_exec: true,
        }
    }
}

impl SandboxPolicy {
    /// Return a default policy with `workspace_root` added to the read and
    /// write roots.
    pub fn for_workspace(workspace_root: impl AsRef<Path>) -> Self {
        Self::default().with_workspace(workspace_root)
    }

    /// Add `workspace_root` to both root lists (idempotent).
    pub fn with_workspace(mut self, workspace_root: impl AsRef<Path>) -> Self {
        let workspace = workspace_root.as_ref().to_path_buf();
        push_unique(&mut self.read_roots, workspace.clone());
        push_unique(&mut self.write_roots, workspace);
        self
    }

    /// Validate the policy against a concrete workspace root.
    ///
    /// Rejects empty root lists, missing/unreadable roots, a filesystem root
    /// (for example `/`) as a write root, a workspace root that is a filesystem
    /// root, zero resource limits, and malformed allowlist entries.
    pub fn validate(&self, workspace_root: impl AsRef<Path>) -> Result<(), ToolError> {
        effective_roots(self, workspace_root.as_ref()).map(|_| ())
    }

    /// Generate a macOS Seatbelt profile from this policy's roots.
    ///
    /// The workspace root is not added automatically; use
    /// [`Self::with_workspace`] first if that is desired. This is a pure
    /// function and is unit-tested on every platform.
    pub fn seatbelt_profile(&self) -> String {
        seatbelt_profile_from_roots(
            &self.read_roots,
            &self.write_roots,
            &self.network,
            self.allow_exec,
        )
    }
}

/// Platform support status for a sandbox policy.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SandboxStatus {
    /// True when the platform mechanism can actually be applied.
    pub supported: bool,
    /// Mechanism name: `landlock`, `seatbelt`, `none`, …
    pub mechanism: String,
    /// Why the sandbox is not available, when applicable.
    pub reason: Option<String>,
}

impl SandboxStatus {
    pub fn mechanism(&self) -> &str {
        &self.mechanism
    }

    pub fn is_supported(&self) -> bool {
        self.supported
    }
}

/// Resource limits reported in shell metadata.
#[derive(Debug, Clone, Serialize)]
pub struct SandboxLimitsMetadata {
    pub memory_mb: Option<u64>,
    pub cpu_secs: Option<u64>,
    pub processes: Option<u32>,
}

/// Metadata attached to every `shell.exec` result.
///
/// `network` is the enforcement state (`enforced`, `unsupported`, `disabled`),
/// never just a restatement of the policy. `enforced` is true only when both
/// the filesystem and the requested network policy are enforced.
#[derive(Debug, Clone, Serialize)]
pub struct SandboxMetadata {
    pub enabled: bool,
    pub supported: bool,
    pub mechanism: String,
    pub network: String,
    pub network_policy: String,
    pub network_allowlist: Vec<String>,
    pub network_enforced: bool,
    pub filesystem_enforced: bool,
    pub enforced: bool,
    pub limits_enforced: bool,
    pub fallback: bool,
    pub reason: Option<String>,
    pub network_reason: Option<String>,
    pub limits: SandboxLimitsMetadata,
    pub allow_exec: bool,
}

impl SandboxMetadata {
    /// Record that the sandbox could not be applied and the child ran without
    /// it. Used for the macOS `sandbox-exec` missing-at-spawn fallback.
    pub fn mark_fallback(&mut self, reason: impl Into<String>) {
        self.fallback = true;
        self.supported = false;
        self.enforced = false;
        self.filesystem_enforced = false;
        self.network_enforced = false;
        self.network = "unsupported".to_string();
        self.limits_enforced = false;
        self.reason = Some(reason.into());
    }
}

/// A validated sandbox ready to configure a child process.
///
/// [`Sandbox::new`] returns only the platform [`SandboxStatus`]; use
/// [`Sandbox::build`] when the sandbox also needs to configure a command.
#[derive(Debug, Clone)]
pub struct Sandbox {
    policy: SandboxPolicy,
    workspace_root: PathBuf,
    read_roots: Vec<PathBuf>,
    write_roots: Vec<PathBuf>,
    status: SandboxStatus,
    policy_error: Option<String>,
    network_state: String,
    network_enforced: bool,
    network_note: Option<String>,
    #[cfg(target_os = "linux")]
    landlock_abi: Option<landlock::ABI>,
}

impl Sandbox {
    /// Probe the platform for `policy` and return the support status.
    ///
    /// This intentionally returns [`SandboxStatus`] rather than `Self`; use
    /// [`Self::build`] to obtain a sandbox that can configure a command.
    #[allow(clippy::new_ret_no_self)]
    pub fn new(policy: SandboxPolicy, workspace_root: impl Into<PathBuf>) -> SandboxStatus {
        Self::build(policy, workspace_root).status
    }

    /// Validate `policy`, resolve the effective roots and detect platform
    /// support. Invalid policies are reported through [`Self::policy_error`].
    pub fn build(policy: SandboxPolicy, workspace_root: impl Into<PathBuf>) -> Self {
        let workspace_root = workspace_root.into();
        let raw_read = merged_roots(&policy.read_roots, &workspace_root);
        let raw_write = merged_roots(&policy.write_roots, &workspace_root);

        let mut policy_error = None;
        let (read_roots, write_roots) = if policy.enabled {
            match effective_roots(&policy, &workspace_root) {
                Ok(roots) => (roots.read, roots.write),
                Err(err) => {
                    policy_error = Some(err.to_string());
                    (raw_read, raw_write)
                }
            }
        } else {
            (raw_read, raw_write)
        };

        #[cfg(target_os = "linux")]
        let landlock_abi = landlock_abi();
        #[cfg(target_os = "linux")]
        let (mechanism_supported, mechanism_reason) = match landlock_abi {
            Some(_) => (true, None),
            None => (
                false,
                Some(
                    "Landlock is not available in this kernel (built without Landlock or disabled at boot)"
                        .to_string(),
                ),
            ),
        };
        #[cfg(target_os = "macos")]
        let (mechanism_supported, mechanism_reason) = if sandbox_exec_available() {
            (true, None)
        } else {
            (
                false,
                Some(
                    "macOS sandbox-exec is not available; the shell runs without Seatbelt"
                        .to_string(),
                ),
            )
        };
        #[cfg(not(any(target_os = "linux", target_os = "macos")))]
        let (mechanism_supported, mechanism_reason) = (
            false,
            Some(
                "no process sandbox mechanism is implemented for this platform; the shell runs unconfined"
                    .to_string(),
            ),
        );

        let mechanism = platform_mechanism().to_string();
        // `status` is only mutated by the macOS probe below.
        #[cfg_attr(not(target_os = "macos"), allow(unused_mut))]
        let mut status = match &policy_error {
            Some(err) => SandboxStatus {
                supported: false,
                mechanism: mechanism.clone(),
                reason: Some(format!("invalid sandbox policy: {err}")),
            },
            None => SandboxStatus {
                supported: mechanism_supported,
                mechanism: mechanism.clone(),
                reason: mechanism_reason,
            },
        };
        // A syntactically valid profile can still be unusable with the running
        // OS build (missing system paths, sandbox-exec changes). Probe a trivial
        // shell before executing user commands; an unusable profile falls back
        // explicitly instead of surfacing as a mysterious command failure.
        #[cfg(target_os = "macos")]
        if status.supported
            && policy.enabled
            && !seatbelt_profile_works(
                &read_roots,
                &write_roots,
                &policy.network,
                policy.allow_exec,
            )
        {
            status = SandboxStatus {
                supported: false,
                mechanism,
                reason: Some(
                    "macOS sandbox-exec profile probe failed; the shell runs without Seatbelt"
                        .to_string(),
                ),
            };
        }

        let (network_state, network_enforced, network_note) = if !policy.enabled {
            ("disabled".to_string(), false, None)
        } else if !status.supported {
            ("unsupported".to_string(), false, status.reason.clone())
        } else {
            match &policy.network {
                NetworkPolicy::Deny => {
                    #[cfg(target_os = "linux")]
                    {
                        network_deny_capability(landlock_abi)
                    }
                    #[cfg(not(target_os = "linux"))]
                    {
                        network_deny_capability()
                    }
                }
                NetworkPolicy::Allowlist(_) => (
                    "unsupported".to_string(),
                    false,
                    Some(allowlist_network_note().to_string()),
                ),
            }
        };

        Self {
            policy,
            workspace_root,
            read_roots,
            write_roots,
            status,
            policy_error,
            network_state,
            network_enforced,
            network_note,
            #[cfg(target_os = "linux")]
            landlock_abi,
        }
    }

    pub fn policy(&self) -> &SandboxPolicy {
        &self.policy
    }

    pub fn status(&self) -> &SandboxStatus {
        &self.status
    }

    pub fn mechanism(&self) -> &str {
        self.status.mechanism()
    }

    pub fn is_supported(&self) -> bool {
        self.status.is_supported()
    }

    pub fn enabled(&self) -> bool {
        self.policy.enabled
    }

    pub fn workspace_root(&self) -> &Path {
        &self.workspace_root
    }

    /// The validation error that prevented enforcement, if any.
    pub fn policy_error(&self) -> Option<&str> {
        self.policy_error.as_deref()
    }

    /// Metadata for `shell.exec` results.
    pub fn metadata(&self) -> SandboxMetadata {
        let filesystem_enforced = self.policy.enabled && self.status.supported;
        SandboxMetadata {
            enabled: self.policy.enabled,
            supported: self.status.supported,
            mechanism: self.status.mechanism.clone(),
            network: self.network_state.clone(),
            network_policy: self.policy.network.label().to_string(),
            network_allowlist: self.policy.network.hosts().to_vec(),
            network_enforced: self.network_enforced,
            filesystem_enforced,
            enforced: filesystem_enforced && self.network_enforced,
            limits_enforced: self.policy.enabled && cfg!(unix),
            fallback: false,
            reason: self.status.reason.clone(),
            network_reason: self.network_note.clone(),
            limits: SandboxLimitsMetadata {
                memory_mb: self.policy.max_memory_mb,
                cpu_secs: self.policy.max_cpu_secs,
                processes: self.policy.max_processes,
            },
            allow_exec: self.policy.allow_exec,
        }
    }

    /// Generate the Seatbelt profile using the effective (canonical) roots.
    pub fn seatbelt_profile(&self) -> String {
        seatbelt_profile_from_roots(
            &self.read_roots,
            &self.write_roots,
            &self.policy.network,
            self.policy.allow_exec,
        )
    }

    /// True when macOS will wrap the invocation with `sandbox-exec`.
    pub fn uses_argv_wrapper(&self) -> bool {
        #[cfg(target_os = "macos")]
        {
            self.policy.enabled && self.status.supported
        }
        #[cfg(not(target_os = "macos"))]
        {
            false
        }
    }

    /// On macOS wrap `program`/`args` with `sandbox-exec -p <profile>`.
    ///
    /// The profile is passed as a single argv element; no shell interpolation
    /// is used. Other platforms return the invocation unchanged.
    pub fn wrap_invocation(
        &self,
        program: std::ffi::OsString,
        args: Vec<std::ffi::OsString>,
    ) -> (std::ffi::OsString, Vec<std::ffi::OsString>) {
        #[cfg(target_os = "macos")]
        {
            if self.uses_argv_wrapper() {
                let profile = self.seatbelt_profile();
                let mut wrapped = Vec::with_capacity(args.len() + 3);
                wrapped.push(std::ffi::OsString::from("-p"));
                wrapped.push(std::ffi::OsString::from(profile));
                wrapped.push(program);
                wrapped.extend(args);
                return (std::ffi::OsString::from("/usr/bin/sandbox-exec"), wrapped);
            }
        }
        (program, args)
    }

    /// Install the platform sandbox and resource limits on a std command.
    ///
    /// On Linux this pre-builds the Landlock ruleset in the parent and moves it
    /// into `pre_exec`; the child only performs `setrlimit` and
    /// `landlock_restrict_self` (no allocation on the success path). Errors are
    /// returned as `io::Error` from `pre_exec`, never as panics.
    #[cfg(unix)]
    pub fn configure_std(&self, command: &mut std::process::Command) -> Result<(), String> {
        use std::os::unix::process::CommandExt;

        if !self.policy.enabled {
            return Ok(());
        }
        let limits = ResourceLimits::from_policy(&self.policy);

        #[cfg(target_os = "linux")]
        {
            let mut ruleset = if self.status.supported {
                Some(self.build_landlock_ruleset()?)
            } else {
                None
            };
            // SAFETY: the closure runs in the forked child before exec. It only
            // calls async-signal-safe syscalls (setrlimit, prctl,
            // landlock_restrict_self) and returns io::Error on failure.
            unsafe {
                command.pre_exec(move || {
                    limits.apply()?;
                    if let Some(ruleset) = ruleset.take() {
                        let status = ruleset.restrict_self().map_err(|err| {
                            sandbox_io_error(format!("landlock restrict_self failed: {err}"))
                        })?;
                        if status.ruleset == landlock::RulesetStatus::NotEnforced {
                            return Err(sandbox_io_error(
                                "landlock restrictions were not enforced by the kernel",
                            ));
                        }
                    }
                    Ok(())
                });
            }
        }

        #[cfg(all(unix, not(target_os = "linux")))]
        {
            // SAFETY: the closure only calls setrlimit and returns io::Error.
            unsafe {
                command.pre_exec(move || limits.apply());
            }
        }

        Ok(())
    }

    /// Non-Unix platforms do not install sandbox hooks yet; the status and
    /// metadata state that explicitly.
    #[cfg(not(unix))]
    pub fn configure_std(&self, _command: &mut std::process::Command) -> Result<(), String> {
        Ok(())
    }

    #[cfg(target_os = "linux")]
    fn build_landlock_ruleset(&self) -> Result<landlock::RulesetCreated, String> {
        use landlock::{
            Access, AccessFs, AccessNet, BitFlags, Ruleset, RulesetAttr, RulesetCreatedAttr,
        };

        let abi = self
            .landlock_abi
            .ok_or_else(|| "Landlock is not available".to_string())?;
        let mut read_access: BitFlags<AccessFs> = AccessFs::ReadFile | AccessFs::ReadDir;
        if self.policy.allow_exec {
            read_access |= AccessFs::Execute;
        }
        let write_access = AccessFs::ReadFile | AccessFs::ReadDir | AccessFs::from_write(abi);

        let mut ruleset = Ruleset::default()
            .handle_access(AccessFs::from_all(abi))
            .map_err(|err| format!("landlock handle_access(fs): {err}"))?;
        if self.network_enforced {
            ruleset = ruleset
                .handle_access(AccessNet::BindTcp | AccessNet::ConnectTcp)
                .map_err(|err| format!("landlock handle_access(net): {err}"))?;
        }
        let created = ruleset
            .create()
            .map_err(|err| format!("landlock create ruleset: {err}"))?;
        let created = created
            .add_rules(landlock::path_beneath_rules(&self.read_roots, read_access))
            .map_err(|err| format!("landlock read rules: {err}"))?;
        created
            .add_rules(landlock::path_beneath_rules(
                &self.write_roots,
                write_access,
            ))
            .map_err(|err| format!("landlock write rules: {err}"))
    }
}

struct EffectiveRoots {
    read: Vec<PathBuf>,
    write: Vec<PathBuf>,
}

fn effective_roots(
    policy: &SandboxPolicy,
    workspace_root: &Path,
) -> Result<EffectiveRoots, ToolError> {
    if policy.read_roots.is_empty() {
        return Err(ToolError::invalid(
            "sandbox",
            "read_roots must not be empty",
        ));
    }
    if policy.write_roots.is_empty() {
        return Err(ToolError::invalid(
            "sandbox",
            "write_roots must not be empty",
        ));
    }
    validate_limits(policy)?;

    let workspace = canonicalize_workspace(workspace_root)?;
    if is_filesystem_root(&workspace) {
        return Err(ToolError::invalid(
            "sandbox",
            "workspace root must not be the filesystem root",
        ));
    }

    let mut read = Vec::with_capacity(policy.read_roots.len() + 1);
    for root in &policy.read_roots {
        push_unique(&mut read, canonicalize_root(root)?);
    }
    push_unique(&mut read, workspace.clone());

    let mut write = Vec::with_capacity(policy.write_roots.len() + 1);
    for root in &policy.write_roots {
        let canonical = canonicalize_root(root)?;
        if is_filesystem_root(&canonical) {
            return Err(ToolError::invalid(
                "sandbox",
                format!(
                    "write root must not be the filesystem root: {}",
                    canonical.display()
                ),
            ));
        }
        push_unique(&mut write, canonical);
    }
    push_unique(&mut write, workspace);

    Ok(EffectiveRoots { read, write })
}

fn validate_limits(policy: &SandboxPolicy) -> Result<(), ToolError> {
    if policy.max_memory_mb == Some(0) {
        return Err(ToolError::invalid(
            "sandbox",
            "max_memory_mb must be greater than zero",
        ));
    }
    if policy.max_cpu_secs == Some(0) {
        return Err(ToolError::invalid(
            "sandbox",
            "max_cpu_secs must be greater than zero",
        ));
    }
    if policy.max_processes == Some(0) {
        return Err(ToolError::invalid(
            "sandbox",
            "max_processes must be greater than zero",
        ));
    }
    for host in policy.network.hosts() {
        if host.trim().is_empty() || host.chars().any(|ch| ch.is_whitespace() || ch.is_control()) {
            return Err(ToolError::invalid(
                "sandbox",
                format!("invalid network allowlist entry: {host:?}"),
            ));
        }
    }
    Ok(())
}

fn canonicalize_workspace(workspace_root: &Path) -> Result<PathBuf, ToolError> {
    let canonical = std::fs::canonicalize(workspace_root).map_err(|err| {
        ToolError::invalid(
            "sandbox",
            format!(
                "workspace root {} does not exist or cannot be canonicalized: {err}",
                workspace_root.display()
            ),
        )
    })?;
    let metadata = std::fs::metadata(&canonical).map_err(|err| {
        ToolError::invalid(
            "sandbox",
            format!(
                "workspace root {} is not accessible: {err}",
                canonical.display()
            ),
        )
    })?;
    if !metadata.is_dir() {
        return Err(ToolError::invalid(
            "sandbox",
            format!("workspace root is not a directory: {}", canonical.display()),
        ));
    }
    Ok(canonical)
}

fn canonicalize_root(root: &Path) -> Result<PathBuf, ToolError> {
    std::fs::canonicalize(root).map_err(|err| {
        ToolError::invalid(
            "sandbox",
            format!(
                "sandbox root {} does not exist or cannot be canonicalized: {err}",
                root.display()
            ),
        )
    })
}

fn is_filesystem_root(path: &Path) -> bool {
    path.parent().is_none() || path == Path::new("/")
}

fn merged_roots(roots: &[PathBuf], workspace_root: &Path) -> Vec<PathBuf> {
    let mut merged = Vec::with_capacity(roots.len() + 1);
    for root in roots {
        push_unique(&mut merged, root.clone());
    }
    push_unique(&mut merged, workspace_root.to_path_buf());
    merged
}

fn push_unique(roots: &mut Vec<PathBuf>, root: PathBuf) {
    if !roots.iter().any(|existing| existing == &root) {
        roots.push(root);
    }
}

#[cfg(target_os = "linux")]
fn network_deny_capability(abi: Option<landlock::ABI>) -> (String, bool, Option<String>) {
    match abi {
        Some(abi) if abi >= landlock::ABI::V4 => (
            "enforced".to_string(),
            true,
            Some(
                "Landlock restricts TCP bind/connect only; UDP and Unix sockets are unaffected"
                    .to_string(),
            ),
        ),
        _ => (
            "unsupported".to_string(),
            false,
            Some("Landlock ABI < 4 cannot restrict network access".to_string()),
        ),
    }
}

#[cfg(target_os = "macos")]
fn network_deny_capability() -> (String, bool, Option<String>) {
    ("enforced".to_string(), true, None)
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
fn network_deny_capability() -> (String, bool, Option<String>) {
    (
        "unsupported".to_string(),
        false,
        Some("network denial is not implemented on this platform".to_string()),
    )
}

fn allowlist_network_note() -> &'static str {
    #[cfg(target_os = "linux")]
    {
        "Landlock cannot express per-domain allowlists; network is unrestricted for allowlist policies"
    }
    #[cfg(target_os = "macos")]
    {
        "Seatbelt cannot express per-domain allowlists; network is unrestricted for allowlist policies"
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    {
        "network allowlists are not supported on this platform"
    }
}

fn platform_mechanism() -> &'static str {
    #[cfg(target_os = "linux")]
    {
        "landlock"
    }
    #[cfg(target_os = "macos")]
    {
        "seatbelt"
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    {
        "none"
    }
}

#[cfg(target_os = "macos")]
fn seatbelt_profile_works(
    read_roots: &[PathBuf],
    write_roots: &[PathBuf],
    network: &NetworkPolicy,
    allow_exec: bool,
) -> bool {
    let profile = seatbelt_profile_from_roots(read_roots, write_roots, network, allow_exec);
    std::process::Command::new("/usr/bin/sandbox-exec")
        .arg("-p")
        .arg(profile)
        .arg("/bin/sh")
        .arg("-c")
        .arg("exit 0")
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .map(|status| status.success())
        .unwrap_or(false)
}

#[cfg(target_os = "macos")]
fn sandbox_exec_available() -> bool {
    Path::new("/usr/bin/sandbox-exec").exists()
}

/// Default readable/executable roots: temp dir plus system toolchain paths.
pub fn default_read_roots() -> Vec<PathBuf> {
    let mut roots = vec![std::env::temp_dir()];
    for root in system_read_roots() {
        push_unique(&mut roots, root);
    }
    roots
}

/// System read/execute roots for the platform.
pub fn system_read_roots() -> Vec<PathBuf> {
    #[allow(unused_mut)]
    let mut roots = Vec::new();
    #[cfg(unix)]
    {
        for path in [
            "/usr",
            "/bin",
            "/sbin",
            "/lib",
            "/lib64",
            "/etc/ld.so.cache",
        ] {
            push_if_exists(&mut roots, Path::new(path));
        }
    }
    #[cfg(target_os = "macos")]
    {
        for path in ["/System", "/Library", "/private/etc"] {
            push_if_exists(&mut roots, Path::new(path));
        }
    }
    roots
}

/// Default writable roots: the temp dir. The workspace is added per call.
pub fn default_write_roots() -> Vec<PathBuf> {
    vec![std::env::temp_dir()]
}

#[cfg(unix)]
fn push_if_exists(roots: &mut Vec<PathBuf>, path: &Path) {
    if path.exists() {
        push_unique(roots, path.to_path_buf());
    }
}

fn profile_allow(access: &str, path: &Path) -> String {
    let kind = if path.is_file() { "literal" } else { "subpath" };
    format!(
        "(allow {access} ({kind} \"{}\"))",
        escape_profile_path(path)
    )
}

/// Escape a path for the generated profile string (XML entity escaping plus
/// backslash doubling) so quotes and metacharacters cannot break out.
fn escape_profile_path(path: &Path) -> String {
    let mut escaped = String::new();
    for ch in path.to_string_lossy().chars() {
        match ch {
            '&' => escaped.push_str("&amp;"),
            '<' => escaped.push_str("&lt;"),
            '>' => escaped.push_str("&gt;"),
            '"' => escaped.push_str("&quot;"),
            '\'' => escaped.push_str("&apos;"),
            '\\' => escaped.push_str("\\\\"),
            ch => escaped.push(ch),
        }
    }
    escaped
}

fn seatbelt_profile_from_roots(
    read_roots: &[PathBuf],
    write_roots: &[PathBuf],
    network: &NetworkPolicy,
    allow_exec: bool,
) -> String {
    let mut profile = String::new();
    profile.push_str("(version 1)\n");
    profile.push_str("(deny default)\n");
    profile.push_str("(allow process*)\n");
    profile.push_str("(allow signal (target self))\n");
    profile.push_str("(allow sysctl-read)\n");
    profile.push_str("(allow mach-lookup)\n");
    if !allow_exec {
        profile.push_str("(deny process-exec)\n");
    }
    for root in read_roots {
        profile.push_str(&profile_allow("file-read*", root));
        profile.push('\n');
    }
    for root in write_roots {
        profile.push_str(&profile_allow("file-read*", root));
        profile.push('\n');
        profile.push_str(&profile_allow("file-write*", root));
        profile.push('\n');
    }
    match network {
        NetworkPolicy::Deny => profile.push_str("(deny network*)\n"),
        NetworkPolicy::Allowlist(_) => profile.push_str("(allow network*)\n"),
    }
    profile
}

/// Generate a macOS Seatbelt profile from a policy. Pure; safe to unit-test on
/// any platform.
pub fn seatbelt_profile(policy: &SandboxPolicy) -> String {
    policy.seatbelt_profile()
}

#[cfg(unix)]
#[derive(Debug, Clone, Copy)]
struct ResourceLimits {
    cpu_secs: Option<u64>,
    memory_bytes: Option<u64>,
    processes: Option<u64>,
}

#[cfg(unix)]
impl ResourceLimits {
    fn from_policy(policy: &SandboxPolicy) -> Self {
        Self {
            cpu_secs: policy.max_cpu_secs,
            // macOS dyld maps the multi-gigabyte shared cache into the address
            // space, so RLIMIT_AS=1 GiB makes even `/bin/sh` fail before exec.
            // Keep address-space limits on Linux; macOS reports the configured
            // value but enforces CPU/process limits only.
            #[cfg(target_os = "linux")]
            memory_bytes: policy
                .max_memory_mb
                .map(|mb| mb.saturating_mul(1024 * 1024)),
            #[cfg(not(target_os = "linux"))]
            memory_bytes: None,
            // RLIMIT_NPROC is a per-UID limit, so existing tasks count against
            // it. Add the current task count plus a floor as headroom; otherwise
            // a default of 256 makes every fork fail on a busy machine.
            processes: policy.max_processes.map(process_limit_with_headroom),
        }
    }

    fn apply(self) -> io::Result<()> {
        if let Some(cpu_secs) = self.cpu_secs {
            set_rlimit(libc::RLIMIT_CPU as libc::c_int, cpu_secs)?;
        }
        if let Some(memory_bytes) = self.memory_bytes {
            set_rlimit(libc::RLIMIT_AS as libc::c_int, memory_bytes)?;
        }
        if let Some(processes) = self.processes {
            set_rlimit(libc::RLIMIT_NPROC as libc::c_int, processes)?;
        }
        Ok(())
    }
}

#[cfg(unix)]
fn set_rlimit(resource: libc::c_int, value: u64) -> io::Result<()> {
    let mut existing = libc::rlimit {
        rlim_cur: 0,
        rlim_max: 0,
    };
    // SAFETY: `existing` is a valid out-parameter for getrlimit.
    if unsafe { libc::getrlimit(resource as _, &mut existing) } != 0 {
        return Err(io::Error::last_os_error());
    }
    let cap = libc::rlim_t::try_from(value).unwrap_or(libc::rlim_t::MAX);
    let cap = if existing.rlim_max == libc::RLIM_INFINITY {
        cap
    } else {
        cap.min(existing.rlim_max)
    };
    let limit = libc::rlimit {
        rlim_cur: cap,
        rlim_max: cap,
    };
    // SAFETY: `limit` is a valid rlimit struct for this process.
    let rc = unsafe { libc::setrlimit(resource as _, &limit) };
    if rc == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

#[cfg(unix)]
fn process_limit_with_headroom(max_processes: u32) -> u64 {
    u64::from(max_processes)
        .saturating_add(current_user_task_count())
        .saturating_add(1024)
}

#[cfg(target_os = "linux")]
fn current_user_task_count() -> u64 {
    use std::os::unix::fs::MetadataExt;

    // SAFETY: getuid has no preconditions.
    let uid = unsafe { libc::getuid() };
    let Ok(entries) = std::fs::read_dir("/proc") else {
        return 0;
    };
    let mut total = 0u64;
    for entry in entries.flatten() {
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if name.is_empty() || !name.bytes().all(|byte| byte.is_ascii_digit()) {
            continue;
        }
        let Ok(metadata) = entry.metadata() else {
            continue;
        };
        if metadata.uid() != uid {
            continue;
        }
        total = total.saturating_add(1);
        if let Ok(status) = std::fs::read_to_string(entry.path().join("status"))
            && let Some(line) = status.lines().find(|line| line.starts_with("Threads:"))
            && let Ok(threads) = line["Threads:".len()..].trim().parse::<u64>()
        {
            total = total.saturating_add(threads.saturating_sub(1));
        }
    }
    total
}

#[cfg(target_os = "macos")]
fn current_user_task_count() -> u64 {
    // libproc reports the pid buffer size; over-estimating only adds headroom,
    // which is safe for a per-UID limit.
    // SAFETY: a null buffer with zero size is the documented size query.
    let count = unsafe { libc::proc_listallpids(std::ptr::null_mut(), 0) };
    if count <= 0 {
        return 0;
    }
    let mut pids: Vec<libc::pid_t> = vec![0; count as usize];
    let size = (pids.len() * std::mem::size_of::<libc::pid_t>()) as libc::c_int;
    // SAFETY: the buffer is valid for `size` bytes.
    let listed = unsafe { libc::proc_listallpids(pids.as_mut_ptr().cast::<libc::c_void>(), size) };
    u64::try_from(listed.max(count)).unwrap_or(0)
}

#[cfg(all(unix, not(any(target_os = "linux", target_os = "macos"))))]
fn current_user_task_count() -> u64 {
    0
}

#[cfg(target_os = "linux")]
fn sandbox_io_error(message: impl Into<String>) -> io::Error {
    io::Error::new(
        io::ErrorKind::PermissionDenied,
        format!("{SANDBOX_ERROR_PREFIX} {}", message.into()),
    )
}

#[cfg(target_os = "linux")]
fn landlock_abi() -> Option<landlock::ABI> {
    const LANDLOCK_CREATE_RULESET_VERSION: u32 = 1;
    // SAFETY: probing the ABI passes a null ruleset and zero size with the
    // documented version flag; the kernel does not dereference the pointer.
    let ret = unsafe {
        libc::syscall(
            libc::SYS_landlock_create_ruleset,
            std::ptr::null::<libc::c_void>(),
            0usize,
            LANDLOCK_CREATE_RULESET_VERSION,
        )
    };
    if ret < 0 {
        None
    } else {
        Some(landlock::ABI::from(ret as i32))
    }
}
