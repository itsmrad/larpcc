# Phase 0 threat review — DELETE and MCP SECRETS

Import is **OUT OF SCOPE**, not an unreviewed migration/adoption escape hatch.
Fresh profiles only; v2 migration moves eligible empty/synthetic directories.
Local filesystem only; no same-user/privileged sandbox guarantee. This review
specifies controls and tests, not implementation certification.

| Threat | Required control and discriminating acceptance |
|---|---|
| Traversal / malicious deletion manifest or journal | derive profile folder from immutable validated ID, fixed install roots, relative allowlist; never accept arbitrary cleanup path. Forge ../, absolute, device/UNC and alternate-stream names; outside sentinel remains |
| Symlink/reparse/mount race | retained trusted ancestry, handle-relative no-follow recursive removal, every tag refused/traversed never; leaf unlink only where safe; rename/swap rendezvous preserves outside sentinel. Path check then remove_dir_all is forbidden |
| Concurrent edits / forged ownership | registry/lifecycle lock order, snapshot revision, independent identity+hash validation, durable journal; drift fails before tombstone or leaves recoverable tombstone afterwards. No marker-only deletion |
| Crash before tombstone | no destructive cleanup has begun, snapshot unchanged or safe pending journal blocks consumers |
| Crash after tombstone / reference removal / folder removal / final commit | deterministic idempotent per-phase replay; alias/MCP/skill reference cleanup transaction; reads cannot treat partial state as active; every fsync/rename boundary fault-injected |
| Child survives crashed launcher | cooperative locks do not prove liveness after SIGKILL/OS crash or constrain direct native clients. Human quiescence plus reviewed native checks required, uncertainty refuses; never kill guessed PID or reuse ID |
| Renamed or copied macOS provider app | The name-filtered scan misses renamed or copied `Claude.app` or `ChatGPT.app` bundles running under other names. The `SingletonLock` backstop applies only if the app left a lock in the profile's desktop directory. Without that lock the backstop provides no coverage. Close such apps before deleting the profile. |
| A live macOS process has lost its executable path | an initial `ENOENT` triggers a bounded argument check bracketed by process start-time probes. Missing arguments or `ESRCH` clear that PID only when a later probe shows it exited or was reused; a matching live stamp, including an exiting process, stays busy. Exiting or unreadable `ENOENT` results are terminal Busy and do not retry. A signed candidate's `CandidateUncertain` gets one 150 ms retry. A valid argument vector with no `--user-data-dir` clears the process. Signed candidates and this fallback compare directory identity by device and inode, so two canonical paths for one directory (symlinks, `/var` aliases, trailing slashes, APFS firmlinks) cannot hide a match. A target whose identity cannot be established, including a non-directory, refuses. Process identity is checked again after that comparison, before a nonmatching directory is cleared. This check depends on the process retaining the profile argument and cannot establish quiescence for arbitrary same-user clients. A pathname change after the final lstat, a provider launch after PID enumeration, and the gap before the registry lock are documented residuals; a same-user process that deliberately races them is out of scope |
| Permission/access/query failure | preserve existing Unix 0700/0600 + ancestry and Windows protected ACL/no-reparse gates, no automatic repair, no unsafe recursive fallback |
| Secrets in args / URL / env / headers | reference-only supported fields; reject arbitrary literal values and ambiguous command args; reviewed adapter allowlist, no regex-only safety claim. Invented secrets in each input must not reach catalog/render/stdout/stderr/errors |
| Reference leakage / keychain reads | identifiers only, no keychain lookup or env-value interpolation, unsupported native reference syntax refuses. Keychain item names are not evidence of auth; no listing credentials |
| Error disclosure | fixed safe code/message, no raw argv/provider/config/OS text; unexpected version probe output discarded, not logged |
| Render tampering / drift / resource exhaustion | pure bounded plans, per-profile namespace, hashes+identity, exact revision, journals and explicit recovery; never overwrite changed bytes. 1 MiB catalog/render, 16 MiB total, bounded counts; overflow no partial commit |
| Shared OAuth / config scopes | no OAuth isolation claim, no MCP server execution. Per-ID names reduce known Codex collision but need native lifecycle proof. Global/project skills and admin config remain independent scopes |

Test IDs and commands are stage04_delete_escape/recovery, stage07_secrets/drift/
recovery and stage08_doctor. Native Linux/macOS/Windows required for native
confinement claims; unavailable handle-relative safety stays refused. Abnormal
exit and same-user interference limits must appear in future shipped docs, not
be hidden by a passing synthetic test. Reviewers independently check actual
implementation and per-file coverage before merge; no review pass claimed here.

Stale GUI intent: require `--expected-revision` on GUI mutation/open requests,
checked under the resolution lock before effects. Name reuse after rename must
fail with conflict; internal post-resolution revalidation alone is insufficient.

MCP command admission checks each path component on add, catalog load and
journal replay. Case-insensitive markers are `sk-` (including `sk-ant-`), `sk_`,
`ghp_`, `gho_`, `ghs_`, `ghu_`, `ghr_`, `github_pat_`, `glpat-`,
`xoxa-`, `xoxb-`, `xoxp-`, `xoxr-`, `xoxs-`, `-----begin`, and the
standalone word `Bearer`. These markers and JWTs are checked at the start
of a component and after any character outside Unicode alphanumerics, including a
backslash in a Unix filename. JWTs start with `eyJ` and have three
dot-separated base64url segments of at least eight characters each.
Fixed-width key shapes are also refused within any path component, including when
embedded in a word. These are uppercase `AKIA` or `ASIA` followed by 16
uppercase letters or digits, and `AIza` followed by 35 base64url characters.
The mixed-case check considers runs of ASCII letters, digits and `+`, split
at all other characters, including hyphens, underscores and dots. It refuses a run of at
least 20 characters that contains both letter cases and a digit. A mixed-case
run of the same length followed by base64 padding (`=`) is also refused.
Standard 8-4-4-4-12 hex GUIDs and lowercase hex and Nix base32 hashes can be used
in command paths. The finite shape list leaves other secret formats possible,
so callers must provide only known non-secret paths.

## Provider executable ancestry (D41)

The macOS executable validator trusts group-write on existing provider executable
ancestor directories owned by root or the current effective user with gid 80
(`admin`) and no other-write bit. This supports the stock Homebrew layout,
including symlinks from `bin` into `Caskroom`. Members of `admin` can already use
`sudo` to become root, which is already a trusted owner. The validator still
rejects group/other write on executable files and extended allow ACEs on
executable files and ancestry. Managed paths and package sources keep their
strict checks.

Stage 3's SHA-256 checked-handle admission pins the exact executable bytes for
every account operation. Admission refuses if a replacement in `Caskroom`
changes those bytes. A plain `run` without admission before qualification rows
exist still trusts `admin` members to the same extent as root.

## Usage (stage 11, D14 and D56)

Scope: [stage 11](../stages/11-usage.md). The user accepted LIVE's ban risk
explicitly and informed (2026-11-17); LOCAL stays the default. Controls below
are requirements with synthetic acceptance, not implementation certification.

| Threat | Required control and discriminating acceptance |
|---|---|
| Credential exposure | Authentication stays within the official client. LarpCC has no token, auth-file or Keychain reader for usage and makes no direct provider HTTP request. Fixed argv, a minimal inherited environment and a profile-home override prevent forwarding credentials from LarpCC. |
| Wrong account or backend | Require LIVE consent and the exact Stage 03 Usage row with G1 evidence for the bound artifact, profile home and native authentication backend. The client uses its own stored login. Its ability to reuse or fall back to another login is the residual risk the qualification must address. Rows remain empty. |
| Hostile or changed usage response | Private stdio, discarded stderr, one bounded foreground request, capped stdout, process-group termination and immediate direct-child reap. Fixed diagnostics cover sign-in, protocol and shape errors. Output exposes only the projected usage fields. |
| Session-log privacy (LOCAL Codex) | confined no-follow reader in the profile's own CODEX_HOME, grammar-checked paths, caps on dirs/files/bytes/lines/time; streaming skip of all non-allowlisted values; `session_meta` yields only `cli_version`. Conversation sentinels in fixtures never appear in output or files |
| Provider names in output | LOCAL keeps the fixed Larp vocabulary. LIVE Claude uses the sanitized model display name where available and a numeric fallback otherwise. Raw identifiers and rejected names are omitted. A grammar-valid display name can identify a model visible to that profile; LIVE stays local. |
| Wrong-bucket or stale data | filter by `limit_id`, map by `window_minutes` not position, per-window observation time for pace (no row-level mixing), per-file version gate, `reset_since_capture` after reset; resumed sessions written by another Codex version than `session_meta` names are a known limitation (shape check still applies) |
| Hook injection: hostile statusLine input | fixed argv and `CLAUDE_CONFIG_DIR` match, 256 KiB/2 s stdin cap, allowlist parse, range checks, no stderr, no echo, exit 0; deep nesting, huge strings, NaN and wrong types tested |
| Overwriting the user's statusLine | capture is opt-in per profile (D29); a key-presence-only check refuses `statusline_exists` on enable and skips injection at launch when the profile or the launch directory's project/local settings (any parent) define a statusLine; an indeterminate check (malformed/unsupported syntax, oversize, unsafe file, IO error, walk cap) refuses `statusline_unverifiable` at enable and launches without injection; never wraps another command; the hook prints nothing. Settings values are never read or output |
| Torn settings commit | `usage.json` changes use a journaled two-phase commit under the registry lock and the pending-journal gate; recovery runs before any revision comparison or read, so LIVE consent/mode is never visible at the wrong revision; kill-between-writes tests |
| Hook tamper: file/settings drift | hook is a root-pinned Larp copy validated by receipt and hash; the `--settings` render is an owned, hash-checked file outside native homes and refuses on drift; no native `settings.json` writes. Managed policy, `disableAllHooks` or untrusted workspaces silently stop capture (shows stale/`not_captured`, never guessed) |
| Capture file forgery by same-user programs | capture is untrusted input to `usage`: no-follow, owner-only, size/field/range checks; a same-user process can still forge plausible numbers. Display is "as reported", never used for automation |
| Provider restrictions | LIVE is off by default and each enable requires explicit acknowledgement. Real-account behavior remains unverified until user-authorized qualification. |

The Stage 03 guard coordinates LarpCC operations. Third-party and same-user
processes remain outside it. All LIVE test clients are synthetic.

## Desktop dispatch

| Threat | Control and remaining exposure |
|---|---|
| Writes to the default Codex home | D34 repeated the exact ChatGPT.app launch after stopping all processes using `~/.codex` and establishing a quiet baseline. The metadata diff for `~/.codex` was empty and `lsof` found no open files there. ChatGPT.app started its own CodexCLI app-server with `CODEX_HOME=<T>/cli`. Profile state went to `<T>/cli` (343 entries) and the Chromium profile at `<T>/desktop`. |
| Shared runtime files | ChatGPT.app extracts Node runtime binaries into `~/.cache/codex-runtimes`, a shared directory outside `CODEX_HOME` isolation. The cache holds only runtime binaries. `profile delete` leaves the shared cache in place. |
| Stale nested signature verdict | Bind validates nested code and resources. On open, the cached verdict is keyed by executable and Info.plist metadata and the code directory hash. Changes limited to nested code or resources can leave the key unchanged and go undetected on a cache hit. |

## Version probe and provider evidence (stage 08)

| Threat | Control and remaining exposure |
|---|---|
| Probe runs replaced bytes | The descriptor pins the exact artifact SHA-256. As stage 3 dispatch does, the last step before process creation re-resolves the stored binding, requires the same resolved path and identity, and re-hashes the current bytes (bounded) against the retained verified handle. Any change refuses with a null version. The /dev/null and pipe descriptors and the held probe-home directory are prepared before that check, and the child enters the home with `fchdir`, so the only path lookup after the check is the exec. The `Command` has no environment builder call; the child gets only the prepared list passed to `execve`. Rust std's unavoidable pre-fork setup (its CLOEXEC error-report pipe and the environment read lock) still runs between the check and fork, as part of the stage 3 accepted residual. The child is then started by exact pathname. Path-reopen/same-user races after checks remain explicit: a same-user process that replaces the path between that final check and exec is outside the guarantee. |
| Probe output, hang or leakage | Clean explicit env with synthetic homes, null stdin, a 4 KiB combined stdout+stderr cap enforced per read before appending, a 5 s deadline, SIGKILL and a reap proved within 2 s, and the exact grammar with exit 0 and empty stderr. Rejections give null plus a fixed diagnostic; output is never returned or logged. A cleanup or reap failure is an operational error. |
| Evidence touches more than the requested executable | Only the requested provider's binding is selected from the revision-checked snapshot. Only that executable is validated and read. No profile home, account data or other binding is opened. |
| Evidence pairs the digest and code hash of different bytes | The macOS code-directory hash API reads by pathname. After that read, evidence re-hashes through the checked path and requires the same identity, size, SHA-256, mtime and ctime as the hashed handle; any change refuses the export. A same-user race that restores identical bytes and timestamps in between remains the stage 3 residual. |

## Remote

These controls apply to [Stage 13 SSH requests](../stages/13-remote-hosts.md).
The user must control and trust the SSH server. An authenticated but
compromised server can fabricate valid metadata or mutate its own state.

| Threat | Required control and discriminating acceptance |
|---|---|
| Malicious or compromised server output | Enforce schema, semantics, command/exit matching, stream caps, deadlines and empty stderr. Replace arbitrary messages with fixed local text. Treat display fields as inert, machine-scoped metadata. Feed forged identifiers, ANSI/control strings, wrong commands and schema-valid misleading paths; none selects a local target, starts a process, or reaches a second host automatically. |
| DEST or remote argument injection | Parse a strict destination grammar, split user/host/port into separate argv, and invoke OpenSSH directly. Use one fixed SSH remote command and a POSIX script with every data word quoted. Verify spaces and apostrophes round trip and shell metacharacters stay data. |
| User-owned SSH config and hooks | Config mode delegates trust, routing and authentication to OpenSSH, including ProxyJump, ProxyCommand, LocalCommand and configured multiplexing. Fixed options neutralize the user's LocalForward, RemoteForward and RequestTTY for Larp calls. Treat the user's SSH config and hooks as trusted local code. Direct mode skips the config and disables connection sharing and forwarding. Both use fixed BatchMode, `-a -x` and no raw user-supplied SSH options. |
| SSH authentication material | Only OpenSSH accesses local agents, identity files and host-key files. Direct mode passes the socket identifier unchanged and permits a validated typed identity path. Larp never opens either, logs identity paths or sends them to the remote shell. |
| App subprocess environment | Only host-routed invocations add the app's SSH_AUTH_SOCK unchanged to the minimal bridge environment. No shell fallback, extra inherited variables or PATH expansion. Verify with captured synthetic child environments. |
| MITM, first contact or changed host key | Direct mode requires StrictHostKeyChecking=yes and prior trust. Config mode uses the user's existing SSH trust policy. Verify direct-mode refusal without changed trust state, and preserve config-mode options without adding a weaker fallback. Never expose raw diagnostics. |
| Data exfiltration via MCP copy or sync | Require an explicit source, target, digest and approval. Validate the actual command, arguments or URL and reference names before transfer and again on the destination. No credential values, keychain lookups, endpoint requests or server execution. Untrusted output never chooses a routing destination. |
| Credential-shaped skill files or filesystem escape | Scope transfers to a catalog-owned Stage 06 package and managed receiver staging. Validate path allowlists and limits before reading or accepting file data, reject credential-shaped names, links and special files, and verify the approved digest before commit. Truncated, oversized and malformed frames leave no committed entry. User approval covers the content of accepted files. No arbitrary-path transfer or Larp binary installation. |
| Stale routing, stale registry or lost receipt | Check host and target revisions independently. Never fall back or retry on conflict. After uncertain mutation outcome, refresh explicitly to reconcile. Mixed sync results preserve confirmed successes and expose unattempted destinations/entries. |
| Remote usage or native launch bypass | Gate forwarded requests on both sides. Refuse LIVE before a client process and closed native operations before SSH; prove zero provider requests and zero native child creation with fakes. |

## Account summary

These controls apply to [Stage 14 account status](../stages/14-account-summary.md).
The email and plan are personal data the user chose to see (D25). LarpCC
never stores them (D26).

| Threat | Required control and discriminating acceptance |
|---|---|
| Email in scrollback, screenshots or shared terminals | User choice under D25. `--no-account` gives a view with no email. The app blurs by default, re-blurs on close/relaunch and offers Hide account emails. The menu bar never shows an email. Shipped docs state that LarpCC cannot clear scrollback or screenshots. |
| Output-shape spoofing by a malicious or swapped binary | Admission pins the exact artifact SHA-256 and identity, rechecked before dispatch. The parser is bound to that exact row. Unknown, duplicate, ambiguous or control-bearing output gives `unknown`, never a guess. Feed forged shapes, extra fields, ANSI and oversized output to an invented row; none produces `signed_in` or leaks into output. A same-user attacker who can replace a qualified binary between checks is outside the guarantee. |
| PII in JSON consumers | Email only in `status.account`, only for `signed_in`, schema-bounded. Strict consumers that lack support fail closed. Scripts and app views that must not see PII use `--no-account`. The app requests account status only on explicit open or refresh, never persists it and drops it on close, refresh or ID mismatch. |
| Persistence or log leakage | No registry field, cache, temp file, log, crash output or telemetry holds email or plan. Display names refuse `@`. Sentinel PII and sentinel credentials from a fake client appear nowhere under the root, temp dirs or other commands' output. |
| Credential or token reads to fill fields | None, ever. Absent fields stay null. No credential file, keychain, session or env lookup. Prove zero opens outside the fake's declared outputs. |
| Status spawn hangs, floods or survives | Null stdin, 16 KiB per-pipe caps, 10 s deadline, reviewed cancel-and-reap before guard release. Overflow and timeout give `unknown`, never partial fields. |
| Stale or crossed result | `--expected-revision` and `--expected-profile-id` checked before dispatch, snapshot recheck after reap (`conflict`, no account data). The app always sends both from its displayed snapshot, checks the returned profile ID and revision, and drops in-flight results on selection change. Remotely, the router rejects a reply whose name, ID or revision differs from what was sent (`remote_output`). |
| Qualification on the user's Mac touching real sign-ins | Throwaway profiles in a temporary root, the user does every sign-in, no access to `~/.claude*`, `~/.codex*` or default app data. Each native operation, including the first status call, is blocked unless the exact build's credential backend, key, precedence and fallback are proven per-home (G0). PII-capable observations run only in the user's unrecorded terminal. Evidence records presence only (`email: present`). |
| Email in transit over SSH | Remote account status only on explicit user action, over the user's own encrypted SSH session to their own machine, with stage 13's fixed argv and transport. LarpCC adds no other transport, never logs the SSH stdout, and drops it after validation. |
| Untrusted or forged remote envelope | Treat the remote as able to fabricate any value. Enforce schema, semantics, the email/plan forms, exact discriminator, requested profile ID and name, empty stderr, 1 MiB caps (`too_large`) and the 16 s child / 33 s bridge deadlines (`remote_timeout`); otherwise `remote_output` with no account data. Display the values as inert text labelled with the host. They never select a target or prove a local sign-in. |
| Metadata request turned into an account request | Under `--remote-request`, unmarked `status` is metadata-only on every receiver release. Account mode needs the receiver-checked `--remote-account` opt-in, checked before any effect; old receivers reject it as unknown. Expected revision and `--expected-profile-id` are checked before the guard and spawn. Remote metadata status carries the ID without the account marker; a receiver that cannot enforce it fails closed (`remote_incompatible`), including a downgraded receiver whose fully validated exit-2 `usage` error (under `parse` or the requested discriminator, empty stderr) is mapped to `remote_incompatible` after stage 13's transport, deadline and cap checks. The expected reply discriminator follows the request mode (`status` or `status.account`). App requests also carry `--expected-host-revision`, checked locally before SSH and never forwarded, so a rebound host alias cannot reach a different machine. Prove zero spawns when the remote version changes between probe and dispatch, and on rename + name reuse. |
| Signing in before a safe sign-out exists | In qualification, login runs only after G0 proves status and login for that provider, plus one sign-out path: G0-proven logout or an approved G0-proven cleanup path. Once login has been dispatched, every outcome (success, failure, non-zero exit, cancellation, timeout or stop) runs in order: confirmed reap and quiescence of the login process tree (a surviving child could rewrite the credential), then the selected path, then confirmed sign-out, and only then deletion. A missing confirmation keeps the throwaway state for recovery and blocks the row. A Keychain item survives deleting the temporary root, so its cleanup path is an approved user-run removal of that exact item. |
| Remote persistence | The remote receiver applies D26 exactly as a local call: request memory only, nothing logged or written. The local side and the app cache nothing and drop the result on route change. Prove with sentinel emails on both fakes. |
| Adopting a real default home (D59) | Detection is `stat` and symlink resolution of the home path, the data root, `$HOME` and their ancestors, plus an `lstat` of `~/.claude.json`. Nothing inside a home, the Keychain, a credential file or a session is opened, read, hashed or listed. Sign-in state is reported as `unknown`. Tests seal synthetic homes at `0o000` with FIFO credential sentinels and check that bytes, mode and mtime stay unchanged. |
| Larp CC mutating an adopted home | External profiles are a separate registry list that delete, recover, migrate, layout moves, cleanup, usage hooks and skills/MCP sync never iterate; name-keyed commands refuse them with `external_profile` before other IO; `forget` drops only the record. Registry v5 makes older builds refuse instead of ignoring the list. |
| Adopting the wrong directory | Identity (device and inode) comparisons refuse a home that is, contains or lies inside the Larp CC data root (both directions), is or contains `$HOME`, is shared by both providers, is set by a relative override, or is owned by another user. The record stores path, device and inode; a changed home is reported `drifted` and a future launch refuses it. |

## Managed installs (stage 25, design)

Scope: [Stage 25](../stages/25-app-first-managed-install.md) §5. Design
controls for review; nothing is implemented. Tests use a local fake HTTPS
server and synthetic artifacts only; agents never download vendor artifacts
on AWS.

| Threat | Required control and discriminating acceptance |
|---|---|
| Compromised or spoofed download host | HTTPS only, system trust store, no HTTP fallback. Hosts and redirect targets come from a fixed per-provider allowlist; any other host refuses `download_failed` before a byte is written. A pinned version must match the SHA-256 compiled into LarpCC, so a compromised host cannot substitute bytes. A vendor-only version is only as strong as the vendor's checksum channel; the app labels it "not reviewed by LarpCC". Fake server tests: wrong host redirect, wrong digest, swapped manifest, TLS failure. |
| Checksum and artifact served from the same place | For vendor-only versions the checksum and the binary can come from the same origin, so an attacker who controls it controls both. Where the vendor offers an independent check (macOS code signature with the vendor's team, a signed manifest, a registry integrity hash), LarpCC requires it as well. Residual risk accepted only for "latest"/explicit unpinned installs, shown as such. |
| Downgrade / rollback | `recommended` only picks from the compiled pin table. `latest` refuses a vendor answer older than the newest version already installed or pinned for that provider unless the user names the exact version. Pins can be marked `revoked` in a later LarpCC; revoked versions refuse install and new binds. An old offline LarpCC cannot learn new revocations (Stage 03 residual). |
| Partial, truncated or oversized download | Stream into a fresh `O_EXCL` file in a 0700 staging folder, hash while writing, require the exact expected size, cap at 512 MiB (the Stage 03 hash limit). A short, long or interrupted body refuses; staging is removed. Nothing outside `installs/staging/` exists until the verified rename. Tests cut the connection at every 10% and at the last byte. |
| Archive tricks | Accept exactly one regular-file entry with the expected name; refuse links, hard links, devices, directories other than the expected prefix, `..`, absolute names, duplicate names and entries over the cap. Extraction writes with `O_EXCL | O_NOFOLLOW` relative to the held staging descriptor. |
| Crash or kill mid-install | Commit is one `rename` of the staging folder followed by a parent `fsync`; the registry bind is a separate later transaction. Kill tests at each step: before rename there is no install; after rename an unbound, verified install is reused; the registry is never half-written. |
| Disk exhaustion | Free-space preflight (2× size + 64 MiB) and `ENOSPC` handling that removes staging and refuses `disk_space`. Keep-two pruning runs only after a successful bind. |
| Install replaced after verification | Install folder and file are 0500, owned by the user, inside the 0700 data root. Binding requires receipt digest = binding digest = fresh hash. Stage 03 re-hashes before every dispatch. A same-user process can still change user-owned files; that is the existing same-user residual. |
| Vendor self-update changing the bytes | Read-only folder, reviewed launch-row environment that disables the vendor auto-updater, and Stage 03 digest check before dispatch. A self-update that succeeds anyway leaves a binary that no longer matches and is refused. |
| Credential or identity leakage over the network | Plain GET with a fixed `User-Agent`; no cookies, auth headers, tokens, account or machine identifiers. LarpCC reads no token for installs. Proxy credentials unsupported. Captured fake-server requests must contain only the allowlisted headers. |
| Network use the user did not ask for | Only `provider install` (without `--from-file`) and `provider releases` touch the network, only on explicit action. Detect, bind, doctor, status, app launch and the menu bar never do. Test: every other command with a fake resolver that fails the test on any lookup. |
| Multi-user machines | Installs live in the invoking user's own data root. No shared or system location, no `sudo`, no setuid, no writes outside the data root. Another user's data root is never read. |
| Uninstall removing the wrong thing | Handle-relative, no-follow removal of the verified install identity only (Stage 04 rules). The bound version refuses. Links or foreign entries inside `installs/` are refused, never followed. Outside sentinels survive in tests. |
| Error text leaks | Fixed codes and messages; no URLs with query strings, response headers, server bodies or OS error text in envelopes, progress lines or Copy Diagnostics. |

## Imports from existing setups (stage 25, D64, design)

Scope: [Stage 25](../stages/25-app-first-managed-install.md) §6. This
partly reverses D1 for a small, named set of files, with consent. All tests
use synthetic homes; agents never read the user's real homes.

| Threat | Required control and discriminating acceptance |
|---|---|
| Reading more of a provider home than needed | Only the fixed files and folders in Stage 25 §6.2 are opened, after consent. No directory listing outside those folders. Credential files, the Keychain, session and history folders, logs, caches and plugin folders are never opened. Tests seal every other entry of the synthetic home at `0o000` with FIFO credential sentinels (any open would hang) and check bytes, mode and mtime stay unchanged. |
| `~/.claude.json` holds account data | That file also holds account and per-project data. LarpCC opens it read-only with a 32 MiB cap, parses it with a streaming reader that keeps only the top-level (user-scope) `mcpServers` object and skips every other key, including account details and `projects`, without storing it, and drops the parsed value as soon as the scan result is built. No other key's value is copied, logged, cached or written. Test: sentinel email, token and project values in every other key appear nowhere in output, files or memory dumps of the result. |
| MCP secrets in env values, headers or args | Only command, arguments and environment/header **names** are kept. Values are read only far enough to classify them (literal vs `${VAR}` reference) and then discarded. Any literal env or header value, or an argument that fails the credential-shape rules, marks the server `needs_setup`; the value is never imported, shown or logged. Test: invented secrets in every position never reach output, catalog, renders, progress or diagnostics. |
| Malicious skill packages | Stage 06 package rules apply unchanged to the copy: no symlinks inside a package, no special or hard-linked files, dot and credential-shaped names refuse, 1,000 files/16 MiB/16 levels. Skills are copied, never linked, never executed. A skill's text is instructions the user's agents will read; the preview shows the source and the user chooses. |
| Symlinked skill installs | A top-level skill entry that is a symlink is followed only if it resolves inside one of the known skill stores in §6.2 and passes the Stage 19 guarded walk; everything inside the package is no-follow. Other links are listed as refused. |
| Silent or repeated imports | Nothing is imported without a preview and an explicit selection. Re-scan is idempotent: same digest is `same`, a changed source is `changed` and needs a new selection; LarpCC never overwrites a catalog entry in place (a changed skill imports under a new name the user confirms). |
| Stale preview vs apply | Apply re-reads each selected entry and requires the scanned digest or definition; a mismatch skips with `drift`. The catalog change uses `--expected-revision`. |
| Adopted homes | Scanning an adopted (Stage 24) home reads it like a default home and only with the same consent. It never writes into it; import copies go to LarpCC's own catalog. The external-profile protections are unchanged. |
