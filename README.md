# Uifumi

**English** · [한국어](README.ko.md)

Uifumi is a Windows-native authoring studio, lightweight CLI, and MCP server for RisuAI artifacts. It unpacks character cards (`.charx`, PNG, JSON), modules (`.risum`), and prompt presets (`.risup`) into plain-text folders so humans and AI agents can edit them side by side, then packs them back losslessly or syncs them live with a Uimori library.

- **Unpacked-first editing**: Keep everything in readable Markdown, YAML, Lua, and asset files with stable filenames and explicit ordering.
- **Zero-loss round-trip**: Preserve unknown extension fields, metadata, and `.risup` compression modes in `.uifumi/raw.json` so `unpack → pack` produces no unintended drift.
- **Diagnostics & simulation**: Run static checks (CBS, Lua AST, regex, assets, variables), rename variables workspace-wide, and simulate triggers, lorebook, 2-pass CBS, and regex locally.
- **Uimori live sync & 6-tool MCP**: Pull from and push in-place to local or remote HTTPS Uimori servers, or connect AI coding agents via stdio MCP.

> [!NOTE]
> The desktop studio UI and CLI help messages are written in Korean. Unpacked character cards, lorebooks, scripts, and presets support any language.

## Architecture

- **`crates/uifumi-core`**: Core Rust engine shared by the CLI and desktop app.
  - Codecs & round-trip: RPack, `.charx` (ZIP with CCv3 ↔ Risu lorebook sync), `.risum`, `.risup` (AES-256-GCM + MsgPack + Gzip/Zlib/Raw), Unpacked v2 workspace engine, and `doctor` round-trip verifier.
  - Analysis & simulation: Single CBS CST, Lua AST (`full_moon`) diagnostics, workspace-wide symbol refactoring, and a 4-stage simulator (trigger event/condition tracing, sandboxed Lua 5.4 via `mlua`, lorebook, 2-pass CBS, and `fancy-regex`).
  - Integrations & helpers: Unified `StudioSession` RPC, native HTTP/HTTPS Uimori Pull & Live Link (`ureq` + Windows Schannel), WebP asset optimizer, and an offline Danbooru tag dictionary.
- **`crates/uifumi-cli` (`uifumi.exe`)**: Terminal CLI, 6-tool MCP stdio server (`uifumi mcp`), and loopback-only local dev bridge (`uifumi serve`).
- **`src-tauri` (`uifumi-studio.exe`) + `web/`**: Tauri v2 desktop app (dynamic `assetProtocol` scope, explicit CSP, unified `rpc_dispatch`) built with React and CodeMirror 6, with isolated `iframe` preview and live 3-way hot-merge via `notify`.

## Unpacked v2 Workspace Layout

Instead of encoding order in numeric filename prefixes (`001_`), Uifumi separates stable slug filenames from `_order.yaml`. Reordering entries preserves file paths, Git history, and AI agent editing context.

```text
my-bot/
├── uifumi.yaml              # Format v2 manifest: artifact name, version, tags, preset parameters
├── description.md           # Character or module description
├── first-message.md         # First message (.charx)
├── global-note.md           # Global note
├── creator-notes.md         # Creator notes
├── variables.txt            # Default variables (key=value)
├── toggles.txt              # Custom toggle definitions
├── greetings/               # Alternate greetings (.md) + _order.yaml
├── lorebook/                # OS subfolders = lorebook folders; entries = YAML-frontmatter .md + _order.yaml
├── scripts/
│   ├── lua/                 # Lua triggers & sections (.lua) + _order.yaml (events, LLA, conditions)
│   ├── regex/               # Regex rules (.yaml) + _order.yaml
│   └── triggers.json        # Non-Lua structured triggers and slot ordering (when present)
├── styles/background.html   # Background HTML and CSS
├── assets/                  # Image/media assets preserving original names and extensions
└── .uifumi/
    ├── raw.json             # Residual Overlay v2: unpromoted extension fields & compression metadata
    └── uimori-link.json     # Linked Uimori resource ID, revision, and asset hash cache (when linked)
```

## CLI Usage

```powershell
# Initialize a new plain-text workspace (charx | risum | risup)
.\target\release\uifumi.exe init .\my-bot --kind charx --name "New Work"

# Unpack an archive (.charx / .risum / .risup / PNG / JSON) into a workspace
.\target\release\uifumi.exe unpack .\character.charx .\my-bot

# Run static diagnostics (CBS, Lua syntax, regex, missing assets, undefined variables)
.\target\release\uifumi.exe diagnose .\my-bot

# Verify lossless round-trip integrity on archives or workspaces (JSON Pointer + asset SHA-256)
.\target\release\uifumi.exe doctor .\character.charx .\my-bot

# Compare structural differences between two archives or workspaces
.\target\release\uifumi.exe diff .\old.charx .\my-bot

# Simulate sandboxed Lua + lorebook + 2-pass CBS + regex pipeline
.\target\release\uifumi.exe simulate .\my-bot --message "Entered the library" --mode editdisplay --var hp=100

# Rename a variable across variables.txt, CBS, and Lua
.\target\release\uifumi.exe rename-var .\my-bot hp health

# List, pull, and push (in-place incremental sync including changed images, or --watch live sync)
.\target\release\uifumi.exe list-uimori --url http://127.0.0.1:4310
.\target\release\uifumi.exe pull-uimori .\my-bot --id <target_id> --kind content --url https://your-uimori.example
.\target\release\uifumi.exe push-uimori .\my-bot
.\target\release\uifumi.exe push-uimori .\my-bot --watch

# Pack a workspace back into its archive format
.\target\release\uifumi.exe pack .\my-bot .\character-out.charx

# Run the local loopback HTTP bridge for web frontend development (default port 4320)
.\target\release\uifumi.exe serve --port 4320
```

> Uimori commands read the access token from `UIMORI_ACCESS_TOKEN` by default (override with `--token-env`).

## MCP Server Setup (Antigravity / Claude Code / Codex)

Uifumi leaves file reading, writing, and search to the agent's built-in file tools and exposes only 6 focused domain tools over stdio MCP (`risu_unpack`, `risu_pack`, `risu_diagnose`, `risu_simulate`, `risu_assets`, and `danbooru_tag`)—supporting workspace `init` and direct Uimori `list`/`pull`/`push`, multi-core batch diagnostics/round-trip/`diff`, `.risup` prompt-block and multi-case toggle simulation, single-pass batch asset renames with parallel WebP optimization, and batch/fuzzy Danbooru tag lookup.

```json
{
  "mcpServers": {
    "uifumi": {
      "command": "C:\\path\\to\\uifumi.exe",
      "args": ["mcp"]
    }
  }
}
```

## Development & Build (Windows)

**Requirements**: Windows, Node.js (npm), and a Rust toolchain (`cargo`).

```powershell
# 1. Install web dependencies, run static checks, and build frontend assets (required before native builds)
npm.cmd ci
npm.cmd run check
npm.cmd run build:web

# 2. Run Rust checks, full test suite, and build native release binaries
cargo clippy --workspace --all-targets
cargo test --workspace
cargo build --workspace --release
```

For browser-only frontend iteration, run `.\target\release\uifumi.exe serve --port 4320` alongside `npm.cmd run dev:web` (`http://127.0.0.1:5175`).
