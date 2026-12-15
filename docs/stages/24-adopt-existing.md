# Stage 24 — Adopt existing default homes (D59)

D59 reverses D1 for one narrow case. Larp CC may record the user's existing
Claude Code or Codex default home as an **external profile**. It never
imports, copies, moves or edits that home. Account identity stays behind the
[Stage 14](14-account-summary.md) qualification gate. Adoption and detection
are macOS/Linux only. On Windows, `profile adopt` returns `unsupported`
before any registry read, like `provider detect`.

## Detection (no secrets)

`provider detect` adds `default_homes`, one row per provider:

| Provider | Home | Extra |
| --- | --- | --- |
| Claude | `$CLAUDE_CONFIG_DIR` if set, else `$HOME/.claude` | `config_present`: `$HOME/.claude.json` exists |
| Codex | `$CODEX_HOME` if set, else `$HOME/.codex` | `config_present` is null |

An empty override means unset. `source` is `env` or `default`. A set but
relative override is reported as given, with `present:false` and
`refusal:"relative_env"`.

Detection uses only `stat` and symlink resolution of the home path, its
ancestors, the data root's ancestors and `$HOME`, plus an `lstat` of
`.claude.json`. `present` means a directory exists at the home path.
`owner_matches` compares its owner with the current user and is null when the
home is absent. Detection never opens, reads, hashes or lists anything inside
a home, the Keychain, a credential file or a session. The G0 credential layout
is unproven, so the row reports `account:"unknown"` and makes no "signed in"
guess.

`config_present` reflects only `$HOME/.claude.json`. Claude may keep its
config elsewhere when `CLAUDE_CONFIG_DIR` is set, and presence says nothing
about sign-in.

`refusal` explains why a present home cannot be adopted. The first matching
rule applies:

| `refusal` | Rule (compared by device and inode after resolving symlinks) |
| --- | --- |
| `relative_env` | The override variable is set but is not absolute. |
| `data_root_overlap` | The home is the Larp CC data root, lies inside it, or contains it. A missing root is checked at its deepest existing ancestor. |
| `home_dir` | The home is `$HOME` or contains it. |
| `shared_home` | Both providers' homes are the same directory, or one contains the other. |
| `not_owned` | Another user owns the home. |

Some of these cases never produce a flagged row. When a home is the data root,
contains it, or is `$HOME`, the [Stage 19](19-onboarding-detect.md) scan
refuses as a whole with `forbidden_source`, because its exclusions would cover
the data root or the search paths. `profile adopt` checks these cases itself
and refuses them in any case.

When the data root is a home or lies inside one, every `profile adopt`
refuses with `unsafe_home`, including `--all-detected`. Otherwise the
registry write itself would land in that home.

`adopted` is true only when the record's stored identity matches the current
home. A record whose home has since moved, been replaced or been re-pointed
is reported as `drifted:true`, `adopted:false`, with its `profile`. A future
launch will refuse an identity mismatch in the same way.

## Adoption

`profile adopt claude|codex [--name NAME]` records an external profile.
`profile adopt --all-detected` adopts every present home without a refusal
that is not yet adopted. Default names are `claude-default` and
`codex-default`. There is at most one external profile per provider, because
there is one default home. The record stores `{id,name,provider}` and
`home:{path,dev,ino}` as seen at adoption. It creates no directory.

`profile.adopt` returns `adopted` rows (`home:"external"`) and `skipped`
rows. A skip reason is `not_present`, `already_adopted`, `name_taken` or a
refusal name. An explicit provider returns errors instead of skips:

| Case | Error code |
| --- | --- |
| Home not present | `not_found` |
| Already adopted, or the name is taken | `conflict` |
| Home owned by another user | `not_owned` |
| Any other refusal | `unsafe_home` |

The first adoption writes registry version 5. It runs the same installed-helper
check that guards the v3-to-v4 write. External profiles live in their own
`external_profiles` list. Older Larp CC refuses a v5 registry as
`newer_schema` instead of misreading it. A registry stays at v5 after its
last external profile is forgotten. IDs share the managed sequence, and names
are unique across both lists.

## Protections

The external list is never iterated by managed-profile code. Delete, recover,
migrate, layout moves, cleanup, usage hooks, skills and MCP sync/write only
walk managed profiles, so they cannot reach an external home.

Every name-keyed command except `profile rename` and `profile forget --yes`
refuses an external name with the fixed error `external_profile`. The refusal
happens after the registry read and before any other filesystem access. It
applies to local requests and to `--remote-request` receivers. It covers:

- `profile show/delete/recover/surface/display-name/launch-args/plan-label`;
- `run`, `login`, `logout`, `status` and `app open`;
- `alias add`, `skills enable/disable` and `mcp enable/disable`;
- `usage PROFILE`, `settings usage mode --profile`, `settings usage claude-statusline --profile` and `doctor PROFILE`.

`forget` and `rename` change only the registry record.

The early refusal is a fixed-message guarantee, not the safety boundary. If
the registry cannot be read, the guard does nothing and the command continues.
Every downstream lookup reads only the managed list, so an external name then
fails as `not_found` or with the registry error. Profile deletion also checks
the external list inside its own transaction.

Launch design (not enabled in this build, which keeps launch behind
qualification): an external profile runs the bound binary with no
home-override variable, so the provider resolves its own default home. It
first rechecks the stored identity and refuses a mismatch. Shared skills and
MCP stay OFF for external profiles. A later per-profile opt-in switch may link
only the documented per-entry paths, never whole directories, and stays off by
default.

## Tests

Tests use synthetic `HOME`, `CLAUDE_CONFIG_DIR` and `CODEX_HOME` trees under a
temporary directory. The credential-named sentinels in those homes are FIFOs,
so any blocking open would hang, and the homes are sealed `0o000` while
`larp` runs. The bytes, size, mode and mtime outside the data root must stay
unchanged. The tests cover:

- the env and default branches;
- data-root containment in both directions, and a shared home;
- a home that is `$HOME`, and a relative override;
- receiver routes, and the full refusal set.

The sealing assertions are skipped when running as root, because root ignores
directory permissions. Real user homes are never used.
