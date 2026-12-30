//! Which quadraui is this build actually made of?
//!
//! quadraui is **git-pinned** to one revision shared by every quadraui
//! crate (`Cargo.toml`'s `[workspace.dependencies]`), so the exact commit
//! quadpad was built against is always attributable from tracked files
//! alone.
//!
//! This bakes that revision into every binary that links `quadpad-core`,
//! so `quadpad --version` can name it (`src/lib.rs::version_line`) — a bug
//! report can then say exactly what it ran.

use std::path::PathBuf;

fn main() {
    // `quadpad-core` lives at `<workspace root>/crates/quadpad-core`.
    let manifest_dir = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap());
    let workspace_root = manifest_dir
        .parent()
        .and_then(|p| p.parent())
        .expect("quadpad-core must live at crates/quadpad-core inside the workspace");
    let lock_path = workspace_root.join("Cargo.lock");
    let toml_path = workspace_root.join("Cargo.toml");

    println!("cargo:rerun-if-changed={}", lock_path.display());
    println!("cargo:rerun-if-changed={}", toml_path.display());

    let rev = std::fs::read_to_string(&lock_path)
        .ok()
        .and_then(|s| rev_from_lockfile(&s))
        .or_else(|| {
            std::fs::read_to_string(&toml_path)
                .ok()
                .and_then(|s| rev_from_manifest(&s))
        })
        .unwrap_or_else(|| "unknown".to_string());

    println!("cargo:rustc-env=QUADPAD_QUADRAUI_REV={rev}");
}

/// Pull the commit Cargo actually resolved and built out of `Cargo.lock`'s
/// `quadraui` package entry: `source = "git+https://...?rev=<sha>#<sha>"`.
/// The part after `#` is what matters — it's the resolved commit, not just
/// the requested one, so this stays correct even if `rev` in `Cargo.toml`
/// were ever a branch or tag instead of a full sha.
fn rev_from_lockfile(lock: &str) -> Option<String> {
    let mut lines = lock.lines().peekable();
    while let Some(line) = lines.next() {
        if line.trim() == "name = \"quadraui\"" {
            // `version` and `source` follow `name` within the same
            // `[[package]]` block, in that order.
            for follow in lines.by_ref().take(2) {
                if let Some(rest) = follow.trim().strip_prefix("source = \"") {
                    let source = rest.trim_end_matches('"');
                    return source.rsplit('#').next().map(str::to_string);
                }
            }
        }
    }
    None
}

/// Fall back to the `rev = "..."` pin on the `quadraui` dependency line in
/// the workspace `Cargo.toml`, for a from-scratch build before a
/// `Cargo.lock` exists yet.
fn rev_from_manifest(manifest: &str) -> Option<String> {
    let line = manifest
        .lines()
        .find(|l| l.trim_start().starts_with("quadraui = ") && l.contains("rev ="))?;
    let after = line.split_once("rev = \"")?.1;
    Some(after.split('"').next()?.to_string())
}
