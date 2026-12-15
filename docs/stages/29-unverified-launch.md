# Stage 29 — unverified launch (D66, D66b, D67, D68)

Users can sign in, launch, read LIVE usage, type a profile's own terminal
command and (since stage 29b, on macOS) open Claude.app per profile before LarpCC
has qualification rows. All of this sits behind one
persisted opt-in that says isolation for this version is not verified yet.
The user does every sign-in; agents never sign in.

## Commands

```
larp cc settings unverified-launch on --yes [--json]
larp cc settings unverified-launch off [--json]
larp cc shell-setup zsh --print [--json]
larp cc shell-setup zsh --apply --yes [--json]
```

- `settings unverified-launch` changes `unverified_launch` in `registry.json`.
  It is an additive field, false by default, and only written when on. The
  registry stays at version 5 and needs no migration. Older builds refuse a
  registry with the field set (they reject unknown fields), so they cannot
  silently ignore it. `on` without `--yes` gives `usage` (exit 2). The usual
  `--expected-revision` rule applies. `--host` is refused.
- `profile list --json` reports `data.unverified_launch: true` while the opt-in is
  on. The field is absent while it is off, so older remote clients (0.1.1) keep
  their exact shape. While the opt-in is on, a 0.1.1 remote client rejects the
  `profile.list` reply as malformed (its validator allows no extra field);
  update the client, or turn the opt-in off on that host.
- The opt-in is Unix only (macOS and Linux). On Windows every operation stays
  `qualification_pending` until Windows launch is tested.
- With the opt-in on, these existing commands work without a qualification
  row: `run NAME [-- ARGS…]`, `login NAME [--yes]`, `status NAME`,
  `logout NAME [--yes]`, alias commands, LIVE usage (`settings usage live on
  --acknowledge-risk`, `settings usage mode live`, `usage --live`) and
  `status NAME --json` account mode.
- `alias add NAME PROFILE` is unchanged. The app calls it with NAME equal to the
  profile name. An existing command of that name on PATH gives `conflict`
  unless `--shadow` is passed (the app asks first). An alias always runs the CLI
  in that profile, never the desktop app.

## Admission change

Only one thing changes. When no qualification row exists for the operation and
provider, and the snapshot has `unverified_launch` on, admission uses a
built-in unverified plan instead of refusing with `QualificationPending`.
Every other check stays as in stages 2, 3, 5 and 11:

- root and fixed managed metadata, and one strict registry snapshot;
- whole-home-set safety and the selected home's identity;
- binding and executable validation, and the bounded SHA-256 re-hash;
- the selected-home environment conflict (`CLAUDE_CONFIG_DIR` or `CODEX_HOME`);
- the per-ID auth guard for login, status, logout and usage;
- login and logout confirmation (`--yes`, or `yes` typed on a terminal);
- revalidation of the snapshot, executable and guard just before dispatch.

The opt-in is read from the same snapshot that is revalidated. Turning it off
changes the revision, so an admission in flight refuses with `AdmissionChanged`.

A reviewed row, where one exists, still wins and still needs its exact digest.
An unreviewed version under a provider that has rows is `ArtifactInvalid`, not
unverified.

Without a reviewed candidate, the precedence gains one read-only step. This
amends stage 3 step 2. The root is located and `registry.json` is loaded to read
the opt-in, which never creates the root or a lock. Any failure there, or the
opt-in being off, gives `QualificationPending` exactly as before, including for
unknown profiles and missing roots.

### Ambient credentials

If the caller's environment holds a provider credential, every profile would use
that one account, which is what profiles exist to prevent. An unverified plan
therefore removes these variables from the child environment, for run, alias
commands, login, logout and status:

| Provider | Removed variables |
|---|---|
| Claude Code | `ANTHROPIC_API_KEY`, `ANTHROPIC_AUTH_TOKEN`, `CLAUDE_CODE_OAUTH_TOKEN` |
| Codex | `OPENAI_API_KEY`, `CODEX_API_KEY`, `CODEX_ACCESS_TOKEN` |

The list lives in one place (`admission::ambient_credentials`). When any are
removed, stderr shows one notice naming them, never their values:
`Not passing ANTHROPIC_API_KEY to this profile; profiles use their own sign-in.`
JSON mode prints no notice. LIVE usage already passes only stage 11's fixed
environment allowlist, so these variables never reach it either. Reviewed rows
are unchanged. Cloud and gateway routes are deliberately not stripped: Bedrock
and Vertex selection, base URLs and custom headers (for example
`CLAUDE_CODE_USE_BEDROCK`, `ANTHROPIC_BASE_URL`, `ANTHROPIC_CUSTOM_HEADERS`)
still pass through, because they choose an endpoint the user set up on purpose
rather than one shared account.

### Notices

Before each child, stderr shows the stage 3 notices plus
`Isolation for this version is not verified yet (unverified launch is on).`
JSON account status prints no notices; it reports `account.unverified: true`.
JSON gating for native IO (`json_native_io`) is unchanged.

The forwarded arguments in unverified mode are as follows. `run NAME -- ARGS…`
and alias invocations forward every argument unchanged, including non-Unicode
values, `--` and `--json`. The stage 3 zero-forwarded-token rule does not apply
here. Arguments are never logged. `run NAME` without `--` uses the profile's
stored launch arguments, if any. The stage 11 Claude statusLine hook is not
attached to unverified launches.

## Verified native command vectors

| Provider | run | login | status | logout | usage (stage 11) |
|---|---|---|---|---|---|
| Claude Code | `claude [args…]` | `claude auth login` | `claude auth status` | `claude auth logout` | `claude --print --input-format stream-json --output-format stream-json --verbose` |
| Codex | `codex [args…]` | `codex login` | `codex login status` | `codex logout` | `codex app-server` |

Help evidence (2026-12-15) came from the official binaries, run only with `--help`.
They were downloaded into a private 0700 scratch folder, with a throwaway `HOME`,
`CLAUDE_CONFIG_DIR` and `CODEX_HOME`. Nothing was written to the throwaway home.
No login, logout, status or session was run.

- Claude Code 2.1.345, `linux-x64` from `downloads.claude.ai`, with the
  manifest checksum matched.
  - `claude --help` shows `Usage: claude [options] [command] [prompt]`.
  - `claude auth --help` lists `login`, `logout` and `status`.
  - `claude auth login --help` shows the `--claudeai` (default), `--console`,
    `--email` and `--sso` options.
  - `claude auth logout --help` shows only `-h`.
  - `claude auth status --help` shows `--json` (default) and `--text`.
- Codex 0.177.4 (`rust-v0.177.4`, `x86_64-unknown-linux-musl`).
  - `codex --help` shows `Usage: codex [OPTIONS] [PROMPT]`, with the `login`
    and `logout` commands.
  - `codex login --help` shows the `status` subcommand.
  - `codex login status --help` shows "Show login status".
  - `codex logout --help` shows "Remove stored authentication credentials".

The usage vectors are stage 11's existing ones, which admission still enforces
for Usage. The help output does not document the status exit codes. LarpCC maps
exit 0 to `signed_in`, exit 1 to `signed_out`, and anything else (including a
signal or timeout) to `unknown`. Native exit 0 is not proof of a valid remote
grant.

## Sign-in state for the app

`status NAME --json` (`status.account`) uses the stage 14 capture unchanged:

- null stdin;
- 16 KiB caps on each pipe;
- a 10 s deadline;
- the auth guard;
- revalidation after the child is reaped.

The exit code decides the state: 0 is `signed_in`, 1 is `signed_out`, anything
else is `unknown`. `provider_version` stays null and `account.unverified` is
true. With the opt-in off, the state is `not_qualified`, as before.

Email and plan (JSON mode only) come from the official client and pass the stage
14 bounds (email: one `@`, printable ASCII, 64 and 253 byte parts; plan: 1 to 64
printable ASCII bytes, no outer spaces). This overrides stage 14's "invalid
output means `unknown`": here invalid or unexpected output only makes `email`
and `plan` null, and the state still comes from the exit code. LarpCC never opens
a credential or auth file, never reads a keychain, and never prints or logs these
values: human `status` says only `Signed in`.

- **Claude Code:** `claude auth status` prints JSON by default. Only the
  top-level strings `email` and `subscriptionType` are taken, and an explicit
  `loggedIn: false` means `signed_out`. Every other field (organisation, auth
  method and the rest) is dropped unread. Non-JSON output, or JSON with a
  duplicate key at any depth, leaves both null.
  The key names are not confirmed by `--help` (the official binary ships
  compiled code); they are the documented output shape and stay unverified
  until the Mac sign-in check.
- **Codex:** `codex login status` reports only the login method. After a
  signed-in exit, and only with the stage 11 LIVE consent (`settings usage live
  on --acknowledge-risk`: enabled and acknowledged), LarpCC opens one stage 11
  app-server session for the same profile (same admission, guard, 10 s
  deadline, 1 MiB reply cap, null stderr, killed process group).
  `account/read` is sent with `refreshToken: false`. Without that consent both
  stay null and no app-server starts; the app's one-time unlock turns LIVE on
  (D73). A changed admission, a busy profile or a signal fails `status` as
  usual; an unavailable app-server only leaves both null. The `account/read`
  method and its `email`, `planType` and `requiresOpenaiAuth` fields appear in
  the official 0.177.4 binary's strings. Only a `chatgpt` account's `email` and
  `planType` are taken; the plan must be one of stage 11's known Codex plans. An
  API-key account, a null account, an error or a timeout leave both null. No
  session starts for `signed_out` or `unknown`, or in human mode.

## LIVE usage (D68)

Under the opt-in, `settings usage live on --acknowledge-risk` and
`settings usage mode live` are accepted. The Usage operation is admitted through
the unverified plan with stage 11's vectors. Stage 11's other rules all stay:

- the consent flags;
- the per-ID guard;
- the bounded stdio reply;
- the 10 s per-profile and 60 s total budgets.

LIVE rows gain `unverified: bool`. This is macOS and Linux only.

## Shell setup (D67)

`--print` writes the exact block and touches no file:

```
# >>> larpcc >>>
export PATH="<root>/bin:$PATH"
# <<< larpcc <<<
```

Before `--print` or `--apply`, the data folder is checked: its ancestry must pass
the strict anchor check, the folder must exist as a private directory, and
`<root>/bin`, when present, must be a private directory. Otherwise the result is
`unsafe_path` and nothing is printed or written. Preconditions
(`--expected-revision` and the other `--expected-*` options) give `usage`.

`--apply --yes` works on `$ZDOTDIR/.zshrc`, or on `~/.zshrc` when `ZDOTDIR` is
unset or empty. LarpCC uses the `ZDOTDIR` it receives; the app passes the user's
login-shell value through.

- **Missing rc file:** it is created with only the block (mode 0644, no backup).
- **Exact block already present:** the outcome is `unchanged`. A different
  LarpCC block (another data folder) gives `conflict` and is never rewritten.
- **Otherwise:** the file is copied byte for byte to
  `.zshrc.larpcc-backup-<unix seconds>` (0600, created exclusively, fsynced)
  next to the rc path. The block is then appended once, after a newline if
  needed.
- **Refused with `unsafe_path`:**
  - an rc file that is not a regular file owned by the user;
  - an rc file that is group or world writable, or has several links;
  - an rc file larger than 1 MiB;
  - an rc file whose parent directory is not owned by the user or root, or is
    group or world writable;
  - a dangling or unresolvable symlink;
  - a root path that cannot be used in PATH safely (`"`, `\`, `$`, a
    backquote, `:` or a control character; `:` would split PATH).
- **Symlinks:** a symlinked rc file (dotfile managers) is resolved through its
  whole symlink chain. The final target and its folder must pass the same checks,
  and the link is left in place.
- **Changes between checks:** if the file's identity or size changes between
  the checks and the append, the result is `conflict`.
- **Write errors:** a new rc file that cannot be written is removed (only if it
  is still the file this call created). A failed append is truncated back to the
  original length only if the file holds nothing beyond LarpCC's own bytes; if
  someone else appended meanwhile, it is left alone. In every case the backup
  holds the original file; to recover by hand, copy
  `.zshrc.larpcc-backup-<unix seconds>` back over the rc file.

Windows gives `unsupported`. Only zsh is supported for now.

## Desktop (D66b)

Opening ChatGPT.app is unchanged; it is already enabled by D34.
`profile surface NAME desktop on` is a plain registry switch that the app calls
before `app open`.

### Claude.app (stage 29b)

With the opt-in on, `app bind claude /Applications/Claude.app` and
`app open NAME` for a Claude profile use the stage 09 open path unchanged. With
the opt-in off, both stay `qualification_pending`, refused before the auth guard,
validation or any registry write. Turning the opt-in off changes the revision, so
an open in flight refuses with `AdmissionChanged`.

The stock identity was read statically from a notarized install (macOS 27,
arm64; no launch). It is fixed in `desktop::app_identity`:

| Field | Claude.app | ChatGPT.app (stage 09) |
|---|---|---|
| Path | `/Applications/Claude.app` | `/Applications/ChatGPT.app` |
| Executable | `Contents/MacOS/Claude` | `Contents/MacOS/ChatGPT` |
| `CFBundleIdentifier` | `com.anthropic.claudefordesktop` | `com.openai.codex` |
| Team | `Q6L2SF6YDW` | `2DC432GLL2` |
| Reviewed | no (unverified) | yes (D34) |

The requirement has the same shape as ChatGPT's (Developer ID, anchor apple
generic), with the identifier and team above:
`identifier "com.anthropic.claudefordesktop" and anchor apple generic and
certificate 1[field.1.2.840.113635.100.6.2.6] exists and certificate
leaf[field.1.2.840.113635.100.6.1.13] exists and certificate leaf[subject.OU] =
"Q6L2SF6YDW"`. It is used for the static check (strict, all architectures,
nested code) and for the running process. The observed bundle was version
18.35363.2, Electron 45.6.1, arm64 only. Nothing detects Electron by framework
name (ChatGPT.app ships a differently named framework).

Everything else is stage 09 as it stands:

- the cached signature verdict and its exact key, and a full check on bind;
- the retained executable and `Info.plist` identity and stamps, with rechecks
  before and after each step;
- `/usr/bin/open -n -a /Applications/Claude.app --env CLAUDE_CONFIG_DIR=<profile cli dir>
  --args --user-data-dir=<profile desktop dir>`, with every inherited
  `CLAUDE*`, `ANTHROPIC_*`, `CODEX_*` and `OPENAI_*` variable removed;
- the running-code signature, PID and start-time checks before a focus.

One thing differs (D75). The Mac launch check of 18.35363.2 showed that
Claude.app takes no `SingletonLock` on a normal start (only its "Reset app data"
path does), so a second open launched a second copy on the same folder. For
Claude.app only, the running profile instance is found from process arguments.
This amends stage 09's "no process argv is read" rule for Claude.app alone;
ChatGPT.app keeps the `SingletonLock` association.

- LarpCC lists the processes with its own effective uid (`proc_listpids`).
- Only a process whose executable path (`proc_pidpath`) is exactly
  `/Applications/Claude.app/Contents/MacOS/Claude` has its arguments read, with
  `KERN_PROCARGS2` into a buffer bounded by `kern.argmax` (at most 4 MiB). At most
  256 arguments and 32 KiB of argument text are parsed; the environment that
  follows them is never parsed, and the buffer is cleared afterwards. No other
  process's arguments are read.
- A match is exactly one `--user-data-dir=<profile desktop dir>` before any
  `--`. The start time is read before and after the arguments, and the path again
  after them, so a process that changed while being read is refused.
- Exactly one match: the stage 09 running-code signature, PID, start-time and
  PSN checks run, then the instance is focused by PSN.
- No match: launch.
- More than one match, a second `--user-data-dir`, the two-word form, a denied
  or truncated read, or a change while reading: `busy`, "Claude.app for this
  profile is in an unclear state; quit it and try again." A second copy is never
  launched.
- Profile delete uses the same detection for a Claude profile and refuses
  (`busy`) while an instance runs or the state is unclear.

The same check showed that Claude.app honours `--user-data-dir`: the profile
instance's data (cookies, local storage, `config.json`) went to the profile's
desktop folder, and the user's own `~/Library/Application Support/Claude` was
untouched. Logs are not isolated: every instance, including the user's own,
writes to the shared `~/Library/Logs/Claude` (`main.log`, `claude.ai-web.log`,
`mcp.log`, `ssh.log`).

No Claude.app version is tested, so every open prints the stage 09 untested-
version warning and the unverified notice. The `app.open` receipt gains
`unverified: true`. Whether `CLAUDE_CONFIG_DIR` reaches Claude.app is not
verified.

The macOS-only code is not compiled on the Linux builder; the Mac builder
compiles and tests it on aarch64-apple-darwin. Fixture tests cover the identity
table, the path and executable checks, the opt-in gate and the receipts. The
argument matcher, the `KERN_PROCARGS2` parser and their bounds run on every
builder against an invented process table (none, one and two matches; denied,
truncated, malformed and changed-while-read cases; other executables never have
their arguments read). The native process table and the running-code checks run
only in the macOS dispatch code, and the Mac launch check covers them.

Each app has its own signature-cache slot in `registry.json`
(`desktop_signature_cache` for ChatGPT.app, `claude_desktop_signature_cache`
for Claude.app), so opening one never evicts the other's verdict. Like
`unverified_launch`, older builds reject the new field: once
`claude_desktop_signature_cache` exists, they report the registry as `corrupt`.

## Tests

`tests/stage29_unverified.rs` covers the following, using fixture providers
only (the synthetic-launch fake bound for both providers) and a fixture `HOME`.

- **Settings:**
  - the receipt, the read-back (absent while off) and the `--yes` refusal;
  - a stale revision;
  - human output.
- **Opt-in off:** `QualificationPending` for run, login and logout (including
  unknown profiles and missing roots), and `not_qualified` status, with no
  registry change and no auth-locks.
- **Opt-in on:**
  - exact forwarded run arguments;
  - the selected-home variable;
  - the notice exactly once;
  - the env-conflict refusal;
  - ambient credentials removed from run, login and status children, with one
    names-only notice and no value printed.
- **Auth and status vectors:**
  - login and logout vectors for both providers;
  - the non-terminal confirmation refusal (exit 2, no child);
  - status exit 0, 1 and 7 mapped to `signed_in`, `signed_out` and `unknown`;
  - the human status notice;
  - `json_native_io`.
- **Email and plan:** fake clients only. Claude JSON fills email and plan, and
  `loggedIn: false` gives `signed_out`. Codex `account/read` (exact frame,
  `refreshToken: false`) fills them for a `chatgpt` account, only with LIVE on
  and acknowledged; with it off no app-server starts. A duplicate Claude key
  gives nulls. An API-key account,
  hostile values, a null account and a missing reply all give nulls. Human output
  never shows the email, and no app-server starts after a signed-out exit or with
  the opt-in off. The unit test covers the Claude allowlist and bounds.
- **Opt-in toggles:** turning the opt-in off closes again.
- **Aliases:** alias dispatch is closed with the opt-in off, then forwards every
  argument once it is on.
- **LIVE usage:** LIVE consent and mode follow the opt-in, and a LIVE read
  through the unverified plan reports `unverified: true`.
- **Claude.app desktop (29b, `desktop_contract` and registry unit tests):**
  - the identity table and requirement text;
  - the opt-in gate for open and bind, with no registry write while off;
  - the in-flight revision change after the opt-in is turned off;
  - the receipt's `unverified` flag (present only for Claude.app);
  - per-provider signature cache slots;
  - D75 instance detection (`desktop::instances` unit tests): none, one and two
    matches, other executables never read, the two-word and repeated
    `--user-data-dir` forms, denied, truncated, limit and changed-while-read
    cases, and the bounded `KERN_PROCARGS2` parser stopping before the
    environment;
  - replacing the Claude executable or the desktop folder refuses before
    effects;
  - the synthetic launch and focus vector, with `CLAUDE_CONFIG_DIR` and the
    exact `--user-data-dir`.
- **Admission (unit):** turning the opt-in off mid-admission gives
  `AdmissionChanged`; a reviewed row with a digest mismatch stays
  `ArtifactInvalid` with the opt-in on.
- **Shell setup:**
  - `--print`;
  - creating a missing file;
  - backup and append;
  - idempotence (one backup);
  - a different block gives `conflict`;
  - a group-writable file;
  - a symlink into a world-writable directory;
  - a dangling symlink;
  - a followed private symlink;
  - a root containing `:`, a missing root and a root under a world-writable
    folder give `unsafe_path`;
  - preconditions give `usage`.
