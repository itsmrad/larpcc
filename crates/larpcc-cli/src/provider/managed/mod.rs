//! Stage 27: LarpCC-managed provider installs. Downloads the vendor's official CLI
//! into `<data root>/managed/<provider>/<version>/`, verifies it against the
//! vendor's published digest before it is ever executable, then binds it.
mod channel;
mod fetch;

use crate::registry::{BindOutcome, Error, Provider, Registry};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    fmt,
    fs::{self, File},
    io::{Read, Write},
    path::{Path, PathBuf},
};

pub(crate) const SUPPORTED: bool = cfg!(any(target_os = "linux", target_os = "macos"));
pub(crate) const UNSUPPORTED_MESSAGE: &str = "Managed installs are supported on macOS and Linux.";
const RECEIPT: &str = "install.json";
const STAGING: &str = ".staging-";

#[derive(Debug)]
pub enum InstallError {
    Consent,
    InvalidVersion,
    Platform,
    NotPublished,
    Offline {
        host: String,
    },
    Network {
        host: String,
        reason: &'static str,
    },
    TooLarge,
    ChecksumMismatch,
    QualifiedMismatch,
    BadMetadata,
    Busy,
    BoundVersion {
        version: String,
    },
    NotInstalled,
    Tool(&'static str),
    Io(&'static str),
    /// The release publishes no digest, so its bytes cannot be verified.
    NoDigest,
    /// The verified release yielded no regular executable file: for an archive, no
    /// regular member under the expected name.
    BadArchive,
    /// SIGINT, SIGTERM or SIGHUP arrived; the process re-raises it after cleanup.
    Cancelled,
}

impl fmt::Display for InstallError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Consent => f.write_str("installing downloads the provider's official CLI and requires --yes"),
            Self::InvalidVersion => f.write_str("version must look like 1.2.3 or 1.2.3-beta.1"),
            Self::Platform => f.write_str("the vendor publishes no build for this platform"),
            Self::NotPublished => f.write_str("that version is not published for this platform"),
            Self::Offline { host } => write!(f, "could not reach {host}; check the internet connection or proxy settings"),
            Self::Network { host, reason } => write!(f, "download from {host} failed: {reason}"),
            Self::TooLarge => f.write_str("the download exceeds the size limit"),
            Self::ChecksumMismatch => f.write_str("the download does not match the vendor's published SHA-256; nothing was installed"),
            Self::QualifiedMismatch => f.write_str("the download does not match the reviewed qualification digest; nothing was installed"),
            Self::BadMetadata => f.write_str("the vendor's release metadata was not in the expected format"),
            Self::Busy => f.write_str("another install or uninstall of this provider is running"),
            Self::BoundVersion { version } => write!(f, "managed version {version} is the current binding"),
            Self::NotInstalled => f.write_str("that managed version is not installed"),
            Self::Tool(tool) => write!(f, "the system {tool} tool is unavailable"),
            Self::Io(action) => write!(f, "could not {action} in the managed install folder"),
            Self::NoDigest => f.write_str("this release publishes no SHA-256 digest, so LarpCC cannot verify it"),
            Self::BadArchive => f.write_str("the release did not yield a regular executable file; nothing was installed"),
            // Cancel is checked only before the bind, so the binding never changed. A copy
            // already moved into place stays installed and is reused by the next install.
            Self::Cancelled => f.write_str("the operation was cancelled before the binding changed"),
        }
    }
}

impl InstallError {
    /// (wire code, fixed message, exit code)
    pub(crate) fn wire(&self) -> (&'static str, &'static str, u8) {
        match self {
            Self::Consent => (
                "confirmation_required",
                "Managed installs download from the vendor and require --yes.",
                2,
            ),
            Self::InvalidVersion => ("usage", "Version must look like 1.2.3 or 1.2.3-beta.1.", 2),
            Self::Platform => (
                "unsupported",
                "The vendor publishes no build for this platform.",
                2,
            ),
            Self::NotPublished | Self::NotInstalled => {
                ("not_found", "That version was not found.", 1)
            }
            Self::Offline { .. } => (
                "offline",
                "The vendor's download server could not be reached.",
                1,
            ),
            Self::Network { .. } | Self::BadMetadata => {
                ("network", "The download could not be completed.", 1)
            }
            Self::TooLarge => ("too_large", "The download exceeds the size limit.", 1),
            Self::ChecksumMismatch | Self::QualifiedMismatch => (
                "checksum_mismatch",
                "The download did not match its published checksum; nothing was installed.",
                1,
            ),
            Self::Busy => ("busy", "Another install of this provider is running.", 1),
            Self::BoundVersion { .. } => (
                "conflict",
                "That managed version is the current binding.",
                1,
            ),
            Self::Tool(_) => ("unsupported", "A required system tool is unavailable.", 2),
            Self::Io(_) | Self::Cancelled => {
                ("io", "Local filesystem I/O could not be completed.", 1)
            }
            Self::NoDigest => (
                "unsupported",
                "This release publishes no checksum LarpCC can verify.",
                1,
            ),
            Self::BadArchive => (
                "unsupported",
                "The release has no usable executable; nothing was installed.",
                1,
            ),
        }
    }
    pub(crate) fn hint(&self) -> Option<String> {
        Some(match self {
            Self::Consent => "rerun with --yes to allow this one download".into(),
            Self::BoundVersion { .. } => {
                "bind another executable first, or keep this version".into()
            }
            Self::Offline { .. } => "LarpCC honours HTTPS_PROXY, ALL_PROXY and NO_PROXY".into(),
            Self::NotPublished => "list published versions with --list-versions --yes".into(),
            Self::NoDigest => {
                "install a newer version; older releases predate published SHA-256 digests".into()
            }
            _ => return None,
        })
    }
}

fn install_err(e: InstallError) -> Error {
    Error::Install(e)
}

/// Runs `f` with SIGINT/SIGTERM/SIGHUP caught. A cancelled run has already removed
/// its staging folder and killed its helper; the process then dies by the signal.
fn cancellable<T>(f: impl FnOnce() -> Result<T, Error>) -> Result<T, Error> {
    let guard = crate::remote::cancel::Guard::install()
        .map_err(|_| install_err(InstallError::Io("install signal handlers")))?;
    let result = f();
    drop(guard);
    if matches!(result, Err(Error::Install(InstallError::Cancelled))) {
        reraise();
    }
    result
}

fn reraise() -> ! {
    #[cfg(unix)]
    {
        let signal = crate::remote::cancel::last_signal().unwrap_or(libc::SIGTERM);
        // SAFETY: restores the default disposition, then delivers the signal to this process.
        unsafe {
            libc::signal(signal, libc::SIG_DFL);
            libc::raise(signal);
        }
        std::process::exit(128 + signal);
    }
    #[cfg(not(unix))]
    std::process::exit(130);
}

fn check_cancel() -> Result<(), Error> {
    if fetch::cancelled() {
        return Err(install_err(InstallError::Cancelled));
    }
    Ok(())
}

pub(crate) fn exe_name(provider: Provider) -> &'static str {
    match provider {
        Provider::Claude => "claude",
        Provider::Codex => "codex",
    }
}

/// True when `path` is lexically `<root>/managed/<provider>/<version>/<exe>`.
pub(crate) fn is_managed_path(provider: Provider, path: &Path, root: &Path) -> bool {
    let Ok(rest) = path.strip_prefix(root.join("managed")) else {
        return false;
    };
    let parts: Vec<_> = rest.iter().filter_map(|c| c.to_str()).collect();
    parts.len() == 3
        && rest.iter().count() == 3
        && parts[0] == provider.as_str()
        && channel::valid_version(parts[1])
        && parts[2] == exe_name(provider)
}

fn sha256_file(path: &Path) -> Result<([u8; 32], u64), InstallError> {
    let mut file = File::open(path).map_err(|_| InstallError::Io("read the download"))?;
    let mut hasher = Sha256::new();
    let mut buffer = vec![0; 1 << 16];
    let mut total = 0u64;
    loop {
        let n = file
            .read(&mut buffer)
            .map_err(|_| InstallError::Io("read the download"))?;
        if n == 0 {
            break;
        }
        total += n as u64;
        hasher.update(&buffer[..n]);
    }
    Ok((hasher.finalize().into(), total))
}

/// Progress reporting on stderr. Stdout always stays one JSON envelope.
pub(crate) struct Progress {
    pub json: bool,
    pub enabled: bool,
}
impl Progress {
    fn phase(&self, phase: &str) {
        if self.enabled {
            let line = if self.json {
                json!({"event":"phase","phase":phase}).to_string()
            } else {
                format!("{phase}…")
            };
            let _ = writeln!(std::io::stderr().lock(), "{line}");
        }
    }
    fn download(&self, received: u64, total: Option<u64>) {
        if self.enabled && self.json {
            let line = json!({"event":"download","received":received.to_string(),"total":total.map(|t| t.to_string())});
            let _ = writeln!(std::io::stderr().lock(), "{line}");
        }
    }
}

/// (version, SHA-256) of every reviewed row for this provider, OS and architecture.
fn qualified_rows(provider: Provider) -> Vec<(String, [u8; 32])> {
    #[allow(unused_mut, reason = "synthetic builds add test rows")]
    let mut rows: Vec<(String, [u8; 32])> = crate::launch::admission::ROWS
        .iter()
        .filter(|row| {
            row.provider == provider
                && row.os == std::env::consts::OS
                && row.arch == std::env::consts::ARCH
                && channel::valid_version(row.release)
        })
        .map(|row| (row.release.to_owned(), row.sha256))
        .collect();
    // Test builds only: `provider:version:sha256hex`, so the pin can be exercised.
    #[cfg(feature = "synthetic-launch")]
    if let Ok(value) = std::env::var("LARPCC_SYNTHETIC_QUALIFIED") {
        let parts: Vec<&str> = value.split(':').collect();
        if let [p, v, h] = parts[..]
            && p == provider.as_str()
            && channel::valid_version(v)
            && let Some(sha) = channel::hex32(h)
        {
            rows.push((v.to_owned(), sha));
        }
    }
    rows
}

fn qualified_sha(provider: Provider, version: &str) -> Option<[u8; 32]> {
    qualified_rows(provider)
        .into_iter()
        .find(|(v, _)| v == version)
        .map(|(_, sha)| sha)
}

fn qualified_versions(provider: Provider) -> Vec<String> {
    let mut out: Vec<String> = qualified_rows(provider)
        .into_iter()
        .map(|(v, _)| v)
        .collect();
    out.sort_by_key(|v| std::cmp::Reverse(channel::version_key(v)));
    out.dedup();
    out
}

/// `<root>/managed/<provider>`, created 0700 and verified.
fn provider_dir(root: &Path, provider: Provider) -> Result<PathBuf, Error> {
    let managed = root.join("managed");
    let dir = managed.join(provider.as_str());
    for path in [&managed, &dir] {
        if crate::platform::inspect(path, crate::platform::ObjectKind::Directory)?.is_none() {
            match crate::platform::create_directory(path) {
                Ok(_) => (),
                Err(Error::Io { source, .. })
                    if source.kind() == std::io::ErrorKind::AlreadyExists =>
                {
                    crate::platform::inspect(path, crate::platform::ObjectKind::Directory)?
                        .ok_or_else(|| install_err(InstallError::Io("create a folder")))?;
                }
                Err(e) => return Err(e),
            }
        }
    }
    Ok(dir)
}

#[cfg(unix)]
struct Lock(#[allow(dead_code, reason = "held for its lifetime")] File);
#[cfg(unix)]
fn lock(dir: &Path) -> Result<Lock, Error> {
    use std::os::{fd::AsRawFd, unix::fs::OpenOptionsExt};
    let file = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
        .open(dir.join(".lock"))
        .map_err(|_| install_err(InstallError::Io("open the install lock")))?;
    // SAFETY: a valid open descriptor; flock has no memory preconditions.
    if unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0 {
        return Err(install_err(InstallError::Busy));
    }
    Ok(Lock(file))
}
#[cfg(not(unix))]
struct Lock;
#[cfg(not(unix))]
fn lock(_dir: &Path) -> Result<Lock, Error> {
    Err(Error::Unsupported)
}

/// Removes staging folders left by an interrupted or cancelled install. Caller holds the lock.
fn sweep(dir: &Path) {
    for entry in fs::read_dir(dir).into_iter().flatten().flatten() {
        if entry
            .file_name()
            .to_str()
            .is_some_and(|n| n.starts_with(STAGING) || n.starts_with("metadata-"))
        {
            let path = entry.path();
            let _ = if entry.file_type().is_ok_and(|t| t.is_dir()) {
                fs::remove_dir_all(&path)
            } else {
                fs::remove_file(&path)
            };
        }
    }
}

struct Installed {
    version: String,
    path: PathBuf,
    sha256: [u8; 32],
    size: u64,
    source_url: String,
    prerelease: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Check {
    /// Re-hash the executable: required before it is reused or bound.
    Full,
    /// Compare size and modification time with the receipt: enough for listing.
    Quick,
}

fn mtime_ns(meta: &fs::Metadata) -> Option<String> {
    meta.modified()
        .ok()?
        .duration_since(std::time::UNIX_EPOCH)
        .ok()
        .map(|d| d.as_nanos().to_string())
}

/// A managed version whose executable still matches its receipt.
fn installed(dir: &Path, provider: Provider, version: &str, check: Check) -> Option<Installed> {
    let slot = dir.join(version);
    let receipt: Value = serde_json::from_slice(&fs::read(slot.join(RECEIPT)).ok()?).ok()?;
    let path = slot.join(exe_name(provider));
    let meta = fs::symlink_metadata(&path).ok()?;
    if !meta.is_file() || receipt["provider"] != provider.as_str() || receipt["version"] != version
    {
        return None;
    }
    let recorded = receipt["executable_sha256"]
        .as_str()
        .and_then(channel::hex32)?;
    let quick = check == Check::Quick
        && receipt["size"] == meta.len().to_string().as_str()
        && receipt["mtime_ns"]
            .as_str()
            .is_some_and(|m| Some(m.to_owned()) == mtime_ns(&meta));
    let (sha, size) = if quick {
        (recorded, meta.len())
    } else {
        sha256_file(&path).ok()?
    };
    (sha == recorded).then(|| Installed {
        version: version.into(),
        path,
        sha256: sha,
        size,
        source_url: receipt["source_url"].as_str().unwrap_or_default().into(),
        prerelease: receipt["prerelease"] == true,
    })
}

fn installed_versions(dir: &Path, provider: Provider) -> Vec<Installed> {
    let mut out: Vec<Installed> = fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| e.file_name().to_str().map(str::to_owned))
        .filter(|n| channel::valid_version(n))
        .filter_map(|v| installed(dir, provider, &v, Check::Quick))
        .collect();
    out.sort_by_key(|i| std::cmp::Reverse(channel::version_key(&i.version)));
    out
}

pub(crate) struct InstallArgs {
    pub provider: Provider,
    pub version: Option<String>,
    pub replace: bool,
    pub yes: bool,
}

pub(crate) struct Outcome {
    provider: Provider,
    version: String,
    qualified: bool,
    platform: String,
    path: PathBuf,
    sha256: [u8; 32],
    size: u64,
    source_url: String,
    already_installed: bool,
    binding: BindOutcome,
    prerelease: bool,
}

fn platform_for(provider: Provider) -> Result<String, Error> {
    channel::platform(provider).ok_or(install_err(InstallError::Platform))
}

pub(crate) fn install(
    registry: &Registry,
    args: InstallArgs,
    progress: &Progress,
) -> Result<Outcome, Error> {
    let provider = args.provider;
    if let Some(v) = &args.version
        && !channel::valid_version(v)
    {
        return Err(install_err(InstallError::InvalidVersion));
    }
    let platform = platform_for(provider)?;
    if !args.yes {
        return Err(install_err(InstallError::Consent));
    }
    cancellable(|| install_inner(registry, args, platform, progress))
}

/// Runs with the cancel guard held. Cancel is honoured only up to the bind: once the
/// bind starts it completes, and the run reports its result as usual.
fn install_inner(
    registry: &Registry,
    args: InstallArgs,
    platform: String,
    progress: &Progress,
) -> Result<Outcome, Error> {
    let provider = args.provider;
    registry.prepare_root()?;
    let root = registry.root().to_path_buf();
    let dir = provider_dir(&root, provider)?;
    let _lock = lock(&dir)?;
    sweep(&dir);
    progress.phase("resolve");
    let version = match args.version {
        Some(v) => v,
        None => match qualified_versions(provider).into_iter().next() {
            Some(v) => v,
            None => channel::channels(provider, false)
                .map_err(install_err)?
                .into_iter()
                .find(|(c, _)| *c == "stable")
                .map(|(_, v)| v)
                .ok_or(install_err(InstallError::BadMetadata))?,
        },
    };
    let pinned = qualified_sha(provider, &version);
    // Refuse a conflicting binding before anything is downloaded.
    let target = dir.join(&version).join(exe_name(provider));
    if !args.replace
        && let Some(old) = registry.binding_path(provider)?
        && old != target
    {
        return Err(Error::AlreadyBound { provider, old });
    }
    let (done, already) = match installed(&dir, provider, &version, Check::Full)
        .filter(|i| pinned.is_none_or(|p| p == i.sha256))
    {
        Some(existing) => (existing, true),
        None => {
            check_cancel()?;
            progress.phase("metadata");
            let release = channel::release(provider, &version, &platform).map_err(install_err)?;
            (
                stage(&dir, provider, &platform, release, pinned, progress)?,
                false,
            )
        }
    };
    let prerelease = done.prerelease;
    check_cancel()?;
    progress.phase("bind");
    let binding = registry.bind(provider, done.path.clone(), args.replace)?;
    Ok(Outcome {
        provider,
        qualified: pinned.is_some(),
        version: done.version,
        platform,
        path: done.path,
        sha256: done.sha256,
        size: done.size,
        source_url: done.source_url,
        already_installed: already,
        binding,
        prerelease,
    })
}

/// Downloads, verifies and atomically moves one release into its version folder.
fn stage(
    dir: &Path,
    provider: Provider,
    platform: &str,
    release: channel::Release,
    pinned: Option<[u8; 32]>,
    progress: &Progress,
) -> Result<Installed, Error> {
    if release.size.is_some_and(|s| s > fetch::artifact_cap()) {
        return Err(install_err(InstallError::TooLarge));
    }
    let staging = dir.join(format!(
        "{STAGING}{}-{}",
        release.version,
        std::process::id()
    ));
    crate::platform::create_directory(&staging)?;
    let result = (|| {
        progress.phase("download");
        let download = staging.join("download.part");
        let received = fetch::download(&release.url, &download, &fetch::artifact(), |n| {
            progress.download(n, release.size)
        })
        .map_err(install_err)?;
        progress.phase("verify");
        let (sha, size) = sha256_file(&download).map_err(install_err)?;
        if sha != release.sha256 || size != received || release.size.is_some_and(|s| s != size) {
            return Err(install_err(InstallError::ChecksumMismatch));
        }
        check_cancel()?;
        let exe = staging.join(exe_name(provider));
        match &release.archive {
            channel::Archive::Raw => fs::rename(&download, &exe)
                .map_err(|_| install_err(InstallError::Io("move the download")))?,
            channel::Archive::TarGz { member } => {
                progress.phase("extract");
                extract(&download, member, &exe)?;
            }
        }
        let meta = fs::symlink_metadata(&exe)
            .map_err(|_| install_err(InstallError::Io("inspect the executable")))?;
        if !meta.is_file() {
            return Err(install_err(InstallError::BadArchive));
        }
        if meta.len() > fetch::artifact_cap() {
            return Err(install_err(InstallError::TooLarge));
        }
        let (exe_sha, exe_size) = sha256_file(&exe).map_err(install_err)?;
        if pinned.is_some_and(|p| p != exe_sha) {
            return Err(install_err(InstallError::QualifiedMismatch));
        }
        progress.phase("install");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&exe, fs::Permissions::from_mode(0o755))
                .map_err(|_| install_err(InstallError::Io("set permissions")))?;
        }
        File::open(&exe)
            .and_then(|f| f.sync_all())
            .map_err(|_| install_err(InstallError::Io("sync the executable")))?;
        let modified = fs::metadata(&exe)
            .ok()
            .as_ref()
            .and_then(mtime_ns)
            .ok_or_else(|| install_err(InstallError::Io("inspect the executable")))?;
        let receipt = json!({
            "schema": 1,
            "provider": provider,
            "version": release.version,
            "platform": platform,
            "source_url": release.url,
            "artifact_sha256": crate::provider::evidence::hex(&release.sha256),
            "executable_sha256": crate::provider::evidence::hex(&exe_sha),
            "size": exe_size.to_string(),
            "mtime_ns": modified,
            "prerelease": release.prerelease,
        });
        let receipt_path = staging.join(RECEIPT);
        let mut file = crate::platform::create_file(&receipt_path)?.file;
        file.write_all(receipt.to_string().as_bytes())
            .and_then(|()| file.sync_all())
            .map_err(|_| install_err(InstallError::Io("write the receipt")))?;
        check_cancel()?;
        let target = dir.join(&release.version);
        // An earlier copy that no longer matches its receipt is moved aside first, so a
        // failure at any point leaves either the old or the new folder in place.
        let aside = dir.join(format!(
            "{STAGING}old-{}-{}",
            release.version,
            std::process::id()
        ));
        let damaged = fs::symlink_metadata(&target).is_ok();
        if damaged {
            fs::rename(&target, &aside)
                .map_err(|_| install_err(InstallError::Io("replace a damaged copy")))?;
        }
        if fs::rename(&staging, &target).is_err() {
            if damaged {
                let _ = fs::rename(&aside, &target);
            }
            return Err(install_err(InstallError::Io("move the install into place")));
        }
        let _ = File::open(dir).and_then(|d| d.sync_all());
        if damaged {
            let _ = fs::remove_dir_all(&aside);
        }
        Ok(Installed {
            version: release.version.clone(),
            path: target.join(exe_name(provider)),
            sha256: exe_sha,
            size: exe_size,
            source_url: release.url.clone(),
            prerelease: release.prerelease,
        })
    })();
    if result.is_err() {
        let _ = fs::remove_dir_all(&staging);
    }
    result
}

/// Extracts one named member with the system tar, after the archive was verified.
/// tar writes the member's bytes to a pipe (`-O`) and LarpCC writes them into a file
/// it created itself, so a symlink or hardlink member can never place anything; it
/// yields no bytes and is refused. The size cap and cancel apply while streaming.
fn extract(archive: &Path, member: &str, exe: &Path) -> Result<(), Error> {
    let tar = ["/usr/bin/tar", "/bin/tar"]
        .into_iter()
        .find(|p| Path::new(p).is_file())
        .ok_or(install_err(InstallError::Tool("tar")))?;
    // Created before tar starts, so a failure here leaves no helper running.
    let mut file = crate::platform::create_file(exe)?.file;
    let mut command = std::process::Command::new(tar);
    command
        .env_clear()
        .args(["-x", "-z", "-O", "-f"])
        .arg(archive)
        .arg("--")
        .arg(member)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null());
    fetch::isolate(&mut command);
    let mut child = command
        .spawn()
        .map_err(|_| install_err(InstallError::Tool("tar")))?;
    let streamed = (|| {
        let mut stdout = child
            .stdout
            .take()
            .ok_or(InstallError::Io("extract the executable"))?;
        let cap = fetch::artifact_cap();
        let mut buffer = vec![0; 1 << 16];
        let mut written = 0u64;
        loop {
            if fetch::cancelled() {
                return Err(InstallError::Cancelled);
            }
            let n = match stdout.read(&mut buffer) {
                Ok(0) => return Ok(written),
                Ok(n) => n,
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(_) => return Err(InstallError::Io("extract the executable")),
            };
            written += n as u64;
            if written > cap {
                return Err(InstallError::TooLarge);
            }
            file.write_all(&buffer[..n])
                .map_err(|_| InstallError::Io("extract the executable"))?;
        }
    })();
    let written = match streamed {
        Ok(n) => n,
        Err(e) => {
            fetch::kill(&mut child);
            return Err(install_err(e));
        }
    };
    let status = child
        .wait()
        .map_err(|_| install_err(InstallError::Tool("tar")))?;
    check_cancel()?;
    if !status.success() || written == 0 {
        return Err(install_err(InstallError::BadArchive));
    }
    let _ = fs::remove_file(archive);
    Ok(())
}

pub(crate) fn outcome_json(o: &Outcome) -> Value {
    let mut warnings = Vec::new();
    if !o.qualified {
        warnings.push(json!({"code":"not_qualified","message":"This version has no reviewed qualification row; launch stays disabled for it."}));
    }
    if o.prerelease {
        warnings.push(
            json!({"code":"prerelease","message":"The vendor marks this version as a prerelease."}),
        );
    }
    json!({
        "changed": !o.already_installed || o.binding != BindOutcome::Unchanged,
        "profile_id": null,
        "name": null,
        "warnings": warnings,
        "install": {
            "provider": o.provider,
            "version": o.version,
            "qualified": o.qualified,
            "platform": o.platform,
            "path": crate::registry::display::path(&o.path),
            "sha256": crate::provider::evidence::hex(&o.sha256),
            "size": o.size.to_string(),
            "source_url": o.source_url,
            "already_installed": o.already_installed,
            "binding": match o.binding {
                BindOutcome::Bound => "bound",
                BindOutcome::Replaced { .. } => "replaced",
                BindOutcome::Unchanged => "unchanged",
            },
        }
    })
}

pub(crate) fn outcome_human(o: &Outcome) -> String {
    let mut out = format!(
        "{} {} {} at {}{}.\n",
        if o.already_installed {
            "Kept installed"
        } else {
            "Installed"
        },
        o.provider,
        o.version,
        crate::registry::display::path(&o.path),
        if o.qualified { "" } else { " (not qualified)" },
    );
    if !o.already_installed {
        out.push_str(&format!(
            "SHA-256 {} verified against the vendor's published digest.\n",
            crate::provider::evidence::hex(&o.sha256)
        ));
    }
    let shown = crate::registry::display::path(&o.path);
    out.push_str(&match &o.binding {
        BindOutcome::Bound => format!("Bound {} to {shown}.\n", o.provider),
        BindOutcome::Unchanged => format!("{} is already bound to {shown}.\n", o.provider),
        BindOutcome::Replaced { old } => format!(
            "Rebound {} from {} to {shown}.\n",
            o.provider,
            crate::registry::display::path(old)
        ),
    });
    out
}

pub(crate) fn consent_text(provider: Provider) -> String {
    format!(
        "This downloads the official {provider} CLI from {}.",
        channel::hosts(provider)
    )
}

/// `provider install --list-versions`: local data always; vendor channels only with consent.
pub(crate) fn versions(registry: &Registry, provider: Provider, yes: bool) -> Result<Value, Error> {
    let platform = platform_for(provider)?;
    let bound = registry.binding_path(provider).unwrap_or(None);
    let mut rows: Vec<(String, Vec<&'static str>, Option<PathBuf>)> = Vec::new();
    let add = |rows: &mut Vec<(String, Vec<&'static str>, Option<PathBuf>)>,
               v: String,
               source: &'static str,
               path: Option<PathBuf>| {
        if let Some(row) = rows.iter_mut().find(|r| r.0 == v) {
            row.1.push(source);
            if path.is_some() {
                row.2 = path;
            }
        } else {
            rows.push((v, vec![source], path));
        }
    };
    let qualified = qualified_versions(provider);
    for v in &qualified {
        add(&mut rows, v.clone(), "qualified", None);
    }
    let mut network = "not_contacted";
    let mut stable = None;
    let root = registry.root();
    let dir = root.join("managed").join(provider.as_str());
    if yes {
        // Metadata is read into memory, so listing needs no lock and never waits on an install.
        for (channel, v) in cancellable(|| channel::channels(provider, true).map_err(install_err))?
        {
            if channel == "stable" {
                stable = Some(v.clone());
            }
            add(&mut rows, v, channel, None);
        }
        network = "contacted";
    }
    for i in installed_versions(&dir, provider) {
        add(&mut rows, i.version, "installed", Some(i.path));
    }
    rows.sort_by_key(|r| std::cmp::Reverse(channel::version_key(&r.0)));
    let recommended = qualified.first().cloned().or(stable);
    let versions: Vec<Value> = rows
        .into_iter()
        .map(|(v, sources, path)| {
            json!({
                "version": v,
                "sources": sources,
                "qualified": qualified.contains(&v),
                "installed": path.is_some(),
                "bound": path.is_some() && path == bound,
                "path": path.as_deref().map(crate::registry::display::path),
            })
        })
        .collect();
    Ok(json!({
        "provider": provider,
        "platform": platform,
        "network": network,
        "recommended_qualified": recommended.as_ref().is_some_and(|r| qualified.contains(r)),
        "recommended": recommended,
        "versions": versions,
    }))
}

pub(crate) fn versions_human(data: &Value) -> String {
    let mut out = String::new();
    for row in data["versions"].as_array().into_iter().flatten() {
        let sources: Vec<&str> = row["sources"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .collect();
        out.push_str(&format!(
            "{} ({}{}{})\n",
            row["version"].as_str().unwrap_or_default(),
            sources.join(", "),
            if row["qualified"] == true {
                ""
            } else {
                ", not qualified"
            },
            if row["bound"] == true { ", bound" } else { "" },
        ));
    }
    if out.is_empty() {
        out.push_str("No versions known yet.\n");
    }
    if let Some(r) = data["recommended"].as_str() {
        out.push_str(&format!("Recommended: {r}\n"));
    }
    if data["network"] == "not_contacted" {
        out.push_str("The vendor was not contacted; pass --yes to list its published versions.\n");
    }
    out
}

pub(crate) struct UninstallArgs {
    pub provider: Provider,
    pub version: Option<String>,
}

pub(crate) fn uninstall(registry: &Registry, args: UninstallArgs) -> Result<Value, Error> {
    let provider = args.provider;
    if let Some(v) = &args.version
        && !channel::valid_version(v)
    {
        return Err(install_err(InstallError::InvalidVersion));
    }
    platform_for(provider)?;
    let root = registry.root();
    let _ancestors = crate::platform::anchor(root)?.ancestors;
    let managed = root.join("managed");
    let dir = managed.join(provider.as_str());
    let present = crate::platform::inspect(&managed, crate::platform::ObjectKind::Directory)?
        .is_some()
        && crate::platform::inspect(&dir, crate::platform::ObjectKind::Directory)?.is_some();
    if !present {
        return match args.version {
            Some(_) => Err(install_err(InstallError::NotInstalled)),
            None => Ok(
                json!({"changed":false,"profile_id":null,"name":null,"warnings":[],"removed":[],"kept_bound":null}),
            ),
        };
    }
    let _lock = lock(&dir)?;
    sweep(&dir);
    // Held until the deletes finish, so a concurrent bind cannot pick a version being removed.
    let (bound, _registry) = registry.binding_locked(provider)?;
    let bound_version = bound
        .as_deref()
        .filter(|p| is_managed_path(provider, p, registry.root()))
        .and_then(|p| p.parent()?.file_name()?.to_str().map(str::to_owned));
    let names: Vec<String> = fs::read_dir(&dir)
        .map_err(|_| install_err(InstallError::Io("list versions")))?
        .flatten()
        .filter_map(|e| e.file_name().to_str().map(str::to_owned))
        .filter(|n| channel::valid_version(n))
        .collect();
    let targets: Vec<String> = match &args.version {
        Some(v) => {
            if !names.contains(v) {
                return Err(install_err(InstallError::NotInstalled));
            }
            if bound_version.as_deref() == Some(v.as_str()) {
                return Err(install_err(InstallError::BoundVersion {
                    version: v.clone(),
                }));
            }
            vec![v.clone()]
        }
        None => names
            .into_iter()
            .filter(|n| bound_version.as_deref() != Some(n.as_str()))
            .collect(),
    };
    let mut removed = Vec::new();
    for v in targets {
        fs::remove_dir_all(dir.join(&v))
            .map_err(|_| install_err(InstallError::Io("remove a version")))?;
        removed.push(v);
    }
    removed.sort_by_key(|v| std::cmp::Reverse(channel::version_key(v)));
    Ok(json!({
        "changed": !removed.is_empty(),
        "profile_id": null,
        "name": null,
        "warnings": [],
        "removed": removed,
        "kept_bound": if args.version.is_none() { bound_version } else { None },
    }))
}

pub(crate) fn uninstall_human(data: &Value) -> String {
    let removed: Vec<&str> = data["removed"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect();
    let mut out = if removed.is_empty() {
        "No managed versions were removed.\n".to_owned()
    } else {
        format!("Removed managed {}.\n", removed.join(", "))
    };
    if let Some(v) = data["kept_bound"].as_str() {
        out.push_str(&format!("Kept {v}: it is the current binding.\n"));
    }
    out
}
