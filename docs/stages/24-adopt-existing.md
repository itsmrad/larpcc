# Stage 24 — Adopt existing default homes (D59)

D59 reverses D1 for one narrow case. Larp CC may record the user's existing
Claude Code or Codex default home as an **external profile**. It never
imports, copies, moves or edits that home. Account identity stays behind the
[Stage 14](14-account-summary.md) qualification gate.

## Detection (no secrets)

`provider detect` adds `default_homes`, one row per provider:

| Provider | Home | Extra |
| --- | --- | --- |
| Claude | `$CLAUDE_CONFIG_DIR` (absolute, nonempty), else `$HOME/.claude` | `config_present`: `$HOME/.claude.json` exists |
| Codex | `$CODEX_HOME` (absolute, nonempty), else `$HOME/.codex` | `config_present` is null |

`source` is `env` or `default`. Detection makes one `stat` of the home path
(and of `.claude.json` for Claude). `present` means a directory exists there;
`owner_matches` compares its owner with the current user (null when absent).
It never opens, reads, hashes or lists anything inside a home, the Keychain,
a credential file or a session. The G0 credential layout is unproven, so the
row reports `account:"unknown"` and no "signed in" guess. `adopted` and
`profile` (`{id,name}` or null) come from the registry snapshot.

## Adoption

`profile adopt claude|codex [--name NAME]` records an external profile.
`profile adopt --all-detected` adopts every provider whose default home is
present and not yet adopted. Default names are `claude-default` and
`codex-default`. There is at most one external profile per provider, because
there is one default home. The record holds only `{id,name,provider}` and
means "the provider's own default home". No path is stored, and no directory
is created. `profile.adopt` returns `adopted` rows (`home:"external"`) and
`skipped` rows (`not_present`, `already_adopted`, `name_taken`). An explicit
provider reports these cases as errors instead (`not_found`, `conflict`).

The first adoption writes registry version 5 after the same installed-helper
check that guards the v3-to-v4 write. External profiles live in their own
`external_profiles` list. Older Larp CC refuses a v5 registry as
`newer_schema` instead of misreading it. IDs share the managed sequence.
Names are unique across both lists.

## Protections

The external list is never iterated by managed-profile code. Delete, recover,
migrate, layout moves, cleanup, usage hooks, skills and MCP sync/write only
walk managed profiles, so they cannot reach an external home. Every
name-keyed command except `profile rename` and `profile forget --yes` refuses
an external name with the fixed error `external_profile` after the registry
read and before any other filesystem access. This covers `profile
show/delete/recover/surface/display-name/launch-args/plan-label`, `run`,
`login`, `logout`, `status`, `app open`, `alias add`, `skills enable/disable`,
`mcp enable/disable`, `usage --profile` and `doctor PROFILE`. `forget` and
`rename` only change the registry record.

Launch design (not enabled in this build; launch stays qualification-gated):
an external profile runs the bound binary with no home-override variable, so
the provider resolves its own default home. Shared skills and MCP stay OFF for
external profiles. A later per-profile opt-in switch may link only the
documented per-entry paths, never whole directories, and stays off by default.

## Tests

Synthetic `HOME`, `CLAUDE_CONFIG_DIR` and `CODEX_HOME` trees under a temp
dir. Sentinel credential files in those homes must keep their bytes, mode and
mtime, and their directory listing must be unchanged, after detect, adopt,
delete/recover/migrate attempts, skills sync and MCP sync. Real user homes are
never used.
