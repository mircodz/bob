//! Configuration, providers, permissions and integration clients for the CLI.

pub mod agent;
pub mod auth;
pub mod core;
pub mod lsp;
pub mod mcp;
pub mod providers;
pub mod tools;

/// Identifies bob to every provider, auth and MCP endpoint.
pub const USER_AGENT: &str = concat!("mircodz/bob/", env!("CARGO_PKG_VERSION"));

/// Base directory for bob's persistent configuration, auth, database, and caches.
/// Honors `BOB_HOME` when set to a non-empty path; otherwise defaults to `~/.bob`.
pub fn bob_home_dir() -> Option<std::path::PathBuf> {
    if let Some(dir) = std::env::var_os("BOB_HOME").filter(|v| !v.is_empty()) {
        return Some(std::path::PathBuf::from(dir));
    }
    std::env::home_dir().map(|home| home.join(".bob"))
}

#[cfg(test)]
pub(crate) mod test_support;
