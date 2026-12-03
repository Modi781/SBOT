//! Workspace path confinement.
//!
//! Two layers of defense are applied:
//! 1. Lexical normalization rejects `..` traversal and absolute paths outside
//!    the root before touching the filesystem.
//! 2. The deepest existing ancestor is canonicalized, which resolves symlinks;
//!    the resolved path must still start with the canonical workspace root.
//!    This rejects symlinks pointing outside the workspace, including dangling
//!    symlinks (which are treated as escapes rather than followed).
//!
//! Resolution is best-effort against concurrent filesystem mutation (TOCTOU);
//! the actual OS sandbox remains the final boundary.

use std::ffi::OsString;
use std::path::{Component, Path, PathBuf};

use crate::error::ToolError;

/// A path proven to live inside the workspace.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkspacePath {
    /// Canonical (or lexically safe, for new files) absolute path.
    pub absolute: PathBuf,
    /// Stable workspace-relative path using `/` separators; `.` for the root.
    pub relative: String,
}

/// Resolve a user-supplied path against a workspace root, rejecting escapes.
pub fn resolve_workspace_path(root: &Path, input: &str) -> Result<WorkspacePath, ToolError> {
    if input.is_empty() {
        return Err(ToolError::invalid("path", "path must not be empty"));
    }
    if input.contains('\0') {
        return Err(ToolError::invalid("path", "path must not contain NUL"));
    }

    let canonical_root = std::fs::canonicalize(root)
        .map_err(|err| ToolError::io(root.display().to_string(), err))?;
    let raw = Path::new(input);
    let joined = if raw.is_absolute() {
        raw.to_path_buf()
    } else {
        canonical_root.join(raw)
    };

    let normalized = lexical_normalize(&joined).ok_or_else(|| escape(input))?;
    // Do not compare the lexical path with the canonical root: on macOS the
    // temp/workspace path may contain symlinked prefixes (`/var` ->
    // `/private/var`), so an absolute path inside the workspace would look
    // foreign. `resolve_existing_ancestor` canonicalizes and then checks the
    // real boundary for both existing and not-yet-created paths.
    let absolute = resolve_existing_ancestor(&normalized, &canonical_root, input)?;
    if !absolute.starts_with(&canonical_root) {
        return Err(escape(input));
    }
    let relative_path = absolute
        .strip_prefix(&canonical_root)
        .map_err(|_| escape(input))?;
    let relative = if relative_path.as_os_str().is_empty() {
        ".".to_owned()
    } else {
        relative_path.to_string_lossy().replace('\\', "/")
    };

    Ok(WorkspacePath { absolute, relative })
}

fn escape(input: &str) -> ToolError {
    ToolError::PathOutsideWorkspace {
        path: input.to_owned(),
    }
}

/// Normalize `.` and `..` without touching the filesystem. Returns `None` when
/// `..` would climb above the filesystem root.
fn lexical_normalize(path: &Path) -> Option<PathBuf> {
    let mut out = PathBuf::new();
    for component in path.components() {
        match component {
            Component::Prefix(prefix) => out.push(prefix.as_os_str()),
            Component::RootDir => out.push(Component::RootDir.as_os_str()),
            Component::CurDir => {}
            Component::ParentDir => {
                if !out.pop() {
                    return None;
                }
            }
            Component::Normal(name) => out.push(name),
        }
    }
    Some(out)
}

/// Canonicalize the deepest existing ancestor and re-append the missing tail.
fn resolve_existing_ancestor(
    path: &Path,
    root: &Path,
    original: &str,
) -> Result<PathBuf, ToolError> {
    let mut ancestor = path.to_path_buf();
    let mut suffix: Vec<OsString> = Vec::new();

    loop {
        match std::fs::symlink_metadata(&ancestor) {
            Ok(_) => {
                let canonical = std::fs::canonicalize(&ancestor).map_err(|_| escape(original))?;
                if !canonical.starts_with(root) {
                    return Err(escape(original));
                }
                let mut resolved = canonical;
                for part in suffix.iter().rev() {
                    resolved.push(part);
                }
                if !resolved.starts_with(root) {
                    return Err(escape(original));
                }
                return Ok(resolved);
            }
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                let name = ancestor
                    .file_name()
                    .map(OsString::from)
                    .ok_or_else(|| escape(original))?;
                suffix.push(name);
                ancestor = ancestor
                    .parent()
                    .ok_or_else(|| escape(original))?
                    .to_path_buf();
            }
            Err(err) => {
                return Err(ToolError::io(ancestor.display().to_string(), err));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lexical_normalization_rejects_root_escape() {
        assert!(lexical_normalize(Path::new("/a/../b")).is_some());
        assert!(lexical_normalize(Path::new("/..")).is_none());
    }

    #[test]
    fn resolves_relative_paths_inside_root() {
        let dir = tempfile::tempdir().unwrap();
        let resolved = resolve_workspace_path(dir.path(), "nested/file.txt").unwrap();
        assert_eq!(resolved.relative, "nested/file.txt");
        assert!(
            resolved
                .absolute
                .starts_with(dir.path().canonicalize().unwrap())
        );
    }

    #[cfg(unix)]
    #[test]
    fn absolute_path_through_symlinked_root_is_inside() {
        let real = tempfile::tempdir().unwrap();
        let link = real.path().join("link");
        std::os::unix::fs::symlink(real.path(), &link).unwrap();
        let target = real.path().join("nested.txt");
        std::fs::write(&target, "inside").unwrap();

        // Mirrors macOS `/var` -> `/private/var`: the caller sees the symlink
        // prefix while the canonical root uses the real path.
        let resolved =
            resolve_workspace_path(&link, &target.to_string_lossy()).expect("inside path");
        assert_eq!(resolved.relative, "nested.txt");

        let outside = tempfile::tempdir().unwrap();
        let outside_file = outside.path().join("outside.txt");
        std::fs::write(&outside_file, "outside").unwrap();
        assert!(resolve_workspace_path(&link, &outside_file.to_string_lossy()).is_err());
    }
}
