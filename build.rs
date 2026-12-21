fn main() {
    println!("cargo:rerun-if-env-changed=BOB_BUILD_COMMIT");
    let mut version = std::env::var("CARGO_PKG_VERSION").expect("cargo sets CARGO_PKG_VERSION");
    if let Ok(commit) = std::env::var("BOB_BUILD_COMMIT") {
        let short = commit.get(..7).unwrap_or(&commit);
        if !short.is_empty() {
            version = format!("{version} ({short})");
        }
    }
    println!("cargo:rustc-env=BOB_VERSION={version}");
}
