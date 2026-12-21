use std::process::Command;

fn git_describe_version() -> Option<String> {
    if let Ok(output) = Command::new("git")
        .args(["describe", "--tags", "--match", "v[0-9]*", "--exact-match"])
        .output()
    {
        if output.status.success() {
            let tag = String::from_utf8_lossy(&output.stdout).trim().to_owned();
            if let Some(ver) = tag.strip_prefix('v') {
                if !ver.is_empty() {
                    return Some(ver.to_owned());
                }
            }
        }
    }
    let output = Command::new("git")
        .args(["describe", "--tags", "--match", "v[0-9]*", "--abbrev=7"])
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let desc = String::from_utf8_lossy(&output.stdout).trim().to_owned();
    let stripped = desc.strip_prefix('v').unwrap_or(&desc);
    (!stripped.is_empty()).then(|| stripped.to_owned())
}

fn main() {
    println!("cargo:rerun-if-env-changed=BOB_VERSION");
    println!("cargo:rerun-if-env-changed=BOB_BUILD_COMMIT");
    if std::path::Path::new(".git/HEAD").exists() {
        println!("cargo:rerun-if-changed=.git/HEAD");
    }
    if std::path::Path::new(".git/packed-refs").exists() {
        println!("cargo:rerun-if-changed=.git/packed-refs");
    }
    if std::path::Path::new(".git/refs/tags").exists() {
        println!("cargo:rerun-if-changed=.git/refs/tags");
    }

    let mut version = std::env::var("BOB_VERSION")
        .ok()
        .map(|v| v.trim().strip_prefix('v').unwrap_or(v.trim()).to_owned())
        .filter(|v| !v.is_empty())
        .or_else(git_describe_version)
        .unwrap_or_else(|| {
            std::env::var("CARGO_PKG_VERSION").expect("cargo sets CARGO_PKG_VERSION")
        });

    if let Ok(commit) = std::env::var("BOB_BUILD_COMMIT") {
        let short = commit.get(..7).unwrap_or(&commit);
        if !short.is_empty() {
            version = format!("{version} ({short})");
        }
    }
    println!("cargo:rustc-env=BOB_VERSION={version}");
}
