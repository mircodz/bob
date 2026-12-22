# bob

(づ ◕‿◕ )づ

## Install

Prebuilt installers download `bob`, `bob-exec`, `bob-desktop` and [Graft](https://github.com/mircodz/graft) from the latest GitHub release and verify `SHA256SUMS`.

Bob puts `tools/graft` (`tools\graft.exe` on Windows) next to its binaries and prepends that directory to agent shells' `PATH` only. Use Git 2.50+ for Graft. Creating a worktree does not move the current agent. To delegate work there, pass the absolute path printed by `graft create` as `cwd` on `spawn_agent`, `explore`, or an individual `task` entry. Bob checks that both directories are Git worktree roots of the same repository. Children inherit their parent's directory by default. Worktrees share Git refs and session permissions; they aren't sandboxes. MCP servers stay bound to the original checkout. If upgrading from a version that predates the bundle, run `bob update` again after upgrading to fetch Graft. Source builds can use the same layout; without the binary Bob skips Graft guidance.

### macOS (Apple Silicon) & Linux (x86_64)

```sh
curl -fsSL https://raw.githubusercontent.com/mircodz/bob/main/install.sh | sh
```

Or with `wget`:

```sh
wget -qO- https://raw.githubusercontent.com/mircodz/bob/main/install.sh | sh
```

### Windows (x86_64, PowerShell)

```powershell
irm https://raw.githubusercontent.com/mircodz/bob/main/install.ps1 | iex
```

### From source (any platform)

```sh
cargo install --locked --git https://github.com/mircodz/bob bob
```

Or from a local checkout:

```sh
cargo install --locked --path .
```

## Usage

```sh
bob login copilot
bob
bob desktop
bob config
bob update
```

## MCP

```sh
bob mcp add filesystem -- npx -y @modelcontextprotocol/server-filesystem /tmp
bob mcp add github -e GITHUB_TOKEN=ghp_xxx -- npx -y @modelcontextprotocol/server-github
```

## LSP

```sh
bob lsp add rust --ext rs -- rust-analyzer
bob lsp add ts --ext ts,tsx --root web -- typescript-language-server --stdio
```
