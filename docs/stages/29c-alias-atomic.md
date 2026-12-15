# Stage 29c — atomic alias replace, rename and refresh

The app used to edit, rename and repair terminal commands with `alias remove`
and then `alias add`. A quit or failure between the two lost the command, and
every update of the bundled `larp` left each alias `incompatible`. These
commands do the same work as one journaled transaction each.

```text
larp cc alias add NAME PROFILE [--desktop] [--shadow] --replace [--json]
larp cc alias rename OLD NEW [--shadow] [--json]
larp cc alias refresh [--json]
```

## Replacement transaction

All three use one new step of the stage 05 alias journal (`share-journal.json`,
kind `alias`, version 2): `replace`, recording the old alias with its proven
artifacts, the new name, and later the staged artifacts and the after-registry.

1. Under the registry write lock, the precondition, pending recovery and the
   all-profiles-active check run as for `alias add`. The old alias's ownership
   is proven from its committed receipt digest; drift refuses (`alias_invalid`)
   before any effect.
2. The journal is written without staged artifacts. The new launcher and
   receipt are staged at the new name's exclusive pending paths.
3. The journal is rewritten with their identities and hashes and the
   after-registry. From here the transaction rolls forward.
4. The old launcher, then the old receipt, are deleted by proven identity. The
   staged launcher, then the receipt, are published without replacement. The new
   alias's ownership is proven, then the registry commits (one revision).

Recovery follows stage 05:

- Before step 3, nothing was published and the old alias is untouched. Recovery
  rolls back. An unrecorded staging file stays for manual recovery, as for an
  interrupted add.
- After step 3, recovery classifies every path before touching any. Each old
  path must hold the old artifact or nothing, and each new artifact must be in
  exactly one of its pending or final path. In place (same name), the final path
  may already hold the new artifact. Recovery recomputes the after-registry from
  the current one and the staged receipt and requires it to match the journal,
  then finishes the remaining steps. Anything else stays pending.
- Committed: the new alias must be proven and the pending (and, for a rename,
  the old) paths empty; then the journal is removed.

So after any interruption and recovery, the command is either the old alias or
the new one, never neither. Revision-pinned commands refuse pending work
without replaying it, as before.

## Commands

- **`add --replace`:** replaces an existing alias of NAME (any profile and
  surface) or creates it like `add`. The same intact mapping (same profile and
  surface, state `ok`) is `changed:false` with no effect. A `missing` launcher is
  repaired; `drift` refuses. The collision check skips NAME's own final paths and
  `<root>/bin` on PATH, which the transaction proves are the registered alias;
  other PATH entries and the pending paths still refuse. `--shadow` keeps its
  stage 05 meaning.
- **`rename OLD NEW`:** keeps the profile ID and surface. NEW follows `add`'s
  rules: profile-name grammar, `--shadow` for `claude` and `codex`, no registered
  alias and no collision. OLD missing is `not_found`; NEW taken is `conflict`.
- **`refresh`:** re-publishes, one transaction each, every alias that is
  `incompatible` only because the Larp image at its recorded source path
  changed: the launcher and receipt are intact and current-ABI, and the recorded
  source path is the running Larp's. It never re-points an alias to another
  Larp. An alias whose name a command elsewhere on PATH now claims is skipped,
  so a refresh never shadows anything new (names that need `--shadow` skip the
  PATH check, as they did when added). Skipped aliases keep their state. Aliases
  that are `ok`, `missing` or `drift` are left alone. If a later alias fails,
  earlier ones stay refreshed; rerunning is safe. The app runs `refresh` once
  after each update instead of per-alias remove and add.

All three are local only; `--host` gives `unsupported`.

## JSON

`alias.add` keeps the stage 05 mutation shape. `alias.rename` uses the same
shape, with the new name:

```json
{"changed":true,"profile_id":"2","name":"next","warnings":[]}
```

`alias.refresh`:

```json
{"changed":true,"refreshed":["next"],"skipped":[],"warnings":[]}
```

`changed` is true when anything was refreshed. Each refresh is one revision,
and the envelope's `revision` is the final one.

## Tests

- Registry unit tests (`stage29c_*`): replace, no-op, repair of a missing
  launcher, drift refusal, rename conflicts and staging collisions, refresh with
  a PATH collision and with `<root>/bin` on PATH, refresh never re-pointing
  another source, every interrupted phase for in-place and rename (rolled back
  before `prepared`, forward after), an unrecorded stage, and a changed staged
  file stopping the roll-forward.
- `tests/stage29c_aliases.rs` drives the shipped binary: the JSON shapes against
  the frozen examples, `conflict` without `--replace`, the `--shadow` usage
  refusal for rename, a Larp update followed by `refresh`, and human output.
