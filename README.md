# bob

(づ ◕‿◕ )づ

## Install

Prebuilt installers download `bob`, `bob-exec`, and `bob-desktop` from the latest GitHub release and verify `SHA256SUMS`.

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
cargo install --locked --path src/bob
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
