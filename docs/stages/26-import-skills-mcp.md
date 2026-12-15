# Stage 26 — Import existing skills and MCP servers (D64)

D64 partially reverses D1 for one narrow case. With the user's consent, Larp CC
reads a fixed set of non-credential files in the provider homes and copies
skills and reference-only MCP definitions into its own catalog. It never links
to a source, never edits a source, never executes anything, and never imports
an MCP environment value, header value or token. macOS and Linux only; Windows
and `--host` return `unsupported` (exit 2) before any read.

```text
larp cc skills import --scan
larp cc skills import ID... [--expected-revision R]
larp cc mcp import --scan [--project DIR]...
larp cc mcp import ID... [--project DIR]... [--expected-revision R]
```

`--scan` and IDs are mutually exclusive; one is required. At most 256 IDs,
no duplicates, each matching the scan ID grammar, else `usage` (exit 2).
`--project` is repeatable (at most 16) and names a directory whose `.mcp.json`
is read; it must be absolute. JSON shapes are in
[CLI v1](../contracts/cli-v1.md#import-existing-skills-and-mcp-stage-26-additive).

## Homes

For each provider the home is the adopted external profile's recorded home
([stage 24](24-adopt-existing.md)) when one exists, else the default home
(`$CLAUDE_CONFIG_DIR` or `~/.claude`; `$CODEX_HOME` or `~/.codex`). The stage 24
refusals apply to every source: `relative_env`, `data_root_overlap`,
`home_dir`, `shared_home`, `not_owned`. An adopted record whose home no longer
has the recorded identity makes that provider's sources `refused`/`drifted`.

## Sources (exactly these, nothing else)

| Source ID | What is read | Vendor reference |
| --- | --- | --- |
| `claude` (skills) | `<claude home>/skills/<name>/` | [Claude Code skills](https://code.claude.com/docs/en/skills): personal skills at `~/.claude/skills/<name>/SKILL.md`; [`CLAUDE_CONFIG_DIR`](https://code.claude.com/docs/en/env-vars) relocates the config directory. |
| `codex` (skills) | `<codex home>/skills/<name>/` | [Codex skills](https://learn.chatgpt.com/docs/build-skills); `$CODEX_HOME/skills` is the deprecated user location Codex still loads ([host_roots.rs](https://github.com/openai/codex/blob/main/codex-rs/ext/skills/src/host_roots.rs)). |
| `agents` (skills) | `$HOME/.agents/skills/<name>/` | Codex user skills (`$HOME/.agents/skills`, same references), and the canonical global directory of the skills.sh installer ([skills.sh](https://skills.sh)). Its Claude Code global directory is `$CLAUDE_CONFIG_DIR/skills` or `~/.claude/skills`, already the `claude` source. Its Codex global directory is `~/.agents/skills`. |
| `claude` (MCP) | top-level `mcpServers` of `.claude.json`: `<home>/.claude.json` when `CLAUDE_CONFIG_DIR` is set, else `$HOME/.claude.json` | [Claude Code MCP scopes](https://code.claude.com/docs/en/mcp): user scope lives in `~/.claude.json`; [`.claude/` directory](https://code.claude.com/docs/en/claude-directory): `CLAUDE_CONFIG_DIR` moves `.claude.json`. Per-project (`projects.*.mcpServers`, local scope) entries are never read. |
| `codex` (MCP) | `[mcp_servers.<name>]` of `<codex home>/config.toml` | [Codex MCP](https://learn.chatgpt.com/docs/extend/mcp?surface=cli), `RawMcpServerConfig` in [mcp_types.rs](https://github.com/openai/codex/blob/main/codex-rs/config/src/mcp_types.rs). |
| `project-<12 hex>` (MCP) | top-level `mcpServers` of `<DIR>/.mcp.json` for each `--project DIR` | Claude Code project scope, same reference. The ID is the first 12 hex digits of SHA-256 over the absolute `DIR` as given. |

Skill directory entries that are symlinks are listed as `unsupported`/`symlink`
and never followed. The skills.sh installer symlinks `~/.claude/skills/<name>`
to `~/.agents/skills/<name>` by default, so the real copy appears under the
`agents` source. Entries whose names start with `.` (such as Codex's bundled
`.system`) or have credential shapes (`auth.json`, `*.pem`, `id_*`) are skipped
without being listed or opened. A source with more than 256 entries is refused
with `too_many`.

## Strict reading rules

- Only the files and keys above. No other file in a home is opened. Credential
  files (`.credentials.json`, `auth.json`), the Keychain, sessions, history,
  logs and project directories are never opened; tests prove this with FIFO
  sentinels.
- `.claude.json`, `.mcp.json` and `config.toml` are opened no-follow, must be
  regular files owned by the user and at most 16 MiB, and are parsed in memory.
  Everything except the `mcpServers` / `mcp_servers` value is discarded during
  parsing; it is not stored, logged or printed. Parse failures report only
  `invalid`. A config file that is group- or world-writable is refused as
  `writable_by_others`, and so is a skills folder with such a folder on its
  path; the fix is `chmod -R go-w <path>` (Linux's default umask 002 causes it).
- When the package reader refuses one skill, its item names the cause found in
  the skill folder (metadata only, no-follow, dot and credential names
  untouched): `symlink`, then `not_owned`, then `writable_by_others` (fix:
  `chmod -R go-w <path>`), then `hidden_entry`, then `acl` on macOS (fix:
  `chmod -R -N <path>`), and `unsafe_path` only when none applies. One budget
  of 2,002 listed entries bounds the whole check; once it is spent the check
  stops and reports what it found, else `unsafe_path`. Human output prints the
  fix under the item, using the folder's real name (or only the source path
  when that name is not printable ASCII), with every path single-quoted for
  the shell (`'` becomes `'\''`). The JSON carries no paths for items. Human
  output prints a path (on `Source` lines, in hints and in fix commands) only
  when it is entirely printable ASCII (0x20-0x7e); otherwise it prints
  `<path with unprintable characters>` and leaves the command out, so control
  characters in a home or project path never reach the terminal.
- Import only (plain `skills add` is unchanged): inside a skill, exactly
  `.DS_Store` regular files and `.git` folders, regular files (submodule or
  worktree pointers) or symlinks are skipped. The name is checked first, and
  only those two names get a no-follow metadata check. They are never opened,
  entered or followed, not copied and not counted toward the file, byte or depth limits;
  `skipped_entries` counts them. Finder writes `.DS_Store` into folders it
  shows and git installs carry `.git`; neither is part of a skill. Any other
  dot entry refuses the skill as `hidden_entry`, with its skill-relative path
  in `hidden_entry` and the hint "It contains a hidden file or folder
  ({name}), which Larp CC doesn't import. Remove it, or import the skill by
  hand." (names that are not plain printable ASCII fall back to
  `unsafe_path`).
- Skills are read through the `skills add` package reader: no-follow,
  regular files only, no symlinks or hardlinks, no dot or credential names,
  1,000 files / 16 MiB / 16 levels, portable names; one scan holds at most 256 MiB of
  package bytes in all. Folders are read in name order and reading stops once
  the budget is spent, so later skills are `too_large`. `import ID...` reads only
  the selected packages. The bytes are hashed and
  **copied** into the managed store; the source is never linked.
- MCP: only the command path, arguments, environment variable **names** and
  `env_http_headers` / `${VAR}` header references are kept. Environment
  values, header values, `bearer_token` and every other field are dropped.

## MCP mapping

| Source field | Result |
| --- | --- |
| Claude `type` absent or `stdio`, Codex `command` | stdio: `command` must be absolute and an existing file, `args` must pass the stage 07 allowlist (`--stdio`, `--transport=stdio`) |
| Claude `type` `http`, `streamable-http`, `sse`; Codex `url` | http: the stage 07 URL rules (https, path exactly `/mcp` or `/sse`) |
| Claude `env` key with value exactly `${KEY}`; Codex `env_vars` | env reference `KEY` |
| Claude `env` key with any other value; Codex `env` key | env reference `KEY`, listed in `setup` (`needs_setup:true`): the user must provide `KEY` themselves |
| Claude `headers` value exactly `${VAR}`; Codex `env_http_headers` | header reference `HEADER=VAR` |
| Any other header value; Codex `http_headers` | `unsupported`/`literal_header` |
| Codex `bearer_token_env_var`, `bearer_token` | `unsupported`/`bearer_token` |
| Codex `startup_timeout_sec`, `startup_timeout_ms`, `tool_timeout_sec`, `enabled`, `required`, `name` | ignored |
| Any other field (`cwd`, tool filters, OAuth, helpers, Claude `ws`) | `unsupported`/`option` or `transport` |

Names are ASCII-lowercased and must then satisfy the catalog name grammar, else
`unsupported`/`name` with a null name and an opaque ID. Two entries of one
source that lowercase to the same name are both `unsupported`/`collision`.

## States and idempotence

Each scanned item is compared with the current catalog by name:
`new` (absent), `imported` (identical: same skill digest or same MCP
definition), `changed` (the name holds different content) or `unsupported`
(with a reason). Re-scanning after an import shows the item as `imported`.

`import ID...` performs a fresh scan, then checks every selected ID before the
first write: `import_not_found` (not in the scan), `import_unsupported`
(unsupported item or refused source), `import_changed` (the catalog has
different content under that name; remove it first), `import_duplicate` (two
selected IDs share a name with different content). Any refusal leaves the
catalog unchanged. `imported` items are reported as `unchanged`.

Revision discipline: `--expected-revision` is checked before the scan. Each
item then commits in its own skills/MCP transaction, in the order given, each
expecting the revision the previous one produced, so a concurrent writer makes
the import stop with `conflict`. If a later item fails, earlier ones stay
imported and the error is returned; a re-scan shows them as `imported`.

New skills follow the stage 06 defaults (enabled for every active CLI profile).
New MCP servers follow the stage 07 `sync_all` value (off by default:
disabled everywhere). Imported entries are ordinary catalog entries: list,
matrix, enable/disable, remove and host catalog sharing treat them as any other.

## Tests

`cargo test --workspace --locked stage26_` with synthetic homes only (`HOME`,
`CLAUDE_CONFIG_DIR`, `CODEX_HOME` pointed at temporary directories).
Credential files and a session file are FIFO sentinels, so any open would hang.
`.claude.json` carries fake account fields and literal env values that must
never appear in output or in the data root.

## Follow-ups (deferred)

- Bind what a scan showed to what an import copies: an `--expected-sha256
  ID=HEX` option, or a content digest inside skill and MCP IDs, so that an
  import refuses when a source changed after the user reviewed the scan.
  Today the import re-scans and copies the current content.
- Let the app fix a refused skill's permissions itself, since app users never
  get shell commands: for example a consented `skills import --fix-permissions
  ID` that removes group and other write bits (`go-w`) only inside that one
  skill folder, no-follow and owner-only, then re-scans. Ownership and ACL
  fixes stay manual.
