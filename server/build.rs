//! Gives the program its icon, and the version of the release it is part of.

use std::path::Path;

/// Hands the linker the program's icon, which `scripts/make_icons.py` draws and packs as the
/// linker takes it. Only Microsoft's linker takes such a file, so a build for anything else,
/// as the Linux server is, has no icon.
fn main() {
    let icon = Path::new("../icons/server.res");
    println!("cargo::rerun-if-changed={}", icon.display());
    let is = |name: &str, wanted: &str| std::env::var(name).is_ok_and(|value| value == wanted);
    if is("CARGO_CFG_TARGET_OS", "windows") && is("CARGO_CFG_TARGET_ENV", "msvc") {
        // The linker runs elsewhere, so it is told the whole path.
        let folder = std::env::var("CARGO_MANIFEST_DIR").unwrap_or_default();
        let icon = Path::new(&folder).join(icon);
        println!("cargo::rustc-link-arg-bins={}", icon.display());
    }
    release_version();
}

/// Sets `B3313_VERSION` to the version of the release, which `panel/Cargo.toml` holds: this
/// crate's own stays 0.1.0, and a server owner asked which version they run means the
/// release's.
fn release_version() {
    let panel = Path::new("../panel/Cargo.toml");
    println!("cargo::rerun-if-changed={}", panel.display());
    let version = std::fs::read_to_string(panel)
        .ok()
        .and_then(|text| {
            text.lines().find_map(|line| {
                let quoted = line.strip_prefix("version = \"")?;
                quoted.strip_suffix('"').map(str::to_owned)
            })
        })
        .unwrap_or_else(|| "unknown".to_owned());
    println!("cargo::rustc-env=B3313_VERSION={version}");
}
