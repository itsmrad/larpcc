# Stage 25 — App-first setup, managed installs and quick onboarding (D63, D64)

**Status: design for review. Nothing here is implemented or enabled.** The
lead takes this to the user for approval before any code. After approval the
CLI part ships first; the app part starts only after the lead asks the user
again (feature rollout order). Windows stays `unsupported`, as for
[Stage 19](19-onboarding-detect.md) and [Stage 24](24-adopt-existing.md).

## 1. Goals and non-goals

Goals:

1. **App users never need Terminal or Finder for setup.** The app runs its
   built-in `larp` in the background for every step. Everything stays
   available from the CLI for people who prefer it.
2. **Every choice is a ranked list of things LarpCC found**, with one
   recommended row and plain-language reasons. "Choose another…" remains as
   the advanced fallback.
3. **LarpCC can install a fresh, private, verified copy** of Claude Code or the
   Codex CLI into its own data folder and bind it, without touching any
   existing install.
4. **Quick onboarding:** with the user's explicit consent, LarpCC previews the
   user's existing skills and MCP servers and copies the ones they select into
   its own catalog.

Non-goals:

- Installing or updating the desktop apps (Claude.app, ChatGPT.app).
- Updating, repairing or removing the user's own installs (Homebrew, npm,
  vendor installer). LarpCC never runs a package manager or a vendor install
  script.
- Enabling run, login, status or logout before their qualification rows exist
  ([Stage 03](03-account-qualification.md)). Managed installs make
  qualification reproducible; they do not bypass it.
- Importing credentials, sessions, history, settings, hooks, plugins,
  instructions files (`CLAUDE.md`, `AGENTS.md`) or project-scoped data.
- Self-updating LarpCC.

## 2. Decisions for the user

The lead asks the user to approve or change these before implementation.

| # | Decision | Proposed |
| --- | --- | --- |
| U1 | Network | `provider install` and `provider releases` are LarpCC's first network calls. They run only on an explicit user action, contact only the vendor hosts listed in §5.7, and send no credentials. |
| U2 | Trust levels | Versions in LarpCC's reviewed pin table install as **pinned**. Any other version, including "latest", installs only if the vendor publishes a checksum for it, and shows as **vendor-verified, not reviewed by LarpCC, not qualified**. Nothing without a vendor checksum installs. |
| U3 | Default version | The newest pinned version that has a qualification row for this machine; if none, the newest pinned version; "latest" only when the user asks. |
| U4 | Kept versions | Keep the bound version plus one previous version per provider; older ones are removed after a successful install. |
| U5 | Imports read provider homes | Reverses part of D1, as D64 asks. Only the files and keys in §6.2 are read, only after a consent prompt, and only to build a preview. |
| U6 | MCP import scope | Command, arguments and environment variable **names** only. Values, headers and tokens are never imported. This needs a widening of the Stage 07 argument rule (§6.4), which the user must approve. |
| U7 | Open in Terminal | Terminal.app by default via a generated `.command` file; a "Copy command" fallback for other terminals. Disabled with a reason until `run` is qualified. |
| U8 | New dependencies | An HTTPS client using the system trust store, an OpenPGP signature verifier and gzip/tar readers (§5.5). LarpCC has none of these today. |

## 3. Choosing without Finder (D64 A)

### 3.1 Every place the app opens a file chooser today

| # | Where | Picks | New ranked source | Fallback |
| --- | --- | --- | --- | --- |
| F1 | Setup, CLI row (`OnboardingView.swift` `chooseProvider`) | Claude Code / Codex executable | §4 choice list: detected installs, managed installs, "Install a fresh copy" | "Choose another file…" |
| F2 | Profile page and Settings, Bind sheet, tool kind (`ProfileSheets.swift`) | CLI executable | Same list as F1 | "Choose another file…" |
| F3 | Bind sheet, app kind (`ProfileSheets.swift`) and Desktop Apps page | `Claude.app` / `ChatGPT.app` | `provider detect` `desktop_apps` rows (already found by Stage 19) | "Choose another app…" |
| F4 | Add Skill (`CatalogSheets.swift`) | Skill package folder | §6 discovered skills, not yet in the catalog | "Choose another folder…" |
| F5 | Add MCP Server, command transport (`CatalogSheets.swift`) | Server program | §6 discovered MCP servers; then programs referenced by them and common launchers found on `PATH` (§3.3) | "Choose another program…" |
| F6 | Developer larp override (`LarpCCApp.swift`, debug builds only) | A `larp` build | Unchanged. Developer-only; release builds have no chooser. | — |

No other chooser exists in the app today. New UI added by this stage uses the
same pattern and adds no new Finder-first path.

### 3.2 One choice-list pattern

Each sheet shows a short list, one row per option:

- **Title** in plain words ("Claude Code 2.1.330, installed by Homebrew").
- **One line of state**: Recommended, In use, Qualified, Not qualified yet,
  Can't be used (with the reason in plain words).
- **Details** disclosure with the path, how it was found and the SHA-256 for
  people who want them. A path is never needed to proceed.
- Rows that can't be used stay visible, greyed, with the reason and the
  suggested next step (often "Use a fresh copy instead").
- The recommended row is preselected; the confirm button names the action
  ("Use this copy", "Install and use", "Add 3 skills").

### 3.3 How the lists are produced

The app never scans the disk itself. It runs `larp` JSON reads in the
background when the sheet opens and caches the result by registry revision,
as setup already does.

| List | `larp` read | What is read |
| --- | --- | --- |
| CLI executables | `provider detect` (Stage 19) + `provider installs` (§5) | Stat, trust checks, bounded hash, approved version probe; LarpCC's own `installs/` |
| Desktop apps | `provider detect` | Bundle metadata, as Stage 19 |
| Skills | `import scan --skills` (§6) | Only after consent; only the §6.2 skill folders |
| MCP servers | `import scan --mcp` (§6) | Only after consent; only the §6.2 files and keys |
| MCP programs | `mcp programs` (new, §9) | Absolute commands named by discovered servers, plus `node`, `npx`, `uv`, `uvx`, `python3`, `bun`, `bunx`, `deno`, `docker` resolved on `PATH`, using Stage 19's guarded walk and budget, stat and trust checks only; never executed |

Before consent, the skills and MCP lists show only LarpCC's own catalog and a
card: **"Read your existing skills and MCP servers?"** (§6.1). Nothing inside
a provider home is listed, stat-ed or opened before the user accepts.

## 4. Binding choices (D63 item 1)

Per provider, the bind sheet and the setup step show three groups:

**(a) Found on this Mac.** Every `provider detect` executable plus every
managed install. Order:

1. The current binding, if it is still `ok`.
2. Any bindable copy whose exact bytes have a qualification row
   (`qualified:true`), managed before non-managed.
3. The newest managed install.
4. Other bindable copies: native installer, then Homebrew, then npm/bun, then
   unknown (Stage 19 `install_kind` order).
5. Copies that can't be bound, greyed, with the reason.

The first usable row is **Recommended**. One click binds it
(`provider bind ... --expected-revision`), with a confirmation only when it
replaces a binding.

**(b) Use a fresh copy managed by LarpCC.** Shows the version it would
install and its state, for example "Claude Code 2.1.330 — reviewed by LarpCC,
not qualified yet" or "Latest (2.1.335) — checked against the vendor's
checksum, not reviewed by LarpCC". It also shows the download size, the host
it downloads from, and that nothing else on the Mac changes. When no row in
(a) is usable, (b) is Recommended.

**(c) Choose another file…** Opens the existing file chooser; the CLI's
validation is unchanged.

Plain-language reasons for Stage 19 `bind_reason` values come from a fixed
table in the app, for example:

| Reason (CLI) | App text |
| --- | --- |
| group/other-writable ancestor | "Another account on this Mac could change this copy, so LarpCC can't trust it." |
| inside a provider home | "This copy lives inside an account folder, which LarpCC never uses." |
| script or shim | "This is a launcher script, not the program itself." |
| inside the LarpCC data folder | "Managed copies are chosen from the list above." |
| any other | "LarpCC can't verify this copy." |

Each greyed row offers "Use a fresh copy instead" when (b) is available.

## 5. LarpCC-managed fresh installs (D63 item 2)

### 5.1 Commands

```text
larp cc provider install claude|codex [--version recommended|latest|V]
                                      [--no-bind] [--replace] [--from-file PATH]
                                      [--progress-fd N] [--json]
larp cc provider installs [--provider claude|codex] [--json]
larp cc provider uninstall claude|codex --version V [--yes] [--json]
larp cc provider releases claude|codex [--json]
```

- `install` resolves the version (§5.6), downloads, verifies, commits and,
  unless `--no-bind`, binds the result. Replacing an existing binding needs
  `--replace`, like `provider bind`. If the exact version is already
  installed and its receipt and bytes verify, nothing is downloaded.
- `installs` lists managed installs from LarpCC's own folder. No network.
- `uninstall` removes one managed version. It refuses the bound version and
  asks for confirmation (`--yes` in scripts).
- `releases` is a network read: what the vendor offers now and what the pin
  table knows. The app calls it only when the user presses
  "Check for a newer version".
- `--from-file` installs an artifact the user downloaded themselves (offline
  machines). It must match a **pinned** digest; vendor-only verification needs
  the network.
- `--progress-fd N` writes progress lines to an inherited descriptor (§7.2).
  stdout keeps exactly one JSON envelope and stderr stays empty.

### 5.2 Layout and atomic install

```text
<root>/installs/                         0700
  lock                                   install lock (taken before the registry lock)
  staging/<nonce>/                       0700, download and extraction
  claude/<version>-<os>-<arch>/          0500 after commit
    claude                               0500, the vendor binary, unmodified
    receipt.json                         0400
  codex/<version>-<os>-<arch>/
    codex                                0500
    receipt.json                         0400
```

The receipt records provider, version, OS, architecture, SHA-256, size, trust
level (`pinned` or `vendor`), the exact source URLs and the LarpCC version that
installed it. No timestamps from the network, no account data.

Install order, under the install lock:

1. Check free space: at least twice the expected size plus 64 MiB, else
   `disk_space`.
2. Create `staging/<nonce>` with `O_EXCL` semantics, 0700.
3. Stream the download into a new file, hashing as it arrives, with the size
   cap from §5.5. Refuse a body longer or shorter than the expected size.
4. Verify (§5.5). Any mismatch deletes the staging folder and refuses
   `verification_failed`. Nothing is retried automatically.
5. Extract if the artifact is an archive (§5.4), accepting exactly one regular
   file entry with the expected name (Codex: `codex-<target>`, installed as
   `codex`). Links, devices, extra entries,
   absolute or `..` names and oversize entries refuse.
6. `fsync` the file, set modes, `fsync` the folder, then `rename` the staging
   folder to its final name and `fsync` `installs/<provider>`.
7. Take the registry lock, check `--expected-revision`, bind (unless
   `--no-bind`), commit.

A crash before step 6 leaves only `staging/<nonce>`, which is inert, never
bindable and removed by the next install. A crash between 6 and 7 leaves a
complete, unbound install that `installs` lists and `install` reuses. An
existing final folder whose receipt or bytes differ refuses `drift`; LarpCC
never overwrites it.

### 5.3 Binding a managed install

Registry v6 adds an optional `managed:{version,sha256}` to a CLI binding. A
v6 registry is refused by older LarpCC as `newer_schema` (the app already
treats v6 as newer). The registry moves to v6 only on the first managed bind.

The general rule that refuses executables inside the LarpCC data folder stays.
It gains one exception, checked with the same no-follow component walk:
the path is exactly `<root>/installs/<provider>/<dir>/<exe>`, the receipt
parses, the receipt digest equals the binding's digest, a fresh bounded hash
of the file equals both, and the folder and file are owned by the user and not
writable by anyone. `provider bind` with a path inside `installs/` still
refuses and points to `provider install`.

[Stage 03](03-account-qualification.md) rejects "copied providers". A managed
install is not a copy of another installation. It is the vendor's own
artifact, byte for byte, checked against the vendor's checksum or a reviewed
pin. Qualification rows add `install_kind:"managed"`; a row admits a managed
install only if it lists that kind and the exact digest. The digest check
before every dispatch is unchanged.

### 5.4 Official distribution channels

Researched 2026-12-15 from vendor pages only; nothing was downloaded or run.
Each vendor's own install script is **not** used: LarpCC fetches the same
files the script fetches and checks them itself. The pin-table PR re-checks
every URL below.

**Claude Code.** The vendor recommends the native installer; Homebrew, Linux
package repositories, WinGet and npm (`@anthropic-ai/claude-code`, which
pulls the same native binary through per-platform optional packages) are also
supported ([setup][cc-setup]). The installer script at `claude.ai/install.sh`
redirects to `downloads.claude.ai/claude-code-releases/bootstrap.sh`, which
uses this layout (read from the script text):

| File | URL under `https://downloads.claude.ai/claude-code-releases` |
| --- | --- |
| Newest version | `/latest` |
| Manifest (per-platform `checksum` SHA-256 and `size`) | `/<version>/manifest.json` |
| Manifest signature (detached GPG, 2.1.89 and later) | `/<version>/manifest.json.sig` |
| Binary | `/<version>/<platform>/claude` |

Platforms: `darwin-arm64`, `darwin-x64`, `linux-x64`, `linux-arm64`,
`linux-x64-musl`, `linux-arm64-musl` (LarpCC picks musl only when the system C
library is musl). The setup page documents the per-platform checksums, the
manifest signature, the signing key at
`https://downloads.claude.ai/keys/claude-code.asc` with fingerprint
`31DD DE24 DDFA B679 F42D 7BD2 BAA9 29FF 1A7E CACE`, that macOS binaries are
signed by "Anthropic PBC" and notarized, and that Linux binaries are not
individually signed ([setup][cc-setup]). Updates are blocked on every path by
`DISABLE_UPDATES=1`, which the vendor recommends "when distributing Claude
Code through your own channels"; `CLAUDE_CONFIG_DIR` sets the config folder
([environment variables][cc-env]). A `stable` pointer file is not documented
and is not used; "latest" means `/latest`. Requirements: macOS 13+, Ubuntu
20.04+, Debian 10+, Alpine 3.19+ ([setup][cc-setup]).

**Codex CLI.** The vendor offers a standalone installer script, npm
(`@openai/codex`), a Homebrew cask and binaries on GitHub Releases
([README][codex-readme], [install][codex-install]). LarpCC uses **GitHub
Releases**, the documented binary channel:

| Item | Value |
| --- | --- |
| Release metadata | `https://api.github.com/repos/openai/codex/releases/tags/rust-v<version>` (and `/releases/latest` for "latest"; prereleases such as `-alpha.N` are never chosen as latest) |
| Asset per platform | `codex-aarch64-apple-darwin.tar.gz`, `codex-x86_64-apple-darwin.tar.gz`, `codex-aarch64-unknown-linux-musl.tar.gz`, `codex-x86_64-unknown-linux-musl.tar.gz`; each archive holds one file named after its platform ([README][codex-readme]) |
| Checksum | The release API's per-asset `digest` (`sha256:…`), cross-checked with the release's `codex-package_SHA256SUMS` when it lists the asset |
| Download hosts | `github.com` redirecting to GitHub's release-asset host; both on the allowlist |

The standalone installer's own host (`releases.openai.com/codex`) has
undocumented metadata paths, so LarpCC does not depend on it. Codex reads
`CODEX_HOME` (the folder must exist) ([environment variables][codex-env]), and
the update check is the `check_for_update_on_startup` setting
([config reference][codex-config]); a managed-install launch row passes it as
`-c check_for_update_on_startup=false`, never by editing `config.toml`.
Requirements: macOS 12+, Ubuntu 20.04+/Debian 10+ ([install][codex-install]).
Observed latest stable: `rust-v0.177.4` (2026-12-12).

[cc-setup]: https://code.claude.com/docs/en/setup
[cc-env]: https://code.claude.com/docs/en/env-vars
[codex-readme]: https://github.com/openai/codex/blob/main/README.md
[codex-install]: https://github.com/openai/codex/blob/main/docs/install.md
[codex-env]: https://learn.chatgpt.com/docs/config-file/environment-variables
[codex-config]: https://learn.chatgpt.com/docs/config-file/config-reference

### 5.5 Verification

Every check must pass, in this order; any failure deletes staging and refuses.

| Step | Claude Code | Codex CLI |
| --- | --- | --- |
| 1. Expected digest | Pinned: the compiled SHA-256. Vendor: the manifest's `platforms[<platform>].checksum`. | Pinned: the compiled SHA-256. Vendor: the release API `digest` for the exact asset name. |
| 2. Signed metadata | Vendor installs of 2.1.89+: `manifest.json.sig` must verify against the compiled public key with the fingerprint above. Older versions are installable only if pinned. Pinned installs also check the manifest when online; a manifest that disagrees with the pin refuses. | No signed checksum file exists for macOS. If the asset is listed in `codex-package_SHA256SUMS`, both must agree. |
| 3. Stream | SHA-256 and size of the downloaded bytes equal step 1. | Same, for the `.tar.gz`; then the extracted file's SHA-256 is recorded in the receipt and is what bindings and rows pin. |
| 4. Platform signature (macOS) | Static code signature valid, Developer ID, team identifier equal to the compiled Anthropic team ID. | Static code signature valid, team identifier equal to the compiled OpenAI team ID. |
| 5. File type | Mach-O or ELF for the expected architecture; Stage 19 native-header rule. | Same. |

LarpCC downloads directly, so the file carries no quarantine attribute and
Gatekeeper does not prompt; LarpCC neither adds nor removes that attribute.
Step 4 is LarpCC's own signature check in place of that prompt.

Team IDs and the Claude public key are recorded in the pin-table PR from the
vendor files themselves, then compiled in. Until a team ID is recorded, step 4
refuses on macOS, so nothing installs before that review.

What this does and does not prove: a pinned install is exactly the bytes a
LarpCC reviewer recorded from the vendor. A vendor-only Claude install is
bound to Anthropic's signing key. A vendor-only Codex install is only as
trustworthy as GitHub's TLS and API plus the macOS code signature; on Linux
there is no second check (Linux `.sigstore` bundles exist, but verifying them
needs a sigstore client, which is left for a later amendment). The app says
"checked against the vendor's checksum" for vendor installs and never
"reviewed" or "qualified".

New dependencies, each justified in the implementation PR: an HTTPS client
using the platform trust store, an OpenPGP signature verifier (signature
verification only), and gzip/tar readers for the Codex archive. macOS signature
checks use the Security framework through existing platform code.

### 5.6 Version policy

- **recommended** (default): the newest pinned version for this OS and
  architecture that has a qualification row; if no row exists yet (true today,
  since all rows are empty), the newest pinned version. Shown as "Reviewed by
  LarpCC, not qualified yet" until a row exists.
- **latest**: resolved from the vendor's channel pointer (§5.4) at install
  time. Installs only if vendor-verifiable. Shown as "Not reviewed by LarpCC,
  not qualified".
- **V**: an exact version. Pinned if the table has it, otherwise vendor-verified.

The pin table is compiled into LarpCC and changes only through a reviewed PR
that records the vendor URL, the digest, how it was obtained and the date. A
later LarpCC can mark a pin `revoked`; `installs` then shows that version as
"withdrawn", the app recommends switching, and `install` refuses it. Binding
an already installed revoked version refuses; an existing binding keeps
working until qualification rows say otherwise (Stage 03 already revalidates
bytes before every dispatch).

This is what makes G1 reproducible: a qualification row names a managed
install by version and digest, and every machine that installs that pin gets
exactly those bytes.

### 5.7 Network

LarpCC has never used the network before (Stage 11 LIVE usage is the user-run
exception through the official client). Managed installs are its first direct
downloads, so:

- **When:** only during `provider install` (not with `--from-file`) and
  `provider releases`. Never in the background, on launch, on a timer or as a
  side effect of detect, bind, doctor or the app opening.
- **Consent:** the app's install sheet states the host, the size and that
  nothing else changes; pressing Install is the consent. The CLI command is
  itself the explicit action.
- **What is contacted:** only these hosts, over HTTPS: `downloads.claude.ai`
  for Claude Code; `api.github.com`, `github.com` and GitHub's release-asset
  download host for Codex (the exact host names are fixed in the pin-table
  PR from observed redirects). Redirects are
  followed only to hosts on that list, at most 5 hops. TLS uses the system
  trust store. No HTTP fallback.
- **What is sent:** a plain GET with a fixed `User-Agent: larp/<version>`. No
  cookies, no authorization header, no account data, no machine identifiers.
  LarpCC never reads a token for this.
- **Proxies:** honour `HTTPS_PROXY`/`https_proxy` and `NO_PROXY`; on macOS also
  the system proxy settings. Proxy credentials are not supported in this stage.
- **Offline or blocked:** fail fast with `network_unavailable` and the hint to
  use `--from-file` with a pinned artifact. Connect timeout 15 s, no-progress
  timeout 30 s, no overall cap for the download itself (the app offers Cancel).

### 5.8 Keeping the copy unchanged

A managed copy must not update itself, because its bytes are what LarpCC
verified. Three layers:

1. The folder and file are read-only (0500/0500) and the folder is owned by
   the user, so an in-place self-update fails.
2. Launch rows for managed installs set the vendor's documented "don't
   auto-update" setting (§5.4). This is row data, reviewed with the row.
3. Before every dispatch Stage 03 re-hashes the bytes; a change refuses.

Updating is always an explicit `provider install` of a new version.

### 5.9 Keeping versions and uninstalling

After a successful install and bind, LarpCC keeps the bound version and the
one before it, and removes older managed versions of that provider. The app
shows "Free up space" when more are kept (for example after `--no-bind`
installs). Removal uses the Stage 04 handle-relative, no-follow deletion
against the verified install identity, and never follows a link out of
`installs/`. Uninstalling the bound version refuses `conflict` with the hint to
bind something else first. Forgetting the binding never deletes the files.

`installs/` is per user, inside the user's own data root. LarpCC never installs
for other users, never asks for an administrator password and never writes
outside the data root.

## 6. Quick onboarding: import existing skills and MCP servers (D64 B)

Researched 2026-12-15 from vendor docs and the `skills` CLI's public source;
nothing was run and no real home was read. Only Claude Code and Codex
locations are scanned; folders other agents use are not.

### 6.1 Consent and flow

D64 partly reverses D1: LarpCC now **reads** specific files inside provider
homes. It still never writes, moves, links into or deletes anything there.

1. Setup gains a step **"Bring your existing skills and MCP servers"**, also
   reachable from the Skills and MCP Servers pages ("Import from your existing
   setup…"). It opens on a consent card:

   > **Read your existing skills and MCP servers?**
   > LarpCC will look in these places: *(list of the §6.2 locations that apply,
   > for the default homes and any added existing accounts)*. It reads only
   > skill folders and MCP server lists. It never reads sign-ins, keys, chat
   > history or settings. MCP secret values are never copied; servers that
   > need one are marked "Needs setup". Nothing is imported until you choose.
   >
   > [Not now] [Read and show me]

2. "Read and show me" runs `import scan --yes --json` in the background with
   progress. The CLI asks the same question on a terminal, or needs `--yes`.
3. The preview lists skills and servers grouped by source, each with a
   status (New, Already in LarpCC, Changed since last import, Needs setup,
   Can't import + reason). New items are preselected; Changed items are not.
4. The user picks; "Import N items" runs `import apply` with the selected keys
   and `--expected-revision`. Imported skills follow Stage 06 defaults (enabled
   for active CLI profiles); imported MCP servers follow Stage 07 defaults
   (disabled unless sync-all is on).
5. A server that was only missing secret values (`secret_value`) imports
   with environment or header **references** of the same names; the app then
   lists the variable names the user must provide in their own environment,
   and the server stays disabled until they turn it on. A server that needs
   any other fix (`command_not_absolute`, `arg_not_allowed`) is not imported;
   "Set up…" opens the normal Add Server sheet prefilled with what was safe
   to keep.

The consent is per run; LarpCC stores no "always allow" flag, and no scan
ever runs in the background or at launch.

### 6.2 Exactly what is read

`<claude>` is `$CLAUDE_CONFIG_DIR` if set, else `~/.claude`; `<codex>` is
`$CODEX_HOME` if set, else `~/.codex`; for an adopted home, its stored path.

| Source id | Location | What is read | Why |
| --- | --- | --- | --- |
| `claude-skills` | `<claude>/skills/<name>/` | Immediate subfolders with a `SKILL.md`; skips `synced/` (skills synced from the user's claude.ai account, which come back through the account) and dot entries such as `.trash/` | Claude Code personal skills ([skills][cc-skills]). The docs say `CLAUDE_CONFIG_DIR` moves personal settings and `.claude.json` ([directory][cc-dir]); that skills move with it is what the `skills` CLI assumes ([definitions][sk-defs]), not stated by Anthropic, so the scan uses `<claude>/skills` and reports it `absent` if missing. |
| `agents-skills` | `~/.agents/skills/<name>/` | Same | Codex user skills ([Codex skills][cx-skills]) and the `skills` CLI's canonical global store; its Claude installs are symlinks from `~/.claude/skills` into here by default, `--copy` makes copies ([agents][sk-agents], [commands][sk-cmds]). |
| `codex-skills` | `<codex>/skills/<name>/` | Same, only if present | Older Codex location kept "for backwards compatibility … until we fully deprecate" ([PR 10437][cx-pr]); current support is unconfirmed, so it is scanned only when it exists. |
| `claude-mcp` | `~/.claude.json`, or `$CLAUDE_CONFIG_DIR/.claude.json` when set ([MCP quickstart][cc-mcpq]); for an adopted home, the file Stage 24 recorded | Top-level `mcpServers` only (Claude's **user** scope) | User-scope servers live there; local-scope servers sit under `projects["<path>"]` and project scope in `.mcp.json` ([MCP][cc-mcp]). Both are project-specific and not read. The same file "holds your account details … per-project state such as trust decisions" ([settings][cc-settings]), hence the streaming parser in [threats](../contracts/threats.md). |
| `codex-mcp` | `<codex>/config.toml` | The `[mcp_servers.<name>]` tables only | Codex MCP servers ([Codex MCP][cx-mcp]); keys per ([config reference][codex-config]). Project `.codex/config.toml` files are not read. |

Not read at all: plugin and enterprise skills, project `.claude/skills` and
`.agents/skills`, the `skills` CLI lock file (`~/.agents/.skill-lock.json`),
other agents' folders (`~/.cursor`, `~/.config/agents`, …), and everything
else inside the homes.

Field mapping for MCP (§6.4):

| Source field | Claude (`mcpServers`) | Codex (`mcp_servers`) | Result |
| --- | --- | --- | --- |
| Transport | `type`: `stdio` (default), `http`/`streamable-http`, `sse`, `ws` | `command` → stdio; `url` → streamable HTTP | `ws` → `unsupported` (`transport`) |
| Program | `command` | `command` | Absolute path kept; bare name resolved (§6.4); `${…}` in it → `needs_setup` |
| Arguments | `args` | `args` | Per §6.4 rule; any `${…}` → `needs_setup` (`arg_not_allowed`) |
| Environment | `env` values: `"${NAME}"` → reference `NAME`; `${NAME:-default}` → reference, default dropped with a warning; anything else → `needs_setup` | `env_vars` → references; any `env` table entry → `needs_setup` | Names only |
| Headers | `headers`: same rule as `env`; `headersHelper` → `unsupported` (`headers_helper`; it runs a command) | `env_http_headers` → header references; `bearer_token_env_var` → `Authorization` reference; any `http_headers` entry → `needs_setup` | Names only |
| Other | `timeout`, `alwaysLoad` dropped | `cwd` → `unsupported` (`cwd`, LarpCC has no working-directory field); `enabled=false` → `unsupported` (`disabled`); timeouts, `required`, tool filters dropped | Listed in the preview as "not imported" |

[cc-skills]: https://code.claude.com/docs/en/skills
[cc-dir]: https://code.claude.com/docs/en/claude-directory#directory-locations
[cc-mcp]: https://code.claude.com/docs/en/mcp
[cc-mcpq]: https://code.claude.com/docs/en/mcp-quickstart
[cc-settings]: https://code.claude.com/docs/en/settings
[cx-skills]: https://learn.chatgpt.com/docs/build-skills
[cx-pr]: https://github.com/openai/codex/pull/10437
[cx-mcp]: https://learn.chatgpt.com/docs/extend/mcp?surface=cli
[sk-agents]: https://github.com/vercel-labs/skills/blob/main/docs/agents.md
[sk-cmds]: https://github.com/vercel-labs/skills/blob/main/docs/commands.md
[sk-defs]: https://github.com/vercel-labs/skills/blob/main/src/agents/definitions.ts

Nothing else in these homes is opened, listed or stat-ed. In particular never:
credential files, the Keychain, `auth.json`, sessions, history, logs,
`projects/`, plugin folders, caches, settings files other than the ones named,
and project-level files in repositories.

Locations come from the same rules as [Stage 24](24-adopt-existing.md): the
environment override if set, else the default; adopted homes use their stored
path after the stored identity check (a drifted home is skipped with
`drift`). A home that Stage 24 would refuse (`home_dir`, `not_owned`,
`data_root_overlap`, `shared_home`) is skipped with that reason. Every path is
opened through the Stage 19 guarded walk, no-follow except for the one
top-level skill link rule below. Budgets: 256 skill folders per source,
1,024 in total, 32 MiB per config file (`~/.claude.json` grows with
project history; it is streamed, not loaded), 10 seconds.

### 6.3 Skills import

- One candidate per immediate subfolder of a skill store that contains a
  regular file `SKILL.md`. Nothing deeper is scanned until the package rules
  read it.
- A top-level entry that is a symlink (how the `skills` CLI links installs
  into agent folders) is followed once, only if it resolves inside another
  known store in §6.2; otherwise it is listed as `symlink` and skipped. The
  same package found through several stores is shown once, under its real
  location, by digest.
- The package is checked and copied with the unchanged Stage 06 rules (no
  links inside, no special or hard-linked files, dot and credential-shaped
  names refuse the package, 1,000 files/16 MiB/16 levels). It becomes an
  ordinary catalog skill; LarpCC never links back to the source.
- Stage 06 refuses sources inside vendor homes (`forbidden_source`). This
  stage adds one narrow exception, used only by `import apply`: a source that
  `import scan` reported from a §6.2 skill store, re-verified by identity and
  digest. `skills add PATH` keeps refusing vendor homes.
- Names: the folder name if it fits the catalog grammar; otherwise the
  preview proposes a valid name the user can edit. A name already used by a
  different skill is `conflict` and proposes `<name>-<provider>`.

### 6.4 MCP import

- Only user-scope servers from the files in §6.2. Project-scope servers
  (`.mcp.json`, project entries) are out of scope.
- Kept: server name, transport, absolute command, arguments, and the **names**
  of environment variables and headers. Never kept: env values, header values,
  bearer tokens, OAuth settings, working directories, timeouts, tool filters.
- Values are looked at only to classify them, then dropped: a value that is
  only a reference to a variable (`${NAME}` for Claude, `env_vars` or
  `bearer_token_env_var` for Codex) becomes that reference; any literal value
  makes the server **needs setup** (`secret_value`): it imports with a
  reference of the same name, the literal is dropped, and the name is listed
  so the user can provide the value in their environment.
- Command: an absolute path passing Stage 07's component checks is kept; a
  bare name (`npx`, `uvx`, `node`) is resolved once with the guarded `PATH`
  walk and shown in the preview (`command_not_absolute` if not found).
- Arguments: today Stage 07 accepts only `--stdio` and `--transport=stdio`.
  Proposed amendment (U6): an imported argument is accepted when it passes the
  credential-shape rules in [threats](../contracts/threats.md) and contains no
  `=`-joined value that looks like a secret; otherwise the server is
  `needs_setup` (`arg_not_allowed`). Without the amendment most imported
  servers would be `needs_setup`.
- URLs: Stage 07 accepts https with path exactly `/mcp` or `/sse` and no
  credentials, query or fragment. Anything else is `unsupported`
  (`url_shape`); loopback http is `unsupported` until its adapter review.
  Servers that rely on OAuth are `unsupported` (`oauth`), since live MCP OAuth
  stays disabled.
- Servers marked disabled in the source are listed as `unsupported`
  (`disabled`) and not preselected.

### 6.5 Re-running

Import is idempotent and keyed by source and name. Each re-scan compares with
the catalog: identical digest or definition is **Already in LarpCC**; a
different one is **Changed** and is never applied over the existing entry
(a changed skill imports under a new name the user confirms; a changed server
updates only through the normal edit flow after the user confirms the diff of
names, never values). Removing something from the source never removes it
from LarpCC. LarpCC stores no record of the source beyond the catalog entry
itself.

## 7. The app does the CLI work (D63 item 3)

### 7.1 Flows the app drives through `larp`

| Flow | `larp` command(s) | When |
| --- | --- | --- |
| Find installs | `provider detect --json`, `provider installs --json` | Setup and every bind sheet open |
| Bind | `provider bind P PATH [--replace] --expected-revision R --json`; `app bind ...` for desktop | User picks a row |
| Install a fresh copy | `provider install P --version V --progress-fd 3 --expected-revision R --json` | User presses Install |
| Check for newer | `provider releases P --json` | User presses "Check for a newer version" |
| Remove old copies | `provider uninstall P --version V --yes --expected-revision R --json` | User presses Remove |
| Add existing accounts | `profile adopt ... --json` (Stage 24) | Setup step |
| New profile | `profile add NAME --provider P --expected-revision R --json` | Setup step, optional |
| Import skills/MCP | `import scan ... --json`, then `import apply ... --json` | Setup step, Skills page, MCP page |
| Open in Terminal | none; the app opens Terminal running `larp cc run NAME` | Only once `run` is qualified (§8) |

The CLI stays complete: every row above is a normal CLI command, and the CLI
help points app users to the same steps.

### 7.2 Progress, cancel and errors

- Reads keep the existing 15-second deadline. `provider install`,
  `provider releases` and `import scan` are long reads/changes with no
  deadline; the app shows a progress sheet with Cancel.
- Progress: `larp` writes one JSON line per event to the descriptor given by
  `--progress-fd` (`resolving`, `downloading {received,total}`, `verifying`,
  `extracting`, `installing`, `binding`, `scanning {done,total}`). The app
  reads it on a background queue, caps each line at 1 KiB and the stream at
  1 MiB, and ignores unknown events. The final result is still the single
  stdout envelope.
- Cancel sends SIGTERM to the direct `larp` child, then SIGKILL after 5 s. An
  install cancelled before the commit leaves only a staging folder; after the
  commit the install is complete and the app refreshes to show the real state.
  An import is applied in one catalog transaction, so a cancel leaves either
  all or none.
- Errors map codes to fixed text with one suggested next step. "Copy
  Diagnostics" copies the app and `larp` versions, the command name, the error
  code and the progress event reached. It never copies paths inside provider
  homes, URLs with query strings, or server output.

## 8. Open in Terminal (D63 item 4)

The profile page's "Open in Terminal" button exists today and is disabled.
Design once `run` has a qualification row:

- The button is enabled only when `status PROFILE --json` reports that the
  profile's bound executable is admitted for `run` on this machine (a new
  boolean `run_admitted` beside `qualified`, computed with the same admission
  checks, no native process). Until then the reason reads "Launching from
  LarpCC isn't available yet for this version of Claude Code." with a "Why?"
  link to the qualification explanation.
- The app writes `~/Library/Application Support/LarpCC/terminal/<profile-id>.command`
  (folder 0700, file 0700; the app's first file of its own, outside the larp
  data root) with a fixed template: `#!/bin/sh`, `exec '<bundled larp>' cc run
  '<name>'`. Both values are single-quoted with `'` escaped; profile names
  already follow a restricted grammar. No environment, no secrets, no
  arguments beyond the name. The file is rewritten each time.
- It opens that file with Terminal.app through `NSWorkspace` (no Automation
  permission, no AppleScript). A preference "Open in" lists terminal apps
  registered to open `.command` files; the default is Terminal.
- "Copy command" puts `larp cc run <name>` on the clipboard for any other
  terminal. It uses the `larp` on the user's `PATH` only if they installed it
  there; otherwise it copies the full path to the bundled `larp`.
- `larp cc run` does its own admission again; the app's check is only for
  showing the button.

## 9. CLI contract sketch

The JSON shapes are in [CLI JSON v1 §Managed installs and imports
(stage 25 sketch)](../contracts/cli-v1.md#managed-installs-and-imports-stage-25-sketch).
They are a sketch for review, not yet in the schema; the schema and examples
change in the implementation PR.

## 10. Delivery plan (after approval)

1. **CLI PR A — managed installs.** Pin table (empty or with reviewed pins),
   download/verify/install/uninstall/releases, registry v6 managed binding,
   progress fd. Tests against a local fake HTTPS server only.
2. **CLI PR B — import scan/apply.** Skills and MCP discovery and import,
   Stage 06/07 amendments, synthetic homes only.
3. **App PR C** (after the lead asks the user): choice lists for F1–F5, install
   sheet with progress, import step, plain-language reasons.
4. **App PR D** (after `run` qualification): Open in Terminal.
5. **Menu bar:** nothing planned; asked separately per rollout order.

A pin-table PR that adds real digests is separate and needs the user's go,
because recording a digest means someone downloads the artifact (on the Mac,
per D62, not on AWS).

## 11. Tests

All tests are synthetic. No test or agent downloads a vendor artifact, runs a
vendor installer or reads a real home (RULES hard rules 1–3). Rust runs on AWS
through `larpcc-cargo`; Swift and the app on the Mac (D62).

| ID | Covers |
| --- | --- |
| `stage25_install_*` | Local fake HTTPS server with a test CA, invented artifacts and manifests. Pinned and vendor paths, wrong digest, swapped manifest, bad GPG signature with a test key, redirect to an off-list host, TLS failure, short/long/cut bodies at every 10%, oversize, `ENOSPC`, archive with links/extra/`..` entries, kill at each install step, concurrent installs (lock), `--from-file` with and without a pin, idempotent re-install, `drift` on a changed final folder. |
| `stage25_network_*` | Every command other than `install`/`releases` with a resolver that fails the test on any lookup; captured request headers are exactly the allowlist; proxy variables honoured. |
| `stage25_bind_*` | Managed carve-out accepts only the exact receipt-matching path; a changed byte, mode, owner or receipt refuses; `provider bind` into `installs/` refuses; v6 write only on first managed bind; v6 refused by an older build. |
| `stage25_uninstall_*` | Keep-two pruning, bound version refuses, links inside `installs/` refused not followed, outside sentinels survive. |
| `stage25_import_*` | Synthetic `HOME`, `CLAUDE_CONFIG_DIR`, `CODEX_HOME` and `~/.agents` trees. Every entry not in §6.2 sealed `0o000`, credential names as FIFOs; bytes, mode and mtime unchanged after a scan. Sentinel secrets in every MCP value position and sentinel account data in every other `~/.claude.json` key never appear in output, catalog, renders or progress. Symlinked skill installs inside and outside the known stores. Consent: no lookup inside a home without `--yes`. Re-scan statuses `same`/`changed`/`conflict`; apply `drift`. |
| `stage25_progress_*` | Progress lines on the given descriptor only; stdout one envelope; stderr empty; cancel at each phase. |
| App (Mac) | Choice-list ranking from fixture envelopes, plain-language reasons, install sheet with progress and cancel, consent card, import preview selection, Copy Diagnostics content, Open in Terminal disabled reason. |

## 12. Open questions

1. **Linux Codex verification.** Is GitHub TLS plus the release digest enough
   for vendor-only Codex installs on Linux, or should LarpCC wait for a
   sigstore verifier and allow only pinned Codex versions on Linux until then?
   Proposed: pinned-only on Linux for Codex.
2. **Who records pins.** Recording a pin means downloading the vendor artifact
   once to read its digest and team ID. Proposed: a Mac worker does it in a
   throwaway folder, never runs it, and deletes it; the user approves that step.
3. **MCP argument rule (U6).** Widen Stage 07's argument allowlist for imported
   servers to "any argument that passes the credential-shape rules", or keep it
   closed so that most imported servers land as `needs_setup`?
4. **Bare command names.** Imported MCP servers often name `npx` or `uvx`
   without a path. Proposed: resolve once at import with the guarded `PATH`
   walk, show the resolved path in the preview, and store the absolute path.
5. **Project-scoped MCP and skills.** Out of scope here (they live in
   repositories). Confirm.
