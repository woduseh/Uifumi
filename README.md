# Uifumi

**English** · [한국어](README.ko.md)

Uifumi is a Windows-native authoring studio, lightweight CLI, and MCP server for RisuAI artifacts. It unpacks character cards (`.charx`, PNG, JSON), modules (`.risum`), and prompt presets (`.risup`) into plain-text folders so humans and AI agents can edit them side by side, then packs them back losslessly or syncs them live with a Uimori library.

- **Unpacked-first editing**: Plain-text Markdown, YAML, Lua, and asset files with stable slugs and `_order.yaml` so reordering preserves paths and Git history.
- **Zero-loss round-trip**: Preserves unpromoted extension fields, `x_meta`, and `.risup` compression modes in `.uifumi/raw.json`.
- **Diagnostics, testing & simulation**: Static checks focused on objective RisuAI runtime breakage (CBS, Lua AST, regex, DOMPurify hazards, character onboarding HTML/config, assets, variables), scope-safe workspace variable rename (`all`/`chat`/`temp`/`toggle`) including onboarding files, RisuAI v2026.12 / Uimori v1.0 parity local simulator, and declarative multi-turn YAML tests.
- **Uimori v1.0 live sync & 6-tool MCP**: Pull from and push in-place to local or remote HTTPS Uimori servers, or connect AI coding agents via stdio MCP (`2025-06-18`).

> [!NOTE]
> The desktop studio UI and CLI help messages are written in Korean. Unpacked character cards, lorebooks, scripts, and presets support any language.

## Unpacked v2 Workspace Layout

```text
my-bot/
├── uifumi.yaml                 # Format v2 manifest: artifact name, version, tags, preset parameters
├── description.md              # Character or module description (.risup uses main-prompt.md)
├── first-message.md            # First message (.charx; .risup uses jailbreak.md)
├── personality.md              # Character personality (.charx, written only when non-empty)
├── scenario.md                 # Scenario (.charx, written only when non-empty)
├── global-note.md              # Global note
├── creator-notes.md            # Creator notes
├── example-message.md          # Example dialogue (.charx)
├── variables.txt               # Default variables (key=value)
├── toggles.txt                 # Custom toggle definitions
├── greetings/                  # Alternate greetings (.md) + _order.yaml
├── onboarding/                 # Character onboarding: config.yaml, index.html, floating-button.html (.charx, when present)
├── lorebook/                   # OS subfolders = lorebook folders; entries = YAML-frontmatter .md + _order.yaml
├── prompts/                    # Prompt template blocks (.risup) + _order.yaml
├── scripts/
│   ├── lua/                    # Lua triggers (.lua) + _order.yaml
│   ├── regex/                  # Regex rules (.yaml) + _order.yaml
│   └── triggers.json           # Non-Lua structured triggers and slot ordering (when present)
├── styles/background.html      # Background HTML and CSS
├── assets/                     # Image/media assets preserving original names and extensions
└── .uifumi/
    ├── raw.json                # Residual Overlay v2: unpromoted extension fields & compression metadata
    ├── uimori-link.json        # Linked Uimori resource ID, revision, and asset hash cache (when linked)
    └── tests/*.yaml            # Declarative multi-turn simulation test suites (when present)
```

## CLI Usage

Run `uifumi.exe --help` for full options.

```powershell
# Initialize or unpack an archive (.charx / .risum / .risup / PNG / JSON)
.\target\release\uifumi.exe init .\my-bot --kind charx --name "New Work"
.\target\release\uifumi.exe unpack .\character.charx .\imported-bot --verify

# Diagnose, verify round-trip integrity, audit end-to-end, or diff two targets
.\target\release\uifumi.exe diagnose .\my-bot
.\target\release\uifumi.exe doctor .\character.charx .\my-bot
.\target\release\uifumi.exe audit .\my-bot --only-issues
.\target\release\uifumi.exe diff .\old.charx .\my-bot

# Simulate locally, run multi-turn YAML test suites, rename variables, or optimize images
.\target\release\uifumi.exe simulate .\my-bot --message "Entered the library" --mode editdisplay --var hp=100
.\target\release\uifumi.exe test .\my-bot
.\target\release\uifumi.exe rename-var .\my-bot hp health --scope chat
.\target\release\uifumi.exe optimize-webp .\my-bot

# Sync with a local or HTTPS Uimori server (reads UIMORI_ACCESS_TOKEN by default; override with --token-env)
.\target\release\uifumi.exe list-uimori --url http://127.0.0.1:4310
.\target\release\uifumi.exe pull-uimori .\from-library --id <target_id> --url https://your-uimori.example
.\target\release\uifumi.exe push-uimori .\my-bot --watch

# Pack back into an archive, or run the local loopback bridge for web dev
.\target\release\uifumi.exe pack .\my-bot .\character-out.charx
.\target\release\uifumi.exe serve --port 4320
```

### Working with existing projects

- Studio saves edits made while a save is in flight on the next pass. If a file changes again during conflict resolution, Studio asks you to review the newer disk version before overwriting it.
- `doctor` compares the source metadata and asset hashes with an independent read of the rebuilt archive. For large works, allow temporary disk space for both the extracted workspace and the rebuilt file. `audit` reads the source workspace once and shares that document across verification, diagnostics, simulation, and tests.
- Use a new or empty destination for `init`, `unpack`, and `pull-uimori`. To replace an existing workspace explicitly, pass `--overwrite` (MCP `overwrite: true`). The previous folder stays in a sibling directory reported as `backup_dir`. Its library link and assets do not carry over.
- Sync preserves onboarding that exists only in the library. To remove onboarding that you pulled or previously pushed from this workspace, delete it locally and sync.
- A linked `push-uimori` syncs in place directly over the current remote revision by default (optional CAS), transparently preserves remote-only Uimori v1.0 fields (`package.modules` linked modules, `translationGuide`, `appearanceProfiles`, `extensions.uimori`, and `extensions.risuai.onboarding`), uploads changed PNG/JPEG/WebP/GIF/AVIF assets (up to 90 MiB each) incrementally, and stops if the target disappeared or has an incompatible format. If local `assets/` is empty but the remote item still has assets, explicitly choose whether to keep or clear them. Pass `--expected-revision <N>` (MCP `expected_revision`) only when you want strict optimistic-concurrency rejection on remote changes, `--target-id <ID>` (MCP `target_id`/`uimori_id`) to link and sync an existing remote item directly without an extra pull, `--keep-remote-assets` (`keep_remote_assets: true`) to preserve remote assets on asset-less hosts, `--allow-empty-assets` (`allow_empty_assets: true`) to clear remote assets intentionally, `--create-new` (`create_new: true`) to import as a separate item and relink, or MCP `dry_run: true` on `risu_pack` to preview the target format and pack/push plan without changing the library. Omitting `--kind` (`resource_kind`) on `pull-uimori` / `audit --uimori-id` automatically tries `content` first and falls back to `prompt-preset` on HTTP 404.
- Uimori Native content (`format: "native-work-v1" | "native-persona-v1" | "native-module-v1"`) and Native Presets (`programKind: "native-semantic" | "native-translation-v1"`) are not Risu archives (`.charx`/`.risum`/`.risup`), so they are automatically excluded from `list-uimori`, `audit --all-uimori`, and the Studio library picker, and safely rejected with format-specific guidance on explicit `pull-uimori` or in-place `push-uimori`. Edit them in Uimori Studio or via Uimori MCP (`resource_read` / `resource_patch` / `resource_save`) instead.
- An explicit `simulate --seed` makes Lua 5.4 and CBS randomness reproducible and fixes the clock at midnight UTC on 2000-01-01. Uifumi also retains `@@position pt_*` lore groups that have no matching prompt block and emits them in order of first activation. The simulator tracks RisuAI v2026.12.240 and Uimori v1.0 runtime semantics: RapidCBS `panpka` behavior (lazy `#when`, `#func`/`call::`/`return`, opaque `#pure`, `#code` normalization, `{{setvar::k}}` override reset falling back to first-declared `variables.txt` defaults vs `{{setvar::k::}}` explicit empty string, UTC millisecond timestamps in `{{date}}`/`{{time}}`, `{{firstmsgindex}}`), balanced nested `<Thoughts>` stripping in `chatML`, per-entry `@@keep_activate_after_match`/`@@dont_activate_after_match`, `@@is_greeting` synced with `--greeting-index` (MCP `greeting_index`), `@@indicator`, `{{rollp}}`, regex meta-flags (`<order N>`, `<move_top>`, `<move_bottom>`, `<cbs>`), `--mode edittrans` for translation post-processing regex rules, Lua `getCharacterFirstMessage(id, index?)`, `getCharacterLastMessage` active-greeting fallback, `alertInput(id, value, defaultValue?)`, `setFullChat` `chatId` metadata preservation, dynamic `upsertLocalLoreBook`, and `--llm-mock <TEXT>` (MCP `llm_mock`) for offline `LLM`/`axLLM`/`simpleLLM` stubs. `simulate .\my-bot --cases-stdin --json` reads a JSON array such as `[{"message":"library"},{"message":"garden"}]`, loads the workspace once, and returns independent results in order. Use `test` for stateful multi-turn scenarios.

[Code and regression test map (Korean)](REPO-MAP.md)

## MCP Server Setup (Antigravity / Claude Code / Codex)

Uifumi leaves file reading, writing, and search to the agent's built-in file tools and exposes 6 focused domain tools over stdio MCP (`risu_unpack`, `risu_pack`, `risu_diagnose`, `risu_refactor`, `risu_simulate`, `risu_assets`).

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

**Requirements**: Windows, Node.js (`npm`), and a Rust toolchain (`cargo`). See `.github/workflows/quality.yml` and `scripts/release.ps1` for the full CI and release steps.

```powershell
# 1. Frontend dependencies, lint/typecheck, unit tests, and bundle build (required before native builds)
npm.cmd ci
npm.cmd run check
npm.cmd test
npm.cmd run build:web

# 2. Rust lint, full workspace tests, and release binaries
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
cargo build --workspace --release
```

For browser-only frontend iteration, run `.\target\release\uifumi.exe serve --port 4320` alongside `npm.cmd run dev:web` (`http://127.0.0.1:5175`).
