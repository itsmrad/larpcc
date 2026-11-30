# Stage 08 — machine output, launch injection and doctor

Import is **OUT OF SCOPE**; fresh profiles only. Depends on merged v3 seed and
stages 05–07 render contracts. CORE owns shared CLI/main/launch/provider/registry
integration, fixtures and CI. MAC consumes the schema, never edits shared
registration. [CLI JSON v1](../contracts/cli-v1.md) and its schema freeze the ABI;
seed introduces serializer/framing, this slice completes all command variants.

```text
larp cc doctor [PROFILE] [--detect-versions] [--json]
larp cc status PROFILE --json
larp cc run|login|logout PROFILE [existing options]  # human-only native IO
```

Doctor without detection and JSON status report local metadata, surfaces,
render/alias drift, recorded bindings and empty native rows. Never read native
auth/config/session files, keychain, socket/pid contents or account output.
Unknown detected version is null. JSON success for native run/login/logout is
not offered; exit-2 `json_native_io` precedes effects. App JSON receipt is stage 09.

## Explicit version preparation, separate from account qualification

`doctor --detect-versions` is opt-in and foreground, no background cache refresh.
CORE validates an explicitly bound official artifact using existing trusted path,
owner/ACL/identity, bounded hash and revalidation machinery. It does not scan PATH.
A separate reviewed version-probe descriptor pins provider/OS/artifact digest,
exact `--version` argv, isolated-home requirements, parser and bounds. This is
not an ArtifactRow and cannot admit run/login/logout/native status. An unknown,
incomplete or ambiguous match yields `detected_version:null` and a safe diagnostic.
Reviewed static bundle metadata may provide a desktop version without executing the app.
A recorded version label never substitutes for detected version.

Probe uses a fresh private throwaway home in temporary LARPCC_HOME, fixture name
claude-work or codex-45. Construct a clean explicit environment with synthetic
HOME/USERPROFILE/XDG/APPDATA paths and the selected fresh CLAUDE_CONFIG_DIR or
CODEX_HOME; no ambient auth keys or login state. No native auth/status/login/logout,
model requests, MCP server or app open. Execute an immutable image verified from
the checked handle. Stdin is closed and the probe uses no shell. Capture only
version text, with a combined stdout/stderr limit of 4 KiB and a 5-second timeout. The descriptor
requires exact version grammar and zero exit; no arbitrary output is returned or
logged. Reject unexpected bytes/lines, oversize, errors and timeouts with null
and fixed redacted diagnostic; kill/reap known direct child within 2 seconds.
If cleanup/liveness cannot be proved, fail and report safe recovery requirement.
Use existing synthetic lifecycle primitives rather than a general subprocess API.
No direct provider-network requests by Larp; descriptor proof must exclude native
version-triggered network/auth/global writes. Unknown behavior refuses the probe.
All temporary roots, profile directories and child artifacts removed in finally
on success/failure; cleanup failure is operational failure, never silent pass.
Detected versions are result-local; ordinary read-only doctor does not probe or
implicitly trust cached versions. No provider probe executed in Phase 0.

### Probe execution

The MVP shipped `doctor [PROFILE] [--detect-versions] [--json]` and
`provider evidence PROVIDER [--json]`. `provider detect` uses the same runner
as doctor for candidates already checked through its guarded filesystem walk.

The probe's temporary LARPCC_HOME is `<data root>/probes/<nonce>/`, with one
throwaway `profiles/claude-work` or `profiles/codex-45` holding `home`, `cli`
(the fresh CLAUDE_CONFIG_DIR or CODEX_HOME) and `tmp`. The system temporary
directory fails the trusted-ancestry checks, so it is not used. The registry
ignores `probes/`, which is never a profile or registry entry. A tree left
behind by a crash stays inert, never blocks list, add, delete, migrate or a
later probe, and may be deleted by hand. Probes pin the strictly trusted
physical path to the data root and recheck its attachment before creation,
spawn and cleanup. The shared private `probes/` directory stays in place
so that another invocation can safely acquire and use it. Cleanup verifies
the recorded identities and removes the invocation's directories relative
to their held parents.

On Linux, the probe copies the bounded contents of the checked executable into
an anonymous memfd. It seals the image against writes, truncation, growth and
further seals, then verifies its SHA-256 against the approved digest and checks
the ELF header. The child enters the held probe-home directory via `fchdir` and
executes that sealed descriptor with `execveat(AT_EMPTY_PATH)`. The process
receives `/proc/self/fd` paths to its held home, CLI config and temporary
directories. It refuses to probe if those paths cannot be verified. The resolved
path is used only as `argv[0]`. A kernel or security policy that prevents
creating, sealing or executing the image leaves the version unavailable.
The descriptor review must cover launch from the anonymous image, use of the
descriptor-backed environment paths, dependencies and any access to the
installed executable's path.
[Linux execveat(2)](https://man7.org/linux/man-pages/man2/execveat.2.html)

The fork-based runner compiles only on Linux. Issue #54 found intermittent
SIGKILL when a macOS probe fork overlapped another thread's Security.framework
call. macOS refuses a probe before workspace creation or fork, even with a
matching descriptor. Its pathname execution API cannot provide the same
checked-byte guarantee. Other platforms also refuse without spawning.
[Apple XNU syscall table](https://github.com/apple-oss-distributions/xnu/blob/main/bsd/kern/syscalls.master)

`provider evidence` selects only the requested binding from the
revision-checked snapshot, then validates and reads only that executable. On
macOS, the code-directory hash comes from a pathname API. Evidence therefore
re-hashes afterwards and requires the same identity, size, SHA-256, mtime and
ctime as the hashed handle, or it refuses the export.

Evidence export works on every platform. `owner_uid` and `mode` are null on
Windows.

### Pinned version evidence (2026-11-24)

The G0 record (`evidence/g0-2026-11-24.md` in the orchestration checkout)
records successful stdout banners and the full hashes of these macOS arm64
Homebrew cask binaries:

| Artifact | SHA-256 | Recorded stdout |
| --- | --- | --- |
| Claude Code 2.1.311 | `85d8c08707fcfd1e78ffa0204eefbc6ec9e4fe22f375fb2767ef85d957ed3161` | `2.1.311 (Claude Code)` |
| Codex CLI 0.171.0 | `fc8d77cf7585aded2b9bc487dad29c4ee2f066123e4e76dd3b17653a8322ce42` | `codex-cli 0.171.0` |

Both exited zero. The original capture is unavailable. The G0 summary lacks
exact stdout byte framing and stderr, a successful checked `provider evidence`
record, a byte-level link to an official release, and proof that the exact
version invocation avoids network, auth and global writes. Both observed
Caskroom paths had group-writable ancestors and were ineligible to bind.
Codex also created state inside its disposable CLI home. Both version
descriptors stay closed pending complete evidence and a supported
checked-byte executor for those artifacts.

## Launch injection

Native ROWS remains empty in this delivery, all four ordinary operations retain
early closure before managed IO. No CLI option/environment unlock. Synthetic-only
invented rows exercise same checked snapshot/admission and plan machinery for
`cli` surface paths, skills and deterministic render injection. Amendment of a
future native row needs reviewed exact flags/reference support and new SHA-linked
native qualification, including existing project/admin config, no-daemon/backend,
auth/permission/guard rules and abnormal child limitations. Neither MCP config
files nor alias dispatch loosens policy. No blanket CLI flag allowlist.

Implement/execute native `cargo test --workspace --locked stage08_`:
`stage08_json` all example command variants, parser/help/version, ordering/u64,
1 MiB overflow/exit/stdout/stderr/framing and no raw input echo;
`stage08_doctor` fixture version=1.2.3 detected, no probe without flag, unknown
artifact=null, malformed/oversize/nonzero/timeout output redacted, clean env and
finally cleanup; `stage08_injection` invented rows exact argv/cli homes and
changed render/refs refusal; `stage08_closed` ordinary debug/release/all-features
operations closed and JSON native IO has zero child/root effects. Retain all
stage-3 A01–A08 tests. Zero matches fails. Temporary fixtures only; clean all homes.

The global `--expected-revision REV` precondition follows CLI JSON v1: atomic
comparison before name resolution/effects, mismatch exit-1 `conflict`; preserve
early closed-operation gates. Fixture coverage includes stale GUI revision after
rename/name reuse, matrix toggles, and non-null profile mutation/recovery IDs.
