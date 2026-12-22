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

## Custom agents, skills and prompts

Use either `.github/` or `.bob/` in a project. You don't need to copy the same file into both. For personal definitions, use `~/.bob/` (or `BOB_HOME`). Project definitions override personal ones; Bob searches from the Git worktree root to the working directory. The nearest definition wins, with `.bob/` winning over `.github/` at the same level. Outside Git only the working directory is searched. Built-in names are reserved.

### Delegate to a custom agent

Save `.github/agents/architect.agent.md`:

```markdown
---
name: Project architect
description: Break a feature into independently testable changes.
tools: [read, search]
---
Inspect the existing interfaces. Identify dependencies and propose a small first change.
```

Ask Bob to “delegate the settings redesign to architect.” `task` and `spawn_agent` select `architect` by filename, not display name. Both `.agent.md` and `.md` work. New agents use the target worktree's definitions; resumed agents retain their selected instructions and tool limits.

### Teach Bob a skill

Save `.bob/skills/test-plan/SKILL.md`:

```markdown
---
name: test-plan
description: Plan regression tests before changing existing behavior.
---
Identify one failing example, one unaffected case and the smallest test covering each.
```

The name must match the directory. Bob sees the name and description first and calls `load_skill` for the instructions when relevant. Put additional material under `references/`, `scripts/` or `assets/`. Resources are not injected, and scripts are never run automatically.

### Run a reusable prompt

Save `.github/prompts/explain-code.prompt.md`:

```markdown
---
description: Explain a module's public interface
---
Explain ${input:module:Module to inspect} using one example from the codebase.
```

Type `/explain-code src/kernel` in a local terminal or Desktop session. Supply named inputs in order of first appearance, quoting multi-word values. Repeated names reuse their value. Existing `.bob/commands/*.md` files keep `$ARGUMENTS` and `$1`, `$2`, … syntax and win over same-scope `.bob/prompts/` files. Start a fresh session after adding definitions to refresh discovery.

### Compatibility

- [GitHub agent profiles](https://docs.github.com/en/copilot/reference/custom-agents-configuration): `description` is required. `model` must resolve to an available model; explicit delegation choices take precedence. `tools` accepts a YAML list or comma-separated names. Omitted or `['*']` inherits available tools, `[]` permits none. Bob maps common Copilot tool groups and recognizes native tool IDs. A profile cannot grant permissions or extend a parent's tool list. `disable-model-invocation: true` (or legacy `infer: false`) prevents delegation. There is no manual agent picker. Agent-defined MCP servers, editor handoffs and hooks are not activated.
- [Agent Skills](https://agentskills.io/specification): use a lowercase, hyphen-separated name (up to 64 characters) and a description (up to 1,024 characters). `allowed-tools` never grants permissions.
- [VS Code prompt files](https://code.visualstudio.com/docs/agent-customization/prompt-files): optional `name`, `description`, `argument-hint` and input placeholders. Prompts use the current session model. Bob refuses unsupported per-prompt tool restrictions or agent switches rather than running without those constraints. Editor variables and file links are not automatically resolved.
- Definitions are bounded to 64 KiB per file, 16 KiB of frontmatter, 512 directory entries and 2 MiB of catalog input. Expanded commands are limited to 64 KiB.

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
