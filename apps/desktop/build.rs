//! Makes the GPUI Linux backend link without a wrapper environment.
//!
//! The backend links two X11 add-on libraries by their unversioned names,
//! which several distributions ship only as versioned runtime objects.
//! `scripts/build-desktop.sh` creates the symlinks and exports
//! `LIBRARY_PATH`; this build script provides the same link search path so
//! plain `cargo build` / `cargo test` work too. On systems with the
//! development packages installed the directory is simply empty and the
//! system paths win as usual.

use std::path::{Path, PathBuf};

const SYS_LIBS: &[(&str, &str)] = &[
    (
        "libxkbcommon-x11.so",
        "/lib/x86_64-linux-gnu/libxkbcommon-x11.so.0",
    ),
    ("libxcb-xkb.so", "/lib/x86_64-linux-gnu/libxcb-xkb.so.1"),
    ("libxkbcommon.so", "/lib/x86_64-linux-gnu/libxkbcommon.so.0"),
];

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=.syslib");

    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("linux") {
        return;
    }

    let manifest_dir =
        PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").expect("cargo sets CARGO_MANIFEST_DIR"));
    let syslib = manifest_dir.join(".syslib");
    if let Err(error) = std::fs::create_dir_all(&syslib) {
        println!("cargo:warning=cannot create {}: {error}", syslib.display());
        return;
    }

    for (name, target) in SYS_LIBS {
        let link = syslib.join(name);
        // A dangling symlink still exists as a directory entry.
        if std::fs::symlink_metadata(&link).is_ok() {
            if link.exists() {
                continue;
            }
            let _ = std::fs::remove_file(&link);
        }
        if !Path::new(target).exists() {
            println!(
                "cargo:warning={target} not found; install the xkbcommon/xcb development \
                 packages if the link step fails"
            );
            continue;
        }
        #[cfg(unix)]
        if let Err(error) = std::os::unix::fs::symlink(target, &link) {
            println!(
                "cargo:warning=cannot link {} -> {target}: {error}",
                link.display()
            );
        }
    }

    println!("cargo:rustc-link-search=native={}", syslib.display());
}
