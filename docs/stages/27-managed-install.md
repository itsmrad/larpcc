# Stage 27 — LarpCC-managed provider installs

Implements section 2 of the D63 design (app-first setup, stage 25):
`larp cc provider install claude|codex` installs the provider's official CLI
into LarpCC's own data folder, verifies it, then binds it. The CLI is complete
on its own. The app drives the same commands in the background.

This is LarpCC's first network download. Nothing is downloaded without
explicit consent (`--yes`; the app asks first).

## Commands

```
larp cc provider install claude|codex [--version V] [--replace] --yes [--progress] [--json]
larp cc provider install claude|codex --list-versions [--yes] [--json]
larp cc provider uninstall claude|codex (--version V | --all) --yes [--json]
```

- `install` without `--yes` refuses with `confirmation_required` (exit 2). It
  makes no network request and writes nothing.
- `--list-versions` without `--yes` contacts nothing. It lists the qualified
  versions and the managed copies already installed. With `--yes` it also reads
  the vendor's channel pointers.
- `uninstall` removes managed versions. It never removes the bound copy:
  `--version` of the bound copy is `conflict`, and `--all` keeps it and reports
  it as `kept_bound`. It also removes staging folders left by a cancelled install.
- macOS and Linux only. Windows and `--host` routing return `unsupported`.

The JSON shapes are in [cli-v1.md](../contracts/cli-v1.md#managed-provider-installs-stage-27-additive).

## Version policy

1. `--version V` installs exactly V (`1.2.3` or `1.2.3-pre.1`).
2. Otherwise LarpCC uses the newest version that has an approved
   qualification row for this provider, OS and architecture
   (`launch::admission::ROWS`, reviewed row data).
3. If there is no such row, it uses the vendor's newest stable version and
   marks it `qualified:false`, with a `not_qualified` warning. Launch stays
   disabled for it until a row exists.

There is never an automatic update. A new version is installed only when the
user runs `install` again. Older versions are kept until `uninstall` removes
them.

When a qualification row exists for the version, the installed executable must
also match that row's SHA-256 (`checksum_mismatch` otherwise). The reviewed
digest therefore pins the exact bytes that were qualified.

## Official channels

LarpCC downloads each artifact itself over HTTPS. It verifies the SHA-256
against metadata from a separate vendor-controlled source before the file is
ever made executable. It never runs a vendor install script.

### Claude Code: native-installer releases

Sources:

- the setup docs, <https://code.claude.com/docs/en/setup.md> ("Binary
  integrity and code signing");
- the installer the docs point to, <https://claude.ai/install.sh>, which
  redirects to `https://downloads.claude.ai/claude-code-releases/bootstrap.sh`.

LarpCC reads the script's endpoints but never runs it.

| Step | Request |
|---|---|
| Stable pointer | `GET https://downloads.claude.ai/claude-code-releases/stable` (plain-text version; `latest` is also listed) |
| Manifest | `GET …/<version>/manifest.json` → `platforms.<platform>.{binary,checksum,size}` |
| Binary | `GET …/<version>/<platform>/claude` |

Platform keys follow the script: `darwin-arm64`, `darwin-x64`, `linux-arm64`,
`linux-x64`, and the `-musl` variants. A Linux system counts as musl when
`/lib/ld-musl-*` or `/lib/libc.musl-*` exists.

LarpCC checks that the manifest's `version` equals the requested version and
that `binary` is `claude`. The download must match `checksum` (lower-case
SHA-256) and `size` exactly.

The manifest also has a detached OpenPGP signature,
`manifest.json.sig`, signed by key `31DD DE24 DDFA B679 F42D 7BD2 BAA9 29FF 1A7E CACE` from
`https://downloads.claude.ai/keys/claude-code.asc`. The docs say this applies
from 2.1.89 onward. LarpCC does not verify this signature yet, because it has no
OpenPGP verifier. The vendor's own script doesn't verify it either. Follow-up:
pin that fingerprint and verify the signature before trusting the manifest.

### Codex CLI: GitHub releases of openai/codex

Sources:

- the repository README, <https://github.com/openai/codex/blob/main/README.md>,
  which lists the per-platform `codex-<target>.tar.gz` assets;
- <https://github.com/openai/codex/blob/main/docs/install.md>.

| Step | Request |
|---|---|
| Stable pointer | `GET https://api.github.com/repos/openai/codex/releases/latest` → `tag_name` `rust-v<version>` (prereleases are never `latest`) |
| Release metadata | `GET https://api.github.com/repos/openai/codex/releases/tags/rust-v<version>` → `assets[]` with `name`, `size`, `digest` (`sha256:<hex>`) and `browser_download_url` |
| Archive | `GET https://github.com/openai/codex/releases/download/rust-v<version>/codex-<target>.tar.gz`, which redirects to GitHub's release-asset host (`release-assets.githubusercontent.com`) |

Targets are `x86_64|aarch64` with `-apple-darwin` or `-unknown-linux-musl`.
Linux builds are musl only.

LarpCC checks three things:

- the asset's `browser_download_url` is exactly that release path;
- the archive matches the API `digest` and `size`;
- the archive's single member `codex-<target>` is a regular file.

It then extracts that member with the system `tar` and renames it to `codex`.
The `prerelease` flag becomes a `prerelease` warning.

The API `digest` is computed by GitHub and served from `api.github.com`, which
is a different host from the one serving the bytes. The vendor also publishes
`.sigstore` bundles for Linux assets, but LarpCC does not verify them (follow-up).

## Install layout and atomicity

```
<data root>/managed/                       0700
<data root>/managed/<provider>/            0700, .lock (flock, 0600)
<data root>/managed/<provider>/<version>/  0700
    claude | codex                         0755, owned by the user
    install.json                           0600 receipt
```

1. LarpCC takes a per-provider lock. While another install or uninstall holds
   it, the result is `busy`.
2. It sweeps staging folders and temporary metadata files left over by earlier
   runs.
3. It downloads into `.staging-<version>-<pid>/`, verifies the bytes, extracts
   if needed, sets the mode to 0755 and fsyncs the file.
4. It writes the receipt, renames the staging folder to `<version>/` and fsyncs
   the parent.

Any failure removes the staging folder. A cancelled process leaves only a
staging folder, and the next install or uninstall sweeps it.

The receipt records:

- the provider, version and platform;
- the source URL;
- the artifact and executable SHA-256 values;
- the size.

Before a copy is reused, its executable must still hash to the receipt's
digest. Reinstalling a version with a valid copy only binds it; nothing is
downloaded again.

Binding uses the existing validator (`provider bind`). That validator refuses
anything inside the data root, with one exception for exactly
`<root>/managed/<provider>/<version>/<claude|codex>`. The exception is checked
two ways:

- lexically: the provider must match, the version must be valid, and there can
  be no extra components;
- by directory identity: the folder two levels up is `<root>/managed`.

Every other rule still applies: trusted ancestry, regular file, native magic,
not group- or world-writable, not Larp CC itself. An existing different binding
needs `--replace`. Without it the install is kept and the result is `conflict`,
so the user can bind it later without downloading again.

## Network rules

- **Client.** The client is `/usr/bin/curl`. It is part of the OS on macOS and
  of the base system on Linux. LarpCC passes these options:
  - `-q`, so no curlrc is read;
  - `--proto =https --proto-redir =https`, so every hop, redirects included,
    must be HTTPS;
  - `--tlsv1.2` with the system trust store;
  - `--max-redirs 5`;
  - a 20 s connect timeout;
  - an abort below 1 KiB/s for 60 s;
  - a total time of 60 s for metadata and 30 min for artifacts;
  - `--max-filesize` of 1 MiB for metadata and 512 MiB for artifacts. The
    received size is checked again afterwards.
- **No credentials.** The curl environment is cleared except for `HTTPS_PROXY`,
  `ALL_PROXY`, `NO_PROXY` (in either case) and `SSL_CERT_FILE`,
  `SSL_CERT_DIR` and `CURL_CA_BUNDLE`.
  - No token, cookie, netrc or authorization header is ever sent. The GitHub
    API is called anonymously, with a limit of 60 requests per hour.
  - A proxy URL that the user configured with credentials is used only for
    their own proxy.
- **Fixed endpoints.** The only hosts contacted are the following. A URL from
  metadata is accepted only when it equals the expected vendor path.
  - `downloads.claude.ai`;
  - `api.github.com`;
  - `github.com`;
  - GitHub's release-asset redirect host.
- **Errors.**
  - `offline`: DNS, connect or proxy-resolve failures.
  - `network`: TLS, HTTP, timeout, partial download or malformed metadata.
  - `not_found`: a 404, or a version missing from the manifest.
  - `too_large`: over the size cap.
- **Tests.** Tests never contact a vendor. Only builds with the
  `synthetic-launch` feature honour `LARPCC_SYNTHETIC_DOWNLOAD_ORIGIN`, and only
  for a `http://127.0.0.1:` origin. The tests in
  `tests/stage27_managed_install.rs` use a loopback fake server with fixture
  artifacts and checksums.

## App

The app runs the same commands with `--json`. It shows the consent text naming
the hosts, then runs `install --yes --progress --json`.

- **Progress.** The app reads NDJSON events from stderr. Stdout stays one
  envelope:
  - `{"event":"phase","phase":"resolve|metadata|download|verify|extract|install|bind"}`
  - `{"event":"download","received":"<n>","total":"<n>"|null}`
- **Cancel.** Cancel terminates the process.
- **Errors.** Errors map to the codes above.
