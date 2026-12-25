<p align="center"><img src="bob-icon.svg" alt="" width="76"></p>
<h1 align="center">bob</h1>

<p align="center">A coding agent for your terminal and desktop.</p>

![Bob Desktop running route tests alongside a command approval in Bob Remote](docs/screenshots/bob.png)

<p align="center"><a href="#install">Install</a> · <a href="docs/screenshots/conversation.png">Light and dark themes</a></p>

## Install

The installers download the latest GitHub release and verify its checksums.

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
