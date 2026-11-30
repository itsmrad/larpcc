//! Stage 08 version-only probe: a separate reviewed descriptor table, never an
//! ArtifactRow, so it can never admit run/login/logout/status. Detected versions
//! are result-local; nothing is cached or persisted.
#[cfg(target_os = "linux")]
use crate::platform::CheckedObject;
use crate::{
    launch::admission,
    registry::{Error, Provider},
};
#[cfg(target_os = "linux")]
use std::{
    ffi::{CStr, CString, OsString},
    fs::File,
    io,
    os::fd::AsRawFd,
    path::PathBuf,
    time::Duration,
};
use std::{path::Path, time::Instant};

mod root;
pub(crate) use root::ProbeRoot;

/// Combined stdout+stderr capture cap.
#[cfg(any(target_os = "linux", test))]
const MAX_OUTPUT: usize = 4096;
#[cfg(target_os = "linux")]
const TIMEOUT: Duration = Duration::from_secs(5);
#[cfg(target_os = "linux")]
const REAP: Duration = Duration::from_secs(2);

// Every value is reviewed descriptor data, never inferred from an installed provider.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct VersionDescriptor {
    pub provider: Provider,
    pub os: &'static str,
    pub arch: &'static str,
    pub sha256: [u8; 32],
    /// Exact argv after argv[0]; no other argument is ever added.
    pub argv: &'static [&'static str],
    /// The fresh isolated home variable; must be the provider's own.
    pub home_env: &'static str,
    /// Accepted output: exactly `prefix VERSION suffix LF` on stdout, empty stderr, exit 0.
    pub prefix: &'static str,
    pub suffix: &'static str,
    pub evidence: &'static str,
}

/// No artifact has complete evidence and a matching checked-byte executor yet.
/// See the pinned evidence in Stage 08 and the review requirements in Stage 14.
pub(crate) const DESCRIPTORS: &[VersionDescriptor] = &[];

#[cfg(feature = "synthetic-launch")]
thread_local! {
    static INVENTED: std::cell::RefCell<Option<Vec<VersionDescriptor>>> =
        const { std::cell::RefCell::new(None) };
}
/// Nonpackaged driver only: invented descriptors for tests. The ordinary CLI,
/// even with all features, has no entrypoint that calls this.
#[cfg(feature = "synthetic-launch")]
#[allow(
    dead_code,
    reason = "Only the nonpackaged driver injects invented descriptors"
)]
pub(crate) fn synthetic_descriptors(table: Vec<VersionDescriptor>) {
    INVENTED.with(|slot| *slot.borrow_mut() = Some(table));
}
fn table() -> Vec<VersionDescriptor> {
    #[cfg(feature = "synthetic-launch")]
    if let Some(table) = INVENTED.with(|slot| slot.borrow().clone()) {
        return table;
    }
    DESCRIPTORS.to_vec()
}

fn applies(d: &VersionDescriptor, provider: Provider) -> bool {
    d.provider == provider && d.os == std::env::consts::OS && d.arch == std::env::consts::ARCH
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Detection {
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    Detected(String),
    /// No reviewed descriptor matches provider, OS, architecture and digest.
    Unapproved,
    /// Rejected output, exit, timeout or an artifact that changed. Never detailed.
    Failed,
}

pub(crate) fn home_env(provider: Provider) -> &'static str {
    match provider {
        Provider::Claude => "CLAUDE_CONFIG_DIR",
        Provider::Codex => "CODEX_HOME",
    }
}
#[cfg(target_os = "linux")]
fn fixture(provider: Provider) -> &'static CStr {
    match provider {
        Provider::Claude => c"claude-work",
        Provider::Codex => c"codex-45",
    }
}

/// Probe the explicitly bound executable. `Err` only for operational failures
/// (workspace creation, unproven reap, cleanup); every probe refusal is `Failed`.
pub(crate) fn detect(
    provider: Provider,
    executable: &Path,
    root: &Path,
) -> Result<Detection, Error> {
    // No candidate: refuse without reading the artifact bytes.
    if !table().iter().any(|d| applies(d, provider)) {
        return Ok(Detection::Unapproved);
    }
    let Ok((resolved, identity)) = super::validate(provider, executable, root) else {
        return Ok(Detection::Failed);
    };
    let Ok(artifact) = admission::checked_artifact(executable, root) else {
        return Ok(Detection::Failed);
    };
    if artifact.identity != identity {
        return Ok(Detection::Failed);
    }
    probe_checked(
        provider,
        &resolved,
        &artifact,
        || ProbeRoot::open(root, |_, _| true),
        None,
    )
}

/// Discovery passes the artifact from its guarded walk and supplies a checked
/// workspace root lazily, only if a unique descriptor authorizes the probe.
pub(crate) fn probe_checked(
    provider: Provider,
    resolved: &Path,
    artifact: &admission::CheckedArtifact,
    root: impl FnOnce() -> Result<Option<ProbeRoot>, Error>,
    deadline: Option<Instant>,
) -> Result<Detection, Error> {
    let mut candidates = table()
        .into_iter()
        .filter(|d| applies(d, provider) && d.sha256 == artifact.sha256);
    let Some(descriptor) = candidates.next() else {
        return Ok(Detection::Unapproved);
    };
    if candidates.next().is_some() || !well_formed(&descriptor) {
        return Ok(Detection::Failed);
    }
    #[cfg(target_os = "linux")]
    {
        let Some(root) = root()? else {
            return Ok(Detection::Failed);
        };
        probe(&descriptor, resolved, artifact, root, deadline)
    }
    #[cfg(not(target_os = "linux"))]
    {
        // No sealed descriptor execution backend. In particular macOS must
        // never fork this probe while another thread can use Security.framework (#54).
        let _ = (resolved, root, deadline);
        Ok(Detection::Failed)
    }
}

fn well_formed(d: &VersionDescriptor) -> bool {
    let printable = |s: &str| s.bytes().all(|b| (0x20..0x7f).contains(&b));
    d.home_env == home_env(d.provider)
        && d.argv.len() <= 8
        && d.argv
            .iter()
            .all(|a| !a.is_empty() && a.len() <= 64 && printable(a))
        && d.prefix.len() <= 64
        && d.suffix.len() <= 64
        && printable(d.prefix)
        && printable(d.suffix)
}

#[cfg(any(target_os = "linux", test))]
/// Exactly one LF-terminated stdout line `prefix VERSION suffix`, empty stderr, exit 0.
pub(crate) fn parse(
    d: &VersionDescriptor,
    stdout: &[u8],
    stderr: &[u8],
    exit: Option<i32>,
) -> Option<String> {
    if exit != Some(0) || !stderr.is_empty() || stdout.len() + stderr.len() > MAX_OUTPUT {
        return None;
    }
    let line = std::str::from_utf8(stdout).ok()?.strip_suffix('\n')?;
    if line.bytes().any(|b| !(0x20..0x7f).contains(&b)) {
        return None;
    }
    let version = line.strip_prefix(d.prefix)?.strip_suffix(d.suffix)?;
    valid_version(version).then(|| version.to_owned())
}

#[cfg(any(target_os = "linux", test))]
/// `N.N.N` (1-9 digits, no leading zero) with an optional `-[0-9A-Za-z.]{1,32}`.
fn valid_version(version: &str) -> bool {
    let (core, pre) = match version.split_once('-') {
        Some((core, pre)) => (core, Some(pre)),
        None => (version, None),
    };
    let parts: Vec<_> = core.split('.').collect();
    parts.len() == 3
        && parts.iter().all(|p| {
            !p.is_empty()
                && p.len() <= 9
                && p.bytes().all(|b| b.is_ascii_digit())
                && (p.len() == 1 || !p.starts_with('0'))
        })
        && pre.is_none_or(|p| {
            !p.is_empty()
                && p.len() <= 32
                && p.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'.')
        })
}

/// Holds the shared probe parent and every directory created for this invocation.
#[cfg(target_os = "linux")]
struct Workspace {
    root: ProbeRoot,
    probes: CheckedObject,
    path: PathBuf,
    dirs: Vec<ProbeDir>,
}

#[cfg(target_os = "linux")]
struct ProbeDir {
    name: CString,
    path: PathBuf,
    object: CheckedObject,
    parent: Option<usize>,
}

#[cfg(target_os = "linux")]
impl Workspace {
    const TEMP: usize = 0;
    const PROFILES: usize = 1;
    const PROFILE: usize = 2;
    const HOME: usize = 3;
    const CLI: usize = 4;
    const TMP: usize = 5;

    fn io<T>(path: &Path, result: io::Result<T>) -> Result<T, Error> {
        result.map_err(|source| Error::Io {
            action: "access probe directory",
            path: path.into(),
            source,
        })
    }

    fn mkdir(parent: &File, name: &CStr) -> io::Result<()> {
        // SAFETY: parent is a live directory fd and name is a single NUL-terminated component.
        if unsafe { libc::mkdirat(parent.as_raw_fd(), name.as_ptr(), 0o700) } == 0 {
            Ok(())
        } else {
            Err(io::Error::last_os_error())
        }
    }

    fn open_child(parent: &File, name: &CStr, path: &Path) -> Result<CheckedObject, Error> {
        use crate::platform::{self, ObjectKind, removal};
        let expected =
            Self::io(path, removal::directory_identity_at(parent, name))?.ok_or(Error::Drift)?;
        let dir = Self::io(path, removal::open_dir(parent, name))?;
        let object = platform::verify_opened(dir, path, ObjectKind::Directory)?;
        if object.identity != expected
            || !Self::io(path, removal::same_mount(parent, &object.file))?
            || !Self::io(path, removal::link_matches(parent, name, &object.identity))?
        {
            return Err(Error::Drift);
        }
        Ok(object)
    }

    fn acquire(root: ProbeRoot) -> Result<Self, Error> {
        root.recheck()?;
        let path = root.path().join("probes");
        match Self::mkdir(root.file(), c"probes") {
            Ok(()) => (),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => (),
            Err(error) => return Self::io(&path, Err(error)),
        }
        let probes = Self::open_child(root.file(), c"probes", &path)?;
        // Leave the checked shared parent in place. Another probe might already hold it.
        Ok(Self {
            root,
            probes,
            path,
            dirs: Vec::new(),
        })
    }

    fn parent(&self, index: Option<usize>) -> &File {
        index.map_or(&self.probes.file, |index| &self.dirs[index].object.file)
    }

    fn create_dir(&mut self, name: CString, parent: Option<usize>) -> Result<(), Error> {
        self.recheck()?;
        let parent_path = parent.map_or(&self.path, |index| &self.dirs[index].path);
        let path = parent_path.join(name.to_str().map_err(|_| Error::Drift)?);
        let dir = self.parent(parent);
        Self::io(&path, Self::mkdir(dir, &name))?;
        let object = Self::open_child(dir, &name, &path)?;
        self.dirs.push(ProbeDir {
            name,
            path,
            object,
            parent,
        });
        Ok(())
    }

    fn populate(&mut self, provider: Provider) -> Result<(), Error> {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.subsec_nanos());
        for attempt in 0..16u32 {
            let nonce = CString::new(format!("{}-{nanos}-{attempt}", std::process::id()))
                .map_err(|_| Error::Drift)?;
            match self.create_dir(nonce, None) {
                Ok(()) => break,
                Err(Error::Io { source, .. }) if source.kind() == io::ErrorKind::AlreadyExists => {}
                Err(error) => return Err(error),
            }
        }
        if self.dirs.is_empty() {
            return Err(Error::Drift);
        }
        for (name, parent) in [
            (c"profiles", Self::TEMP),
            (fixture(provider), Self::PROFILES),
            (c"home", Self::PROFILE),
            (c"cli", Self::PROFILE),
            (c"tmp", Self::PROFILE),
        ] {
            self.create_dir(name.to_owned(), Some(parent))?;
        }
        Ok(())
    }

    fn recheck(&self) -> Result<(), Error> {
        use crate::platform::removal::link_matches;
        self.root.recheck()?;
        if !Self::io(
            &self.path,
            link_matches(self.root.file(), c"probes", &self.probes.identity),
        )? {
            return Err(Error::Drift);
        }
        for dir in &self.dirs {
            if !Self::io(
                &dir.path,
                link_matches(self.parent(dir.parent), &dir.name, &dir.object.identity),
            )? {
                return Err(Error::Drift);
            }
        }
        Ok(())
    }

    fn remove(mut self, ran: bool) -> Result<(), Error> {
        use crate::platform::removal::{RemovalBudget, remove_tree_at, unlink_at};
        let mut budget = RemovalBudget::new();
        while let Some(dir) = self.dirs.last() {
            self.recheck()?;
            let parent = self.parent(dir.parent);
            if ran && dir.parent == Some(Self::PROFILE) {
                let file = Self::io(&dir.path, dir.object.file.try_clone())?;
                remove_tree_at(
                    parent,
                    dir.name.clone(),
                    file,
                    &dir.path,
                    &mut budget,
                    &|| self.recheck(),
                )?;
            } else {
                Self::io(&dir.path, unlink_at(parent, &dir.name, true))?;
            }
            self.dirs.pop();
        }
        Ok(())
    }

    fn env_files(&self) -> [&File; 3] {
        [Self::HOME, Self::CLI, Self::TMP].map(|index| &self.dirs[index].object.file)
    }

    fn environment(&self, provider: Provider) -> Option<Vec<(OsString, OsString)>> {
        use std::os::unix::fs::MetadataExt;
        let files = self.env_files();
        let paths = files.map(|file| PathBuf::from(format!("/proc/self/fd/{}", file.as_raw_fd())));
        for (path, file) in paths.iter().zip(files) {
            if file.as_raw_fd() <= libc::STDERR_FILENO {
                return None;
            }
            let link = std::fs::metadata(path).ok()?;
            let held = file.metadata().ok()?;
            if (link.dev(), link.ino()) != (held.dev(), held.ino()) {
                return None;
            }
        }
        let [home, cli, tmp] = paths;
        let mut env: Vec<(OsString, OsString)> = [
            ("HOME", home.clone()),
            ("USERPROFILE", home.clone()),
            ("XDG_CONFIG_HOME", home.join(".config")),
            ("XDG_DATA_HOME", home.join(".local/share")),
            ("XDG_STATE_HOME", home.join(".local/state")),
            ("XDG_CACHE_HOME", home.join(".cache")),
            ("APPDATA", home.join("AppData/Roaming")),
            ("LOCALAPPDATA", home.join("AppData/Local")),
            ("TMPDIR", tmp),
            ("PATH", PathBuf::from("/usr/bin:/bin")),
            (home_env(provider), cli),
        ]
        .into_iter()
        .map(|(k, v)| (k.into(), v.into_os_string()))
        .collect();
        env.sort();
        Some(env)
    }
}

#[cfg(target_os = "linux")]
fn probe(
    d: &VersionDescriptor,
    resolved: &Path,
    artifact: &admission::CheckedArtifact,
    root: ProbeRoot,
    deadline: Option<Instant>,
) -> Result<Detection, Error> {
    let Some(image) = sealed_image(artifact, || deadline.is_none_or(|end| Instant::now() < end))
    else {
        return Ok(Detection::Failed);
    };
    let mut workspace = Workspace::acquire(root)?;
    if let Err(error) = workspace.populate(d.provider) {
        workspace.remove(false)?;
        return Err(error);
    }
    let mut ran = false;
    let result = if let Some(env) = workspace.environment(d.provider) {
        let home = workspace.env_files()[0];
        ran = true;
        spawn(
            &image,
            resolved,
            d.argv,
            &env,
            home,
            Some(&workspace),
            deadline,
        )
    } else {
        Ok(None)
    }
    .map(|captured| captured.and_then(|c| parse(d, &c.stdout, &c.stderr, c.exit)));
    // Cleanup always runs; its failure is an operational failure, never a pass.
    let cleanup = workspace.remove(ran);
    let version = result?;
    cleanup?;
    Ok(match version {
        Some(version) => Detection::Detected(version),
        None => Detection::Failed,
    })
}

#[cfg(target_os = "linux")]
fn sealed_image(
    artifact: &admission::CheckedArtifact,
    within_budget: impl Fn() -> bool,
) -> Option<File> {
    use std::{
        io::{Seek, Write},
        os::{
            fd::{AsRawFd, FromRawFd},
            unix::fs::{FileExt, PermissionsExt},
        },
    };

    // SAFETY: static C string and valid flags. On success the fd is ours alone.
    let fd = unsafe {
        libc::syscall(
            libc::SYS_memfd_create,
            c"larp-version-probe".as_ptr(),
            libc::MFD_CLOEXEC | libc::MFD_ALLOW_SEALING,
        )
    };
    if fd < 0 {
        return None;
    }
    // SAFETY: the kernel returned a new owned file descriptor.
    let mut image = unsafe { File::from_raw_fd(fd as libc::c_int) };
    let mut buffer = [0u8; 64 * 1024];
    let mut offset = 0;
    while offset < artifact.size {
        if !within_budget() {
            return None;
        }
        let length = (artifact.size - offset).min(buffer.len() as u64) as usize;
        artifact
            .file
            .read_exact_at(&mut buffer[..length], offset)
            .ok()?;
        image.write_all(&buffer[..length]).ok()?;
        offset += length as u64;
    }
    image
        .set_permissions(std::fs::Permissions::from_mode(0o500))
        .ok()?;
    let seals = libc::F_SEAL_WRITE | libc::F_SEAL_SHRINK | libc::F_SEAL_GROW | libc::F_SEAL_SEAL;
    // SAFETY: image is a live memfd. Sealing succeeds only if writes are blocked.
    if unsafe { libc::fcntl(image.as_raw_fd(), libc::F_ADD_SEALS, seals) } != 0 {
        return None;
    }
    // Approve the actual immutable bytes. The source inode could have been
    // written in place after the first hash. Scripts are never executable here.
    let mut magic = [0; 4];
    image.read_exact_at(&mut magic, 0).ok()?;
    if &magic != b"\x7fELF" {
        return None;
    }
    image.rewind().ok()?;
    (admission::digest(&image, artifact.size, within_budget).ok()? == artifact.sha256)
        .then_some(image)
}

#[cfg(target_os = "linux")]
struct Captured {
    stdout: Vec<u8>,
    stderr: Vec<u8>,
    exit: Option<i32>,
}

// Exec argument storage. Pointers refer to the owned CString heap buffers.
#[cfg(target_os = "linux")]
struct Exec {
    _args: Vec<std::ffi::CString>,
    _env: Vec<std::ffi::CString>,
    argv: Vec<*const libc::c_char>,
    envp: Vec<*const libc::c_char>,
}
// SAFETY: every pointer refers to an immutable CString buffer owned by this struct;
// moving it never moves those allocations. No mutation or pointer escape is exposed.
#[cfg(target_os = "linux")]
unsafe impl Send for Exec {}
// SAFETY: all storage is immutable after construction; exec only reads the buffers.
#[cfg(target_os = "linux")]
unsafe impl Sync for Exec {}
#[cfg(target_os = "linux")]
impl Exec {
    fn prepare(argv0: &Path, argv: &[&str], env: &[(OsString, OsString)]) -> Option<Self> {
        use std::{ffi::CString, os::unix::ffi::OsStrExt};
        let mut args = vec![CString::new(argv0.as_os_str().as_bytes()).ok()?];
        for arg in argv {
            args.push(CString::new(*arg).ok()?);
        }
        let mut environment = Vec::new();
        for (key, value) in env {
            let mut bytes = key.as_bytes().to_vec();
            bytes.push(b'=');
            bytes.extend_from_slice(value.as_bytes());
            environment.push(CString::new(bytes).ok()?);
        }
        let mut argv: Vec<_> = args.iter().map(|s| s.as_ptr()).collect();
        argv.push(std::ptr::null());
        let mut envp: Vec<_> = environment.iter().map(|s| s.as_ptr()).collect();
        envp.push(std::ptr::null());
        Some(Self {
            _args: args,
            _env: environment,
            argv,
            envp,
        })
    }
}

/// Direct child only: stdin closed, explicit env, bounded capture, kill and reap.
/// `Ok(None)` is a rejected probe; `Err` reports workspace drift or unproven reap.
///
/// The `pre_exec` hook makes std fork rather than posix_spawn. It is compiled
/// only on Linux so a probe fork cannot overlap Security.framework calls (#54).
#[cfg(target_os = "linux")]
fn spawn(
    image: &File,
    argv0: &Path,
    argv: &[&str],
    env: &[(OsString, OsString)],
    home: &File,
    workspace: Option<&Workspace>,
    deadline: Option<Instant>,
) -> Result<Option<Captured>, Error> {
    use std::{
        os::unix::process::CommandExt,
        process::{Command, Stdio},
    };
    let Some(exec) = Exec::prepare(argv0, argv, env) else {
        return Ok(None);
    };
    // The working directory is already checked. Open /dev/null and pipes before fork.
    let Ok(null) = std::fs::File::open("/dev/null") else {
        return Ok(None);
    };
    let (Ok((out_read, out_write)), Ok((err_read, err_write))) = (std::io::pipe(), std::io::pipe())
    else {
        return Ok(None);
    };
    let home_fd = home.as_raw_fd();
    let image_fd = image.as_raw_fd();
    let inherited = workspace.map(|workspace| workspace.env_files().map(AsRawFd::as_raw_fd));
    // No env builder call: std would allocate an env array at spawn, after the final
    // check. The child's environment is only the prepared list passed to execveat.
    // The hook always execs or returns an error. The candidate's path is only argv[0].
    let mut command = Command::new("/dev/null");
    command
        .stdin(Stdio::from(null))
        .stdout(Stdio::from(out_write))
        .stderr(Stdio::from(err_write));
    // SAFETY: the hook enters the held directory and invokes the execveat syscall
    // with live descriptors and storage prepared before fork. If exec returns,
    // the hook fails, preventing std from attempting a path-based execution.
    unsafe {
        command.pre_exec(move || {
            // Bind the whole Send/Sync struct; disjoint field capture would move raw pointers.
            let exec = &exec;
            if libc::fchdir(home_fd) != 0 {
                return Err(std::io::Error::last_os_error());
            }
            // Keep the environment-directory descriptors open across exec.
            for &fd in inherited.iter().flatten() {
                if libc::fcntl(fd, libc::F_SETFD, 0) != 0 {
                    return Err(std::io::Error::last_os_error());
                }
            }
            libc::syscall(
                libc::SYS_execveat,
                image_fd,
                c"".as_ptr(),
                exec.argv.as_ptr(),
                exec.envp.as_ptr(),
                libc::AT_EMPTY_PATH,
            );
            Err(std::io::Error::last_os_error())
        });
    }
    let now = Instant::now();
    let deadline = deadline.map_or(now + TIMEOUT, |end| end.min(now + TIMEOUT));
    if now >= deadline {
        return Ok(None);
    }
    if let Some(workspace) = workspace {
        workspace.recheck()?;
    }
    if Instant::now() >= deadline {
        return Ok(None);
    }
    let spawned = command.spawn();
    // Close the parent's copies of the child's write ends, or the pipes never reach EOF.
    drop(command);
    let Ok(mut child) = spawned else {
        return Ok(None);
    };
    let (mut stdout, mut stderr) = (Vec::new(), Vec::new());
    let mut out_pipe = Some(out_read);
    let mut err_pipe = Some(err_read);
    let mut rejected = false;
    loop {
        let mut fds = Vec::new();
        if let Some(pipe) = &out_pipe {
            fds.push(libc::pollfd {
                fd: pipe.as_raw_fd(),
                events: libc::POLLIN,
                revents: 0,
            });
        }
        if let Some(pipe) = &err_pipe {
            fds.push(libc::pollfd {
                fd: pipe.as_raw_fd(),
                events: libc::POLLIN,
                revents: 0,
            });
        }
        if fds.is_empty() {
            break;
        }
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            rejected = true;
            break;
        }
        let timeout = remaining.as_millis().clamp(1, 1000) as libc::c_int;
        // SAFETY: fds is a live, correctly sized pollfd array for this call.
        let ready = unsafe { libc::poll(fds.as_mut_ptr(), fds.len() as libc::nfds_t, timeout) };
        if ready < 0 {
            if std::io::Error::last_os_error().kind() == std::io::ErrorKind::Interrupted {
                continue;
            }
            rejected = true;
            break;
        }
        for fd in fds.iter().filter(|fd| fd.revents != 0) {
            let out = out_pipe.as_ref().is_some_and(|p| p.as_raw_fd() == fd.fd);
            let used = stdout.len() + stderr.len();
            let step = if out {
                out_pipe
                    .as_mut()
                    .map(|p| read_bounded(p, &mut stdout, used))
            } else {
                err_pipe
                    .as_mut()
                    .map(|p| read_bounded(p, &mut stderr, used))
            };
            match step {
                Some(Step::Eof) | None => {
                    if out {
                        out_pipe = None;
                    } else {
                        err_pipe = None;
                    }
                }
                Some(Step::Data) => (),
                Some(Step::Reject) => {
                    rejected = true;
                    break;
                }
            }
        }
        if rejected {
            break;
        }
    }
    drop(out_pipe);
    drop(err_pipe);
    let mut status = None;
    if !rejected {
        while Instant::now() < deadline {
            match child.try_wait() {
                Ok(Some(exit)) => {
                    status = Some(exit);
                    break;
                }
                Ok(None) => std::thread::sleep(Duration::from_millis(10)),
                Err(_) => break,
            }
        }
    }
    let Some(status) = status else {
        // Known unreaped direct child: SIGKILL, then prove the reap within the bound.
        let _ = child.kill();
        let end = Instant::now() + REAP;
        loop {
            match child.try_wait() {
                Ok(Some(_)) => return Ok(None),
                Ok(None) if Instant::now() < end => std::thread::sleep(Duration::from_millis(10)),
                Ok(None) | Err(_) => {
                    return Err(Error::Wait {
                        source: std::io::Error::other("version probe child was not reaped"),
                        cleanup_failed: true,
                    });
                }
            }
        }
    };
    Ok(Some(Captured {
        stdout,
        stderr,
        exit: status.code(),
    }))
}

#[cfg(any(target_os = "linux", test))]
#[derive(Debug, PartialEq, Eq)]
enum Step {
    Data,
    Eof,
    Reject,
}
/// One read into `sink` without passing the combined cap: it requests at most the
/// remaining budget plus one overflow byte, and an overflowing read appends nothing.
#[cfg(any(target_os = "linux", test))]
fn read_bounded(reader: &mut impl std::io::Read, sink: &mut Vec<u8>, used: usize) -> Step {
    let mut buffer = [0u8; MAX_OUTPUT + 1];
    let budget = (MAX_OUTPUT + 1).saturating_sub(used).max(1);
    match reader.read(&mut buffer[..budget]) {
        Ok(0) => Step::Eof,
        Ok(n) if used + n > MAX_OUTPUT => Step::Reject,
        Ok(n) => {
            sink.extend_from_slice(&buffer[..n]);
            Step::Data
        }
        Err(e) if e.kind() == std::io::ErrorKind::Interrupted => Step::Data,
        Err(_) => Step::Reject,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(target_os = "linux")]
    fn private_tempdir() -> tempfile::TempDir {
        use std::os::unix::fs::PermissionsExt;

        let parent = std::env::var_os("LARPCC_TEST_PARENT")
            .map(PathBuf::from)
            .unwrap_or_else(|| env!("CARGO_MANIFEST_DIR").into());
        tempfile::Builder::new()
            .permissions(std::fs::Permissions::from_mode(0o700))
            .tempdir_in(parent)
            .unwrap()
    }

    /// Always offers more bytes than asked and records the largest request.
    struct Flood(usize);
    impl std::io::Read for Flood {
        fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
            self.0 = self.0.max(buffer.len());
            buffer.fill(b'x');
            Ok(buffer.len())
        }
    }
    #[test]
    fn stage08_capture_never_exceeds_combined_cap() {
        // Both streams near the cap at once: each read is limited to the shared budget.
        let (mut out, mut err) = (vec![b'o'; 2048], vec![b'e'; 2047]);
        let (mut a, mut b) = (Flood(0), Flood(0));
        let used = out.len() + err.len();
        assert_eq!(read_bounded(&mut a, &mut out, used), Step::Reject);
        assert_eq!(a.0, MAX_OUTPUT + 1 - used);
        assert_eq!(read_bounded(&mut b, &mut err, used), Step::Reject);
        assert_eq!(out.len() + err.len(), used, "overflowing reads appended");
        // Exactly the cap is accepted; one byte more is refused before appending.
        let mut sink = vec![b'o'; MAX_OUTPUT - 1];
        let mut one = &b"z"[..];
        assert_eq!(
            read_bounded(&mut one, &mut sink, MAX_OUTPUT - 1),
            Step::Data
        );
        assert_eq!(sink.len(), MAX_OUTPUT);
        let mut flood = Flood(0);
        assert_eq!(
            read_bounded(&mut flood, &mut sink, MAX_OUTPUT),
            Step::Reject
        );
        assert_eq!((flood.0, sink.len()), (1, MAX_OUTPUT));
        let mut empty = &b""[..];
        assert_eq!(read_bounded(&mut empty, &mut sink, MAX_OUTPUT), Step::Eof);
    }
    #[cfg(target_os = "linux")]
    #[test]
    fn stage08_overlapping_probes_keep_the_checked_parent() {
        let root = private_tempdir();
        let acquire = || {
            Workspace::acquire(ProbeRoot::open(root.path(), |_, _| true).unwrap().unwrap()).unwrap()
        };
        let mut first = acquire();
        first.populate(Provider::Codex).unwrap();
        let mut second = acquire();
        let shared = second.probes.identity.clone();
        assert_eq!(first.probes.identity, shared);
        // The first invocation cleans up while the second holds the shared
        // directory but has yet to create its own workspace.
        first.remove(false).unwrap();
        second.populate(Provider::Codex).unwrap();
        let mut third = acquire();
        third.populate(Provider::Claude).unwrap();
        second.remove(true).unwrap();
        third.recheck().unwrap();
        third.remove(true).unwrap();
        assert_eq!(acquire().probes.identity, shared);
        assert!(
            std::fs::read_dir(root.path().join("probes"))
                .unwrap()
                .next()
                .is_none()
        );
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn stage08_cleanup_refuses_a_directory_with_another_identity() {
        use crate::platform;
        let root = private_tempdir();
        let pin = ProbeRoot::open(root.path(), |_, _| true).unwrap().unwrap();
        let mut workspace = Workspace::acquire(pin).unwrap();
        workspace.populate(Provider::Codex).unwrap();
        let home = workspace.dirs[Workspace::HOME].path.clone();
        std::fs::rename(&home, home.with_extension("old")).unwrap();
        platform::create_directory(&home).unwrap();
        let kept = home.join("keep");
        std::fs::write(&kept, b"fixture").unwrap();
        assert!(matches!(workspace.recheck(), Err(Error::Drift)));
        assert!(matches!(workspace.remove(true), Err(Error::Drift)));
        assert_eq!(std::fs::read(kept).unwrap(), b"fixture");
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn stage08_probe_refuses_replaced_data_root_and_ancestor() {
        use crate::platform;
        use std::os::unix::fs::PermissionsExt;

        let fixture = private_tempdir();
        let parent = fixture.path().join("parent");
        let root = parent.join("managed");
        platform::create_directory(&parent).unwrap();
        platform::create_directory(&root).unwrap();
        let pin = || ProbeRoot::open(&root, |_, _| true);

        let original = pin().unwrap().unwrap();
        let moved = parent.join("moved");
        std::fs::rename(&root, &moved).unwrap();
        platform::create_directory(&root).unwrap();
        assert!(matches!(Workspace::acquire(original), Err(Error::Drift)));
        assert!(!root.join("probes").exists());
        assert!(!moved.join("probes").exists());

        let mut workspace = Workspace::acquire(pin().unwrap().unwrap()).unwrap();
        workspace.populate(Provider::Codex).unwrap();
        std::fs::set_permissions(&parent, std::fs::Permissions::from_mode(0o770)).unwrap();
        assert!(pin().is_err());
        assert!(workspace.recheck().is_err());
        std::fs::set_permissions(&parent, std::fs::Permissions::from_mode(0o700)).unwrap();
        workspace.recheck().unwrap();

        let detached = fixture.path().join("detached");
        std::fs::rename(&parent, &detached).unwrap();
        platform::create_directory(&parent).unwrap();
        platform::create_directory(&root).unwrap();
        assert!(matches!(workspace.recheck(), Err(Error::Drift)));
        assert!(matches!(workspace.remove(false), Err(Error::Drift)));
        assert!(!root.join("probes").exists());
        assert!(detached.join("managed/probes").exists());
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn stage08_spawn_uses_sealed_bytes_and_held_home() {
        use std::{
            fs,
            os::unix::fs::{FileExt, PermissionsExt},
        };

        const CHILD: &str = "LARPCC_STAGE08_SNAPSHOT_CHILD";
        if std::env::var_os(CHILD).is_some() {
            println!("held home: {}", std::env::current_dir().unwrap().display());
            return;
        }

        let temp = private_tempdir();
        let source = temp.path().join("synthetic-probe");
        fs::copy(std::env::current_exe().unwrap(), &source).unwrap();
        fs::set_permissions(&source, fs::Permissions::from_mode(0o700)).unwrap();
        let artifact = admission::checked_artifact(&source, &temp.path().join("managed")).unwrap();
        let image = sealed_image(&artifact, || true).unwrap();
        assert_eq!(
            image.write_at(b"x", 0).unwrap_err().raw_os_error(),
            Some(libc::EPERM)
        );

        let old = temp.path().join("old-image");
        fs::rename(&source, &old).unwrap();
        fs::write(&source, b"replacement must never execute").unwrap();
        let writable = fs::OpenOptions::new().write(true).open(old).unwrap();
        let mut byte = [0];
        artifact
            .file
            .read_exact_at(&mut byte, artifact.size - 1)
            .unwrap();
        writable
            .write_all_at(&[byte[0] ^ 1], artifact.size - 1)
            .unwrap();
        assert!(
            sealed_image(&artifact, || true).is_none(),
            "same-inode mutation accepted"
        );

        let (home, moved) = (temp.path().join("home"), temp.path().join("moved"));
        let held = crate::platform::create_directory(&home).unwrap();
        fs::rename(home, &moved).unwrap();
        let module = module_path!().split_once("::").unwrap().1;
        let test = format!("{module}::stage08_spawn_uses_sealed_bytes_and_held_home");
        let captured = spawn(
            &image,
            &source,
            &["--exact", &test, "--nocapture"],
            &[(CHILD.into(), "1".into())],
            &held.file,
            None,
            None,
        )
        .unwrap()
        .expect("sealed child started");
        assert_eq!(captured.exit, Some(0));
        assert!(captured.stderr.is_empty());
        let expected = format!("held home: {}", moved.canonicalize().unwrap().display());
        assert!(String::from_utf8_lossy(&captured.stdout).contains(&expected));
    }
    fn descriptor() -> VersionDescriptor {
        VersionDescriptor {
            provider: Provider::Codex,
            os: std::env::consts::OS,
            arch: std::env::consts::ARCH,
            sha256: [7; 32],
            argv: &["invented-version"],
            home_env: "CODEX_HOME",
            prefix: "invented-cli ",
            suffix: " (fixture)",
            evidence: "synthetic fixture only",
        }
    }
    #[test]
    fn stage08_shipped_descriptor_table_is_empty() {
        assert!(DESCRIPTORS.is_empty());
    }
    #[test]
    fn stage08_version_grammar_is_exact() {
        let d = descriptor();
        let ok = |out: &[u8]| parse(&d, out, b"", Some(0));
        assert_eq!(
            ok(b"invented-cli 1.2.3 (fixture)\n").as_deref(),
            Some("1.2.3")
        );
        assert_eq!(
            ok(b"invented-cli 0.98.0-alpha.2 (fixture)\n").as_deref(),
            Some("0.98.0-alpha.2")
        );
        for bad in [
            &b"invented-cli 1.2.3 (fixture)"[..],
            b"invented-cli 1.2.3 (fixture)\r\n",
            b"invented-cli 1.2.3 (fixture)\n\n",
            b"invented-cli 1.2 (fixture)\n",
            b"invented-cli 01.2.3 (fixture)\n",
            b"invented-cli 1.2.3.4 (fixture)\n",
            b"invented-cli 1.2.3- (fixture)\n",
            b"invented-cli 1.2.3-a_b (fixture)\n",
            b"Invented-cli 1.2.3 (fixture)\n",
            b"invented-cli 1.2.3 (fixture) \n",
            b"invented-cli 1.2.3\x1b (fixture)\n",
            b"\xffinvented-cli 1.2.3 (fixture)\n",
            b"",
        ] {
            assert_eq!(ok(bad), None, "{bad:?}");
        }
        let line = b"invented-cli 1.2.3 (fixture)\n";
        assert_eq!(parse(&d, line, b"x", Some(0)), None);
        assert_eq!(parse(&d, line, b"", Some(1)), None);
        assert_eq!(parse(&d, line, b"", None), None);
        let mut long = b"invented-cli 1.2.3-".to_vec();
        long.extend(std::iter::repeat_n(b'a', 33));
        long.extend_from_slice(b" (fixture)\n");
        assert_eq!(ok(&long), None);
    }
    #[test]
    fn stage08_malformed_descriptors_are_refused() {
        let mut d = descriptor();
        assert!(well_formed(&d));
        d.home_env = "CLAUDE_CONFIG_DIR";
        assert!(!well_formed(&d));
        let mut d = descriptor();
        d.argv = &[""];
        assert!(!well_formed(&d));
        let mut d = descriptor();
        d.prefix = "tab\t";
        assert!(!well_formed(&d));
    }
}
