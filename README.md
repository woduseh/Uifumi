# Uifumi

**English** · [한국어](README.ko.md)

Uifumi is a Windows desktop studio, CLI, and MCP server for RisuAI artifacts. Edit the same plain-text workspace with Studio, an external editor, or an AI agent, then pack it for RisuAI or sync it with a [Uimori](https://github.com/woduseh/Uimori) library. Studio and CLI help are in Korean. Your writing can be in any language.

| Input | Workspace kind | Packed output |
|---|---|---|
| Character card (`.charx`, PNG with card data, JSON) | `charx` | `.charx` |
| Module (`.risum`) | `risum` | `.risum` |
| Prompt preset (`.risup`) | `risup` | `.risup` |

For **RisuAI chat JSON** (`risuChat` or `risuAllChats`, v1 or v2), choose **이 봇으로 본문 가져오기** (Import text for this bot) on the target bot's menu in Uimori and select the original file. Uifumi rejects chat exports and blocks repacking workspaces that still contain a previously misidentified export. Check any archives you already built before sharing them. They may contain conversations or notes.

Open a **user persona PNG** with RisuAI's user persona importer or Uimori v1.6.1+'s library importer. It stores a name, persona prompt and optional note under the PNG `persona` key. Uifumi treats PNGs with a `chara` or `ccv3` key as character cards and keeps the original PNG as the icon. Check the metadata before sharing a PNG that carries both kinds of data.

## Getting started

Extract the Windows x64 ZIP from the [latest release](https://github.com/woduseh/Uifumi/releases/latest). It includes `uifumi-studio.exe` and `uifumi.exe`. In Studio, choose **아카이브 풀어 열기** to unpack an archive, **공방 폴더 열기** to open a workspace, or **새 공방 만들기** to create one.

Run `.\uifumi.exe --help` and these local commands in PowerShell from the extracted folder or, for a source build, from `target\release`. They need no server or model. Start in a directory without `my-bot`, `imported-bot`, or `story.charx`. The `pack` command replaces an existing output file.

```powershell
.\uifumi.exe init .\my-bot --kind charx --name "New Work"
.\uifumi.exe diagnose .\my-bot
.\uifumi.exe simulate .\my-bot --message "Entered the library" --mode editdisplay --seed 42
.\uifumi.exe pack .\my-bot .\story.charx
.\uifumi.exe doctor .\story.charx
.\uifumi.exe unpack .\story.charx .\imported-bot --verify
.\uifumi.exe diff .\story.charx .\imported-bot
```

- For an existing artifact, start with `unpack` and supply the input file and a new workspace path. Use a new or empty directory for `init`, `unpack`, and `pull-uimori`. Pass `--overwrite` (MCP `overwrite: true`) only to replace a workspace. The previous workspace stays in a sibling directory reported as `backup_dir`. Its library link and assets do not carry over. This option rejects ordinary nonempty directories, repository roots, and symlinks.
- Studio saves edits made while a save is in flight on the next pass. For each file in conflict, choose **디스크 채택** (accept disk) or **내 편집 유지** (keep my edits). If that file changes again during review, check the latest diff and choose again.
- `unpack --verify` checks the extracted workspace against the source. MCP `risu_unpack` verifies by default for `action: "unpack"`. `doctor` reads back the rebuilt archive to compare normalized metadata and asset hashes for each target. Allow temporary disk space for both the extracted workspace and the rebuilt file. Use `diff` to compare two targets.

## Unpacked v2 Workspace Layout

This layout combines all three workspace kinds. Files depend on the kind and the content present. Edit plain-text files directly and use `_order.yaml` to change the order. Leave `.uifumi/raw.json` intact to preserve extension fields without their own editable file, `x_meta`, and `.risup` compression modes. Uifumi removes known API key fields when reading and writing `.risup` presets.

```text
my-bot/
├── uifumi.yaml                 # Format v2 manifest: artifact name, version, tags, preset parameters
├── description.md              # Character or module description (.risup uses main-prompt.md)
├── first-message.md            # First message (.charx), jailbreak.md for .risup
├── personality.md              # Character personality (.charx, written only when non-empty)
├── scenario.md                 # Scenario (.charx, written only when non-empty)
├── global-note.md              # Global note (.charx, .risup)
├── creator-notes.md            # Creator notes (.charx)
├── example-message.md          # Example dialogue (.charx)
├── variables.txt               # Default variables (key=value)
├── toggles.txt                 # Custom toggle definitions
├── greetings/                  # Alternate greetings (.md) + _order.yaml
├── onboarding/                 # Character onboarding: config.yaml, index.html, floating-button.html (.charx, when present)
├── lorebook/                   # Lore folders, .md entries with YAML front matter, _order.yaml
├── prompts/                    # Prompt template blocks (.risup) + _order.yaml
├── scripts/
│   ├── lua/                    # Lua triggers (.lua) + _order.yaml
│   ├── regex/                  # Regex rules (.yaml) + _order.yaml
│   └── triggers.json           # Non-Lua structured triggers and slot ordering (when present)
├── styles/background.html      # Background HTML and CSS (.charx, .risum)
├── assets/                     # Images and media
└── .uifumi/
    ├── raw.json                # Original data without a separate editable field
    ├── uimori-link.json        # Server URL, linked item ID, revision, asset cache (when linked)
    └── tests/*.yaml            # Declarative multi-turn simulation test suites (when present)
```

## Diagnostics and simulation

`diagnose` checks CBS, Lua, regex, lorebooks, onboarding HTML and configuration, asset references, and variables. Run `.\uifumi.exe audit .\my-bot --only-issues` for round-trip checks, diagnostics, simulation, and any tests you have written.

`simulate` exercises RisuAI v2026.12 and Uimori Risu behavior locally. It creates a fresh Lua environment on each turn. Check scripts that rely on persistent Lua globals in an actual chat too.

- `--seed 42` makes Lua and CBS randomness reproducible and sets the clock to midnight UTC on 2000-01-01. `--greeting-index -1` selects the default greeting and `0` selects the first alternate.
- Set chat variables with `--var hp=100`, supply an offline response for Lua `LLM`, `axLLM`, and `simpleLLM` with `--llm-mock "reply"`, or check translation post-processing regex rules with `--mode edittrans`.
- Run independent cases together with `'[{"message":"library"},{"message":"garden"}]' | .\uifumi.exe simulate .\my-bot --cases-stdin --json`.

To carry variables and chat history across turns, save this example as `my-bot\.uifumi\tests\key.yaml` and run `.\uifumi.exe test .\my-bot`. A fresh workspace contains no scenarios. Without scenarios, `test` returns exit code 1.

```yaml
scenarios:
  - name: Keep the key
    seed: 42
    turns:
      - user: Take the key
        input_text: "{{setvar::key::brass}}"
        expect:
          vars: {key: brass}
      - user: Inspect the key
        input_text: "{{getvar::key}}"
        expect:
          output_contains: ["brass"]
```

`.\uifumi.exe rename-var .\my-bot hp health --scope chat` renames chat variable references, including those in onboarding. Supported scopes are `all`, `chat`, `temp`, and `toggle`. `.\uifumi.exe optimize-webp .\my-bot` updates images and their references using lossy compression at quality 85 by default. Add `--lossless` for lossless conversion. Both commands modify workspace files.

## Uimori library sync

Uifumi syncs Risu bots, personas, modules, and presets in Uimori 1.x. The picker, `list-uimori`, and `audit --all-uimori` omit Uimori native works, personas, modules, and native creative and translation presets. Explicit IDs for these formats are rejected on pull or update. Edit native items in Uimori Studio or via Uimori MCP (`resource_read`, `resource_patch`, `resource_save`).

The CLI checks `--url` (MCP `base_url`), `UIMORI_URL`, then `UIMORI_PUBLIC_ORIGIN` and defaults to `http://127.0.0.1:4310`. Use HTTPS for remote servers. For authenticated servers, set `UIMORI_ACCESS_TOKEN` or pass the name of another environment variable with `--token-env`.

```powershell
$server = 'http://127.0.0.1:4310'
.\uifumi.exe list-uimori --url $server
$itemId = Read-Host 'ID of the item to pull'
.\uifumi.exe pull-uimori .\from-library --id $itemId --url $server
```

Without `--kind` (MCP `resource_kind`), `pull-uimori` and `audit --uimori-id` try `content` first and fall back to `prompt-preset` on HTTP 404.

**To write to the library**, run `.\uifumi.exe push-uimori .\from-library --url $server` after editing. A linked workspace reads the latest server revision and saves the local content against it. This can overwrite independent edits to the same content on the server. A missing or incompatible target stops the update.

| Goal | CLI | MCP `risu_pack` with `action: "uimori_push"` |
|---|---|---|
| Require the revision you reviewed | `--expected-revision 7` | `expected_revision: 7` |
| Update an existing item by ID and link it without pulling | `--target-id $itemId` | `target_id` or `uimori_id` |
| Create a separate item and relink | `--create-new` | `create_new: true` |
| Recompute asset hashes without using the cache | `--force-rehash` | `force_rehash: true` |
| Skip local assets and keep the remote ones | `--keep-remote-assets` | `keep_remote_assets: true` |
| Clear all remote assets when the local set is empty | `--allow-empty-assets` | `allow_empty_assets: true` |
| Preview the plan without saving to the library | — | `dry_run: true` |

- The first push from an unlinked workspace creates a new item. A new `.charx` defaults to a bot. The CLI creates a test chat for a new bot unless you pass `--no-chat`. MCP creates one only when you pass `create_chat: true`.
- Updating existing content preserves library-specific data such as linked modules, translation guides, and appearance profiles. Onboarding that exists only in the library is also kept. Once this workspace has pulled or pushed onboarding, deleting it locally removes it from the library on the next push.
- When the local asset set changes, Uifumi uploads changed images and images missing from the server (PNG, JPEG, WebP, GIF, AVIF, up to 90 MiB each). When the remote item has assets and local `assets/` is empty, explicitly choose whether to keep or clear remote assets.
- CLI `--watch` **pushes once immediately**, then pushes further local changes until you press `Ctrl+C`. It cannot be combined with `--create-new` or `--expected-revision`. Studio **Live Link** pushes on save for a linked workspace and pauses on a server URL mismatch or three consecutive failures.

### Reading a new import result

Card, module and preset imports still proceed with unsupported features (`allowPartial: true`). In CLI and MCP results, `warnings` summarizes potential differences. Each entry in `unsupported_findings` corresponds to a preparation finding with `level: "unsupported"` and includes its `code`, a Korean `message` and any supplied `params`. Images may be skipped, for example, while a preset block may be stored but never run. Empty lists are omitted. Check each entry in MCP batch `items`, or expand the success notice in Studio. For new imports, `dry_run` only checks local packing. Server findings and the stored format are available after registration.

Use `--kind persona` (MCP `content_kind: "persona"`) to **register a character card in the persona role**. Uifumi does not import dedicated RisuAI user persona PNGs. Uimori may automatically convert a simple card to a native persona, while a description with dynamic CBS—or, on Uimori v1.6.1+, character-card fields such as personality, scenario, or first message—keeps it in Risu format. Uifumi saves the `target_id` in `.uifumi/uimori-link.json` before checking the stored resource and reporting `persona_sync`.

| `persona_sync` | Next step |
|---|---|
| `risu` | Keep syncing to the same library item. |
| `native` | **Keep the original workspace.** Conversion to `native-persona-v1` can omit some card metadata or fields (including personality, scenario, and first message on Uimori 1.6.0). The library item cannot be exported back to `.charx` or updated via Uifumi. Edit it in Uimori Studio or MCP. |
| `unknown` | Registration succeeded but the stored format could not be verified. Keep the original. A normal push checks the same ID and applies edits only to a compatible Risu item. Omit `--create-new` on retries because it creates a separate item. |

After registration, `native` and `unknown` prevent CLI watch mode from starting and pause Studio Live Link. Manual updates check the live resource regardless of the saved status.

## MCP server setup

Configure your client to launch `uifumi.exe` with the argument `mcp` over stdio. Use absolute paths for file and directory arguments. Read and edit the workspace with your agent's regular file tools. Pass `dry_run: true` to preview variable renames and asset changes.

| Tool | `action` |
|---|---|
| `risu_unpack` | `unpack`, `init`, `uimori_list`, `uimori_pull` |
| `risu_pack` | `pack`, `uimori_push` |
| `risu_diagnose` | `inspect`, `diagnose`, `roundtrip`, `audit`, `diff` |
| `risu_refactor` | `rename_variable` |
| `risu_simulate` | `run`, `regex`, `test` |
| `risu_assets` | `list`, `preview`, `optimize_webp`, `import`, `rename`, `delete` |

In PowerShell with Codex CLI, run `codex mcp add uifumi '--' (Resolve-Path .\uifumi.exe).Path mcp` in the extracted directory. For clients that use `mcpServers` JSON, replace the example executable path below.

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

## Development and build (Windows)

[CI](.github/workflows/quality.yml) uses Node.js 24 and a Rust toolchain with Clippy. Run these commands from the repository root. Studio embeds `dist/`, so refresh the web bundle before a Rust release build.

```powershell
npm.cmd ci
npm.cmd run check
npm.cmd test
npm.cmd run build:web

cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
cargo build --workspace --release
```

For browser development, run `.\target\release\uifumi.exe serve --port 4320` and `npm.cmd run dev:web` in separate terminals at the repository root, then open `http://127.0.0.1:5175`. `npm.cmd run install:local` uses the [release script](scripts/release.ps1) in local install mode to copy both executables to `%LOCALAPPDATA%\Uisuite\bin`.

[Code and regression test map (Korean)](REPO-MAP.md)
