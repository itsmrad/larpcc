# Stage 25 — App-first setup, managed installs and quick onboarding (D63, D64)

This is the umbrella design for D63 and D64. The CLI parts are **built in
#76/#77; this document merges after them**. It describes them as built:

- [Stage 26](26-import-skills-mcp.md) (PR #76): importing existing skills and
  MCP servers.
- [Stage 27](27-managed-install.md) (PR #77): LarpCC-managed provider installs.

Their stage docs and the [CLI contract](../contracts/cli-v1.md) are
normative. Where this document differs from them, they win.

Two parts of this document are **not built yet**:

- The app-first part (§5). The app work starts only after the lead asks the
  user (feature rollout order).
- The hardening follow-ups (§6, H1–H11).

Windows and `--host` routing return `unsupported`, as for
[Stage 19](19-onboarding-detect.md) and [Stage 24](24-adopt-existing.md).

## 1. Goals and non-goals

Goals:

1. **App users never need Terminal or Finder for setup.** The app runs its
   built-in `larp` in the background for every step. The CLI keeps every
   capability for people who prefer it.
2. **Every choice is a ranked list of what LarpCC found.** One row is
   recommended, and each row has a plain-language reason. "Choose another…"
   remains as the advanced fallback.
3. **LarpCC can install a fresh, verified copy** of Claude Code or the Codex
   CLI into its own data folder and bind it. No existing install is touched.
4. **Quick onboarding.** LarpCC previews the user's existing skills and MCP
   servers and copies the ones the user selects into its own catalog.

Non-goals:

- Installing or updating the desktop apps.
- Changing the user's own installs. LarpCC runs no package manager and no
  vendor install script.
- Enabling run, login, status or logout before their
  [Stage 03](03-account-qualification.md) qualification rows exist.
- Importing any of these: credentials, sessions, history, settings, hooks,
  plugins, or instruction files such as `CLAUDE.md` and `AGENTS.md`.

## 2. What was built

| D63/D64 ask | Built in | Commands |
| --- | --- | --- |
| Install a fresh copy managed by LarpCC | #77, [Stage 27](27-managed-install.md) | `provider install`, `provider install --list-versions`, `provider uninstall` |
| Import existing skills | #76, [Stage 26](26-import-skills-mcp.md) | `skills import --scan`, `skills import ID...` |
| Import existing MCP servers | #76, [Stage 26](26-import-skills-mcp.md) | `mcp import --scan [--project DIR]...`, `mcp import ID... [--project DIR]...` |
| Detected options instead of Finder | Existing `provider detect` (Stage 19) plus the scans above | App work, §5 |
| The app does the CLI work in the background | — | App work, §5 |
| Open in Terminal | — | App work, §5.8; waits for `run` qualification |

## 3. Managed installs as built (#77)

### 3.1 Commands

```text
larp cc provider install claude|codex [--version V] [--replace] --yes [--progress] [--json]
larp cc provider install claude|codex --list-versions [--yes] [--json]
larp cc provider uninstall claude|codex (--version V | --all) --yes [--json]
```

Every command also accepts `--expected-revision`.

`install`:

- Without `--yes` it refuses with `confirmation_required` (exit 2). It makes
  no network request and writes nothing.
- A version that is already installed and still verifies is only bound;
  nothing is downloaded (`already_installed:true`).
- If a different binding already exists and `--replace` is missing, the
  result is `conflict` (exit 2). The verified copy is kept, so a later
  `--replace` binds it without downloading again.
- JSON command name: `provider.install`. The data is the common mutation
  receipt plus an `install` object with:
  - `provider`, `version`, `qualified` and `platform`;
  - `path`, `sha256`, `size` and `source_url`;
  - `already_installed`;
  - `binding`: `bound`, `replaced` or `unchanged`.
- Warnings: `not_qualified` and `prerelease`.

`--list-versions` returns `provider.install.versions`:

- Without `--yes` it contacts nothing and lists only the qualified versions
  and the installed copies.
- With `--yes` it also reads the vendor's channel pointers.
- The data has `network` (`contacted` or `not_contacted`), `recommended` and
  `recommended_qualified`.
- `versions` holds one row per version: `version`, `sources`, `qualified`,
  `installed`, `bound` and `path`. Each source is `qualified`, `stable`,
  `latest` or `installed`.

`uninstall` returns `provider.uninstall` with `removed` and `kept_bound`:

- It never removes the bound copy. `--version` naming the bound copy is
  `conflict` (exit 1). `--all` keeps the bound copy and reports it in
  `kept_bound`.
- A version that isn't installed is `not_found`.
- Without `--yes` the result is `usage` (exit 2).
- It also sweeps leftover staging folders.

### 3.2 Version policy

1. `--version V` installs exactly V.
2. Otherwise LarpCC uses the newest version that has an approved
   qualification row for this provider, OS and architecture.
3. Otherwise it uses the vendor's newest stable version, with
   `qualified:false` and a `not_qualified` warning.

There is never an automatic update.

When a qualification row exists for the installed version, the executable
must also match that row's SHA-256; otherwise the result is
`checksum_mismatch`. A qualification row therefore already pins the exact
bytes that were qualified.

### 3.3 Channels and verification

LarpCC downloads the files itself and never runs a vendor script. The vendor
sources were checked on 2026-12-15:

- [Claude Code setup][cc-setup], which covers install methods, the
  per-platform checksums, the manifest signature and macOS signing;
- the [Codex README][codex-readme] and [Codex install docs][codex-install].

| | Claude Code | Codex CLI |
| --- | --- | --- |
| Version pointer | `https://downloads.claude.ai/claude-code-releases/stable` | `https://api.github.com/repos/openai/codex/releases/latest` (`tag_name` is `rust-v<version>`) |
| Checksum source | `…/<version>/manifest.json`, `platforms.<platform>.{binary,checksum,size}` | Release API `assets[].digest` (`sha256:<hex>`) and `size` |
| Artifact | `…/<version>/<platform>/claude` | `https://github.com/openai/codex/releases/download/rust-v<version>/codex-<target>.tar.gz`, which redirects to `release-assets.githubusercontent.com` |
| Platforms | `darwin-arm64`, `darwin-x64`, `linux-arm64`, `linux-x64`, and the `-musl` variants | `x86_64` or `aarch64`, each `-apple-darwin` or `-unknown-linux-musl` |
| Checks | The manifest `version` equals the request; the SHA-256 and size match | The `browser_download_url` is exactly the release path; the digest and size match; the archive's single member is a regular file, extracted with the system `tar` and renamed to `codex` |

Two vendor checks are **not** done yet: the Claude manifest's OpenPGP signature
(H2) and the Codex Linux sigstore bundles (H9).

### 3.4 Layout and binding

```text
<data root>/managed/                       0700
<data root>/managed/<provider>/            0700, .lock (flock, 0600)
<data root>/managed/<provider>/<version>/  0700
    claude | codex                         0755
    install.json                           0600 receipt
```

How an install runs:

- It holds a per-provider `flock`; a concurrent install gets `busy`.
- It downloads into `.staging-<version>-<pid>/` and verifies there.
- It moves the result into place with an atomic rename followed by `fsync`.
- Any failure removes the staging folder.

Before a copy is reused, it must still hash to the receipt's digest.

Binding goes through the existing validator. That validator gains one
exception to its "inside the data root" refusal: exactly
`<root>/managed/<provider>/<version>/<claude|codex>`. The exception is
checked by path and by directory identity. Every other executable trust rule
still applies.

### 3.5 Network

- The client is `/usr/bin/curl`, run with HTTPS-only redirects (at most 5),
  TLS 1.2 or later, and the system trust store.
- The environment is cleared except for the proxy and CA variables. No
  token, cookie, netrc or authorization header is ever sent (except
  credentials in a user-configured proxy URL, sent only to that proxy), and
  the GitHub API is called anonymously.
- Fixed hosts: `downloads.claude.ai`, `api.github.com`, `github.com` and
  GitHub's release-asset host.
- Size caps: 1 MiB for metadata and 512 MiB for artifacts.
- Error codes:
  - `offline` and `network`;
  - `checksum_mismatch`;
  - `too_large`, `not_found` and `busy`.
- `--progress` writes NDJSON events to **stderr**; stdout stays one envelope.
  The events are `phase` (`resolve`, `metadata`, `download`, `verify`,
  `extract`, `install`, `bind`) and `download` (`received`, `total`).

## 4. Imports as built (#76)

### 4.1 Commands

```text
larp cc skills import --scan
larp cc skills import ID... [--expected-revision R]
larp cc mcp import --scan [--project DIR]...
larp cc mcp import ID... [--project DIR]... [--expected-revision R]
```

| Command | JSON command name | Data |
| --- | --- | --- |
| `skills import --scan` | `skills.import.scan` | Sources and items |
| `skills import ID...` | `skills.import` | `imported` and `unchanged` |
| `mcp import --scan` | `mcp.import.scan` | Sources and items |
| `mcp import ID...` | `mcp.import` | `imported` and `unchanged`; each imported server carries `needs_setup` and `setup` |

Item IDs have the form `<source id>:<name>`, or `<source id>:~<12 hex>` when
the name is unusable (its `name` is then null). Item states are `new`, `imported`,
`changed` and `unsupported`; an `unsupported` item carries a reason.

`import ID...` runs a fresh scan first, then validates every selected ID
before the first write. Its refusals are:

- `import_not_found`;
- `import_unsupported`;
- `import_changed`;
- `import_duplicate`;
- `conflict`, for a stale revision or a concurrent write.

Each item commits in its own transaction. Items already committed stay
imported, and a re-scan shows them as `imported`. The CLI has no consent
flag: running `--scan` is the explicit action (see H10).

### 4.2 Sources

The homes follow Stage 24: an adopted home while its identity still matches,
otherwise the default home. Stage 24's refusals apply.

| Source | Read |
| --- | --- |
| `claude` skills | `<claude home>/skills/<name>/` |
| `codex` skills | `<codex home>/skills/<name>/` |
| `agents` skills | `$HOME/.agents/skills/<name>/`. This is the Codex user location and the canonical global store of the [skills.sh][skills-sh] installer. |
| `claude` MCP | The top-level `mcpServers` of `.claude.json`: `$HOME/.claude.json` when the home is `$HOME/.claude`, else `<home>/.claude.json` (a `CLAUDE_CONFIG_DIR` home). Per-project entries are never read. |
| `codex` MCP | `[mcp_servers.<name>]` in `<codex home>/config.toml` |
| `project-<12 hex>` MCP | `mcpServers` of `<DIR>/.mcp.json`, for each `--project DIR` |

Reading rules:

- Skill symlinks are listed as `unsupported`/`symlink` and never followed. A
  skill that the `skills` CLI linked into `~/.claude/skills` therefore shows
  up under `agents`, where the real copy lives.
- Config files are opened no-follow and non-blocking, and must be regular,
  owned by the user, not group- or world-writable and at most 16 MiB. Everything except the MCP key is discarded while parsing.
- Skills are copied with the `skills add` package rules and never linked.

### 4.3 MCP mapping

What is kept:

- **stdio servers** (Claude `type` absent or `stdio`, Codex `command`): the
  command, which must be absolute and an existing file, and arguments that
  pass the Stage 07 allowlist, which today is only `--stdio` and
  `--transport=stdio`;
- **HTTP servers** (Claude `type` `http`, `streamable-http` or `sse`, Codex
  `url`): the URL, under the Stage 07 URL rules (https, path exactly `/mcp` or
  `/sse`);
- environment variable names;
- `${VAR}` header references, and Codex `env_http_headers`.

An item's `transport` is `stdio`, `http` or null when it cannot be determined.

How values are handled:

- A literal environment value becomes a reference of the same name, listed
  in `setup` (`needs_setup:true`).
- A literal header or a bearer token makes the server `unsupported`.
- Other fields are `unsupported` with reason `option` or `transport`.

The MCP `unsupported` reasons are `name`, `collision`, `transport`,
`command_path` (the command is not absolute or not an existing file), `args`,
`url` (the URL breaks the Stage 07 rules), `literal_header`, `bearer_token`,
`option`, `env_name`, `secret_literal`, `too_many_refs` and `invalid`.

## 5. App-first design (not built; app PRs after the lead asks the user)

### 5.1 Every place the app opens a file chooser today

| # | Where | Picks | Ranked source | Fallback |
| --- | --- | --- | --- | --- |
| F1 | Setup, CLI row (`OnboardingView.swift` `chooseProvider`) | Claude Code or Codex executable | §5.4: detected installs, managed installs, "Install a fresh copy" | "Choose another file…" |
| F2 | Bind sheet, tool kind (`ProfileSheets.swift`) | CLI executable | Same as F1 | "Choose another file…" |
| F3 | Bind sheet, app kind, and the Desktop Apps page | `Claude.app` or `ChatGPT.app` | `provider detect` `desktop_apps` | "Choose another app…" |
| F4 | Add Skill (`CatalogSheets.swift`) | Skill folder | `skills import --scan` items in state `new` | "Choose another folder…" |
| F5 | Add MCP Server, command transport (`CatalogSheets.swift`) | Server program | `mcp import --scan` items (whole servers), then H11 for single programs | "Choose another program…" |
| F6 | Developer larp override (`LarpCCApp.swift`, debug builds only) | A `larp` build | Unchanged | — |

### 5.2 One choice-list pattern

- Each row has a plain title (for example "Claude Code 2.1.345, installed by
  a package manager") and one state line: Recommended, In use, Qualified, Not
  qualified yet, or Can't be used plus the reason.
- A **Details** disclosure shows the path and digest. A path is never needed
  to proceed.
- Rows that can't be used stay visible and greyed, with a next step such as
  "Use a fresh copy instead".
- The recommended row is preselected, and the button names the action.

### 5.3 How the lists are produced

The app never scans the disk itself. It runs `larp` JSON reads in the
background and caches each result by registry revision:

- `provider detect` and `provider install P --list-versions` for CLI copies.
  `--list-versions` runs without `--yes`, so it uses no network.
- `provider detect` for the desktop apps.
- `skills import --scan` and `mcp import --scan` for skills and MCP servers,
  only after the consent card (§5.5).

### 5.4 Binding choices

**(a) Found on this Mac.** These are `provider detect` executables plus the
installed rows from `--list-versions`, in this order:

1. The current binding, when its detect row has `bound && bindable`.
2. Qualified bindable copies, managed copies first.
3. The newest managed copy.
4. Other bindable copies, in Stage 19 `install_kind` order.
5. Copies that can't be used, greyed, with the reason.

**(b) Use a fresh copy managed by LarpCC.** This row shows the version
`--list-versions` recommends and whether that version is qualified.
"Check for newer" runs `--list-versions --yes`. The install sheet names the
hosts and says nothing else on the Mac changes; pressing Install is the
consent, and the app then runs `install --yes`. When no row in (a) is usable,
(b) is the recommended row.

**(c) Choose another file…**

Stage 19 `bind_reason` values map to fixed plain text. Examples:

- "Another account on this Mac could change this copy, so LarpCC can't trust
  it."
- "This is a launcher script, not the program itself."
- App-only text, not a `bind_reason`: "Managed copies are chosen from the
  list above."

### 5.5 Import step and consent

The import step is reachable from setup, the Skills page and the MCP Servers
page. It opens on a card:

> **Read your existing skills and MCP servers?** LarpCC will look in: *(the
> §4.2 locations for the default and added homes)*. It reads your skill
> folders. It opens your Claude Code and Codex config files but keeps only the
> MCP server list. It never opens sign-in files, keys or chat history, and
> never copies MCP secret values. Nothing is imported until you choose.

What happens after the user accepts:

- The app runs both scans and shows a preview grouped by source.
- `new` items are preselected. `changed` and `unsupported` items are not;
  `unsupported` items show their reason.
- The user selects items, and the app runs `skills import ID...` and
  `mcp import ID...` with `--expected-revision`.
- Imported servers with `needs_setup` list the variable names the user must
  provide.

Consent applies to one run only; nothing is remembered and nothing scans in
the background. Project servers (`--project DIR`) are offered only for
folders the user names.

### 5.6 Flows the app drives

| Flow | Command |
| --- | --- |
| Find copies | `provider detect --json`, `provider install P --list-versions --json` |
| Check for newer | `provider install P --list-versions --yes --json` |
| Bind | `provider bind P PATH [--replace] --expected-revision R --json` |
| Install | `provider install P [--version V] [--replace] --yes --progress --expected-revision R --json` |
| Remove old copies | `provider uninstall P --version V --yes --expected-revision R --json` |
| Add existing accounts | `profile adopt ... --json` (Stage 24) |
| Import | `skills import --scan --json` and `mcp import --scan --json`, then `... import ID... --expected-revision R --json` |
| Open in Terminal | None; see §5.8 |

### 5.7 Progress, cancel and errors

**Progress.** `provider install --progress` reports on stderr. The app's
process bridge currently requires an empty stderr and fails closed. For this
one call it must instead parse stderr as capped NDJSON: at most 1 KiB per
line and 1 MiB in total, with unknown events ignored. Any other stderr bytes
still fail. H8 would move progress to its own descriptor.

**Cancel** terminates the direct `larp` child:

- An install cancelled before the rename leaves only a staging folder, which
  the next run sweeps.
- An import stops between items. The app then re-scans to show what landed.

**Errors** map to fixed text with one suggested next step. Copy Diagnostics
copies:

- the app and `larp` versions;
- the command name and error code;
- the last progress phase.

It never copies a URL or a path inside a provider home.

### 5.8 Open in Terminal

The button stays disabled, with a reason, until `run` is admitted for the
profile's bound executable. That needs a status field such as `run_admitted`
from the admission checks; no native process is started to compute it.

When enabled, the app works like this:

1. It writes `~/Library/Application Support/LarpCC/terminal/<profile-id>.command`.
   The folder and file are both 0700. This is the app's first file of its
   own.
2. The file uses a fixed template: `#!/bin/sh` and
   `exec '<bundled larp>' cc run '<name>'`, single-quoted.
3. The app opens the file through `NSWorkspace`. That opens Terminal by
   default, or the terminal app the user chose, and needs no AppleScript or
   Automation permission.

"Copy command" is the fallback for other terminals. `larp cc run` runs its
own admission again.

## 6. Hardening follow-ups

Size: **S** is about a day or less. **M** is a few days, or adds a dependency
or a schema change.

| # | Follow-up | Rationale | Size |
| --- | --- | --- | --- |
| H1 | Compiled pin table and trust labels | Today a version without a qualification row is trusted only through the vendor's metadata. A reviewed table of version, platform and SHA-256 would let installs be labelled **pinned** or **vendor-verified, not reviewed**, and would allow revoking a bad version. Qualification rows already pin qualified versions; H1 covers reviewed but not yet qualified versions. | M |
| H2 | Verify the OpenPGP signature on the Claude manifest | The Claude Code publisher signs `manifest.json` (2.1.89 and later) with the key whose fingerprint `31DD DE24 DDFA B679 F42D 7BD2 BAA9 29FF 1A7E CACE` is published in the [setup docs][cc-setup]. Verifying it means a compromised download host can't also forge the checksums. It needs a verify-only OpenPGP dependency. | M |
| H3 | macOS team-ID check | Check that the code signature is valid and that its team ID matches the one compiled in for the Claude Code publisher or the Codex publisher. This is an independent publisher check, especially for Codex, which has no signed checksum file. Uses the Security framework already linked; team IDs are recorded with H1. | S |
| H4 | Block vendor self-update | Bytes that change break the verified digest. Three parts: (a) make managed folders and files read-only (0500); (b) launch rows for managed copies set `DISABLE_UPDATES=1` for Claude ([env vars][cc-env]) and pass `-c check_for_update_on_startup=false` to Codex ([config reference][codex-config]); (c) keep the Stage 03 re-hash before every dispatch, which exists already. (b) lands with the first run row. | S |
| H5 | `--from-file` offline install | For machines without network or behind strict proxies. Accept a file the user downloaded only if it matches a pinned digest. Needs H1. | S |
| H6 | Keep the bound version plus one previous | Today copies pile up until `uninstall`. After a successful install and bind, prune older managed versions with the existing safe removal, and show "Free up space" in the app. | S |
| H7 | Mark managed bindings in the registry | Store `managed:{version,sha256}` on the binding. `provider list`, `status` and `doctor` could then show where a copy came from, and qualification rows could require `install_kind:"managed"`. Needs a registry version bump; older builds refuse it as `newer_schema`. | M |
| H8 | Progress on its own file descriptor | The contract keeps stderr empty in JSON mode, and the app fails closed on stderr. A `--progress-fd N` channel would keep both rules intact without the app special case in §5.7. | S |
| H9 | Verify Codex sigstore bundles on Linux | Linux Codex has no second check beyond GitHub's digest. Needs a sigstore verifier dependency. | M |
| H10 | Consent flag for import scans | `install` needs `--yes`, but `skills/mcp import --scan` reads provider homes without one. Requiring `--yes`, or asking on a terminal, makes the CLI match the app's consent card. | S |
| H11 | MCP programs on `PATH`, and bare command names | Imported servers that name package-runner launchers without a path are `unsupported`/`command_path`. Resolve them once with Stage 19's guarded `PATH` walk, show the result in the preview, and store the absolute path. Also list common launchers for F5. | S |

## 7. Decisions for the user

| # | Decision | Status and recommendation |
| --- | --- | --- |
| U1 | The network is used only on an explicit install or version check, only to the vendor hosts in §3.5, and with no credentials (except credentials in a user-configured proxy URL, sent only to that proxy) | **Approved by the user (D63).** Built this way in #77. |
| U2 | Trust levels: pinned vs vendor-verified | **Recommend H1 + H2 + H3 before the app offers any non-qualified version as Recommended.** Until then the app labels such copies "checked against the vendor's checksum, not qualified". |
| U3 | Default version | **Recommend keeping it as built:** newest qualified, otherwise the vendor's stable version, marked not qualified. Add the H1 pinned tier when H1 lands. |
| U4 | How many versions to keep | **Recommend H6:** the bound version plus one previous, with older ones pruned after a successful install. As built, all copies are kept until `uninstall`. |
| U5 | Reading provider homes to import | **Approved by the user (D64).** Built in #76 for the files in §4.2 only. |
| U6 | Arguments of imported MCP servers | As built, the Stage 07 allowlist is unchanged, so most real servers come back `unsupported`/`args`. **Recommend a separately reviewed Stage 07 amendment:** accept arguments that pass the credential-shape screen, and refuse `${…}` and anything that looks like a secret. |
| U7 | Open in Terminal | **Recommend §5.8 as designed:** a `.command` file through `NSWorkspace` plus Copy command, built only after `run` is qualified. |
| U8 | New dependencies | #77 adds none; it uses the system `curl` and `tar`. **Recommend adding only what the hardening needs:** an OpenPGP verifier with H2, and a sigstore verifier with H9. |

## 8. Open questions (with recommendations)

1. **Codex on Linux before H9.** Recommend: once H1 exists, offer only pinned
   Codex versions on Linux; until then, mark Linux Codex installs "not
   qualified" as today.
2. **Who records pins (H1) and team IDs (H3).** Recommend: a Mac worker
   downloads each artifact once into a throwaway folder, never runs it,
   records the digest and signature details, and deletes it. The user
   approves that step.
3. **MCP arguments (U6).** Recommend the amendment above, reviewed on its own
   PR.
4. **Bare command names.** Recommend H11.
5. **Project-scoped MCP.** Built as opt-in per folder (`--project DIR`).
   Recommend the app offers it only for folders the user names, never by
   scanning.

## 9. Delivery and tests

The CLI is in #76 and #77 with their own `stage26_` and `stage27_` tests:
synthetic homes, a loopback fake server, and no vendor contact.

The next steps are:

1. **App PR** (after the lead asks the user): F1–F5 choice lists, the install
   sheet with progress and cancel, the import step with consent, and plain
   reasons.
2. **Open in Terminal**, after `run` qualification.
3. **H1–H11** as separate small PRs, in the order the user approves.

App tests use fixture envelopes and cover:

- ranking and reasons;
- the consent card;
- preview selection;
- progress parsing (stderr NDJSON caps);
- cancel;
- Copy Diagnostics content;
- the Open in Terminal disabled reason.

[cc-setup]: https://code.claude.com/docs/en/setup
[cc-env]: https://code.claude.com/docs/en/env-vars
[codex-readme]: https://github.com/openai/codex/blob/main/README.md
[codex-install]: https://github.com/openai/codex/blob/main/docs/install.md
[codex-config]: https://learn.chatgpt.com/docs/config-file/config-reference
[skills-sh]: https://skills.sh
