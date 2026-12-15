use super::*;
use crate::desktop::{
    Activity, CheckedDirectory, DesktopReceipt, InspectionCode, ValidatedDesktopTarget,
    instances::{self, Instance, ProcessTable},
    singleton,
};
use std::{
    mem::{MaybeUninit, size_of},
    time::{Duration, Instant},
};

#[repr(C)]
#[derive(Clone, Copy, PartialEq, Eq)]
struct Serial {
    high: u32,
    low: u32,
}
#[link(name = "ApplicationServices", kind = "framework")]
unsafe extern "C" {
    fn GetProcessForPID(pid: i32, serial: *mut Serial) -> i32;
    fn GetProcessPID(serial: *const Serial, pid: *mut i32) -> i32;
    fn SetFrontProcess(serial: *const Serial) -> i32;
}
#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    fn CFNumberCreate(allocator: Ref, kind: isize, value: *const c_void) -> Ref;
    fn CFDictionaryCreate(
        allocator: Ref,
        keys: *const Ref,
        values: *const Ref,
        count: isize,
        key_callbacks: Ref,
        value_callbacks: Ref,
    ) -> Ref;
}
#[link(name = "Security", kind = "framework")]
unsafe extern "C" {
    static kSecGuestAttributePid: Ref;
    fn SecCodeCopyGuestWithAttributes(
        host: Ref,
        attributes: Ref,
        flags: u32,
        code: *mut Ref,
    ) -> i32;
    fn SecCodeCheckValidity(code: Ref, flags: u32, requirement: Ref) -> i32;
}
#[derive(PartialEq, Eq)]
struct Stamp {
    pid: i32,
    birth: (u64, u64),
    serial: Serial,
}
/// How the running instance was tied to this profile's desktop folder.
enum Evidence {
    /// ChatGPT.app: the folder's `SingletonLock` names the PID (stage 09).
    Lock(singleton::Lock),
    /// Claude.app (D75): the process was started with this folder's `--user-data-dir`.
    Arguments(Instance),
}
struct Process {
    stamp: Stamp,
    code: Owned,
    evidence: Evidence,
}

/// The real process table: same-uid PIDs, and for the bound executable only, its
/// `KERN_PROCARGS2` arguments. The environment that follows them is never parsed.
struct Native;
// libproc.h: processes whose effective uid matches.
const PROC_UID_ONLY: u32 = 4;
const ARGUMENT_BUFFER_LIMIT: usize = 4 * 1024 * 1024;
fn errno() -> Option<i32> {
    std::io::Error::last_os_error().raw_os_error()
}
impl ProcessTable for Native {
    fn pids(&mut self) -> Result<Vec<i32>, InspectionCode> {
        // SAFETY: geteuid has no pointer preconditions.
        let uid = unsafe { libc::geteuid() };
        // SAFETY: a null buffer asks only for the needed size.
        let needed = unsafe { libc::proc_listpids(PROC_UID_ONLY, uid, std::ptr::null_mut(), 0) };
        if needed <= 0 {
            return Err(InspectionCode::Unavailable);
        }
        let capacity = needed as usize / size_of::<i32>() + 256;
        if capacity > 64 * 1024 {
            return Err(InspectionCode::Limit);
        }
        let mut pids = vec![0i32; capacity];
        // SAFETY: the buffer holds exactly `capacity` i32 values.
        let bytes = unsafe {
            libc::proc_listpids(
                PROC_UID_ONLY,
                uid,
                pids.as_mut_ptr().cast(),
                (capacity * size_of::<i32>()) as i32,
            )
        };
        if bytes <= 0 {
            return Err(InspectionCode::Unavailable);
        }
        let count = bytes as usize / size_of::<i32>();
        // A full buffer may have dropped PIDs.
        if count >= capacity {
            return Err(InspectionCode::Truncated);
        }
        pids.truncate(count);
        pids.retain(|pid| *pid > 0);
        Ok(pids)
    }
    fn start(&mut self, pid: i32) -> Result<Option<(u64, u64)>, InspectionCode> {
        let mut info = MaybeUninit::<libc::proc_bsdinfo>::uninit();
        // SAFETY: output has exactly PROC_PIDTBSDINFO size; no environment or argv is requested.
        let size = unsafe {
            libc::proc_pidinfo(
                pid,
                libc::PROC_PIDTBSDINFO,
                0,
                info.as_mut_ptr().cast(),
                size_of::<libc::proc_bsdinfo>() as i32,
            )
        };
        if size <= 0 && errno() == Some(libc::ESRCH) {
            return Ok(None);
        }
        if size != size_of::<libc::proc_bsdinfo>() as i32 {
            return Err(InspectionCode::Unavailable);
        }
        // SAFETY: successful full-size query initialized info.
        let info = unsafe { info.assume_init() };
        // SAFETY: geteuid has no pointer preconditions.
        let uid = unsafe { libc::geteuid() };
        // Another uid (changed since listing) or a zombie is not a running instance of ours.
        if info.pbi_pid != pid as u32 || info.pbi_uid != uid || info.pbi_status == 5 {
            return Ok(None);
        }
        Ok(Some((info.pbi_start_tvsec, info.pbi_start_tvusec)))
    }
    fn path(&mut self, pid: i32) -> Result<Option<Vec<u8>>, InspectionCode> {
        let mut path = [0u8; 4096];
        // SAFETY: bounded proc_pidpath copies the executable path only, not argv/env.
        let len = unsafe { libc::proc_pidpath(pid, path.as_mut_ptr().cast(), path.len() as u32) };
        if len <= 0 {
            return match errno() {
                Some(libc::ESRCH) => Ok(None),
                Some(libc::EPERM | libc::EACCES) => Err(InspectionCode::Denied),
                _ => Err(InspectionCode::Unavailable),
            };
        }
        if len as usize >= path.len() {
            return Err(InspectionCode::Truncated);
        }
        Ok(Some(path[..len as usize].to_vec()))
    }
    fn arguments(&mut self, pid: i32) -> Result<Vec<Vec<u8>>, InspectionCode> {
        let mut limit: libc::c_int = 0;
        let mut length = size_of::<libc::c_int>();
        // SAFETY: fixed-size output for an integer OS limit.
        if unsafe {
            libc::sysctlbyname(
                c"kern.argmax".as_ptr(),
                (&mut limit as *mut libc::c_int).cast(),
                &mut length,
                std::ptr::null_mut(),
                0,
            )
        } != 0
            || limit <= 0
        {
            return Err(InspectionCode::Unavailable);
        }
        let size = (limit as usize).min(ARGUMENT_BUFFER_LIMIT);
        let mut buffer = vec![0u8; size];
        let mut length = size;
        let mut name = [libc::CTL_KERN, libc::KERN_PROCARGS2, pid];
        // SAFETY: the buffer and length describe the same allocation.
        let status = unsafe {
            libc::sysctl(
                name.as_mut_ptr(),
                name.len() as u32,
                buffer.as_mut_ptr().cast(),
                &mut length,
                std::ptr::null_mut(),
                0,
            )
        };
        let result = if status != 0 {
            Err(match errno() {
                Some(libc::EPERM | libc::EACCES) => InspectionCode::Denied,
                Some(libc::ESRCH) => InspectionCode::IdentityChanged,
                _ => InspectionCode::Unavailable,
            })
        } else if length > buffer.len() {
            Err(InspectionCode::Truncated)
        } else {
            instances::parse_arguments(&buffer[..length])
        };
        // The same buffer holds the environment, which is never parsed; clear it.
        buffer.fill(0);
        std::hint::black_box(&buffer);
        result
    }
}
fn data_dir(directory: &CheckedDirectory) -> Result<&[u8], InspectionCode> {
    crate::desktop::launch_path(&directory.path)
        .map(str::as_bytes)
        .map_err(|_| InspectionCode::Malformed)
}
fn claude_executable() -> PathBuf {
    let identity = app_identity(Provider::Claude);
    Path::new(identity.bundle)
        .join("Contents/MacOS")
        .join(identity.executable)
}
/// D75: whether a Claude.app instance for `directory` runs (profile delete).
pub(in crate::desktop) fn claude_instance(
    directory: &CheckedDirectory,
) -> Result<bool, InspectionCode> {
    let executable = claude_executable();
    Ok(instances::find(
        &mut Native,
        executable.as_os_str().as_bytes(),
        data_dir(directory)?,
    )?
    .is_some())
}
fn stamp(pid: i32, expected: &Path) -> Result<Stamp, InspectionCode> {
    // SAFETY: signal zero performs a permission/liveness query, never sends a signal.
    if unsafe { libc::kill(pid, 0) } != 0 {
        return Err(match std::io::Error::last_os_error().raw_os_error() {
            Some(libc::ESRCH) => InspectionCode::Stale,
            Some(libc::EPERM) => InspectionCode::Denied,
            _ => InspectionCode::Unavailable,
        });
    }
    let mut info = MaybeUninit::<libc::proc_bsdinfo>::uninit();
    // SAFETY: output has exactly PROC_PIDTBSDINFO size; no environment or argv is requested.
    let size = unsafe {
        libc::proc_pidinfo(
            pid,
            libc::PROC_PIDTBSDINFO,
            0,
            info.as_mut_ptr().cast(),
            size_of::<libc::proc_bsdinfo>() as i32,
        )
    };
    if size != size_of::<libc::proc_bsdinfo>() as i32 {
        return Err(InspectionCode::Unavailable);
    }
    // SAFETY: successful full-size query initialized info.
    let info = unsafe { info.assume_init() };
    // SAFETY: geteuid has no pointer preconditions.
    let uid = unsafe { libc::geteuid() };
    if info.pbi_pid != pid as u32
        || info.pbi_uid != uid
        || info.pbi_ruid != uid
        || info.pbi_svuid != uid
        || info.pbi_start_tvsec == 0
        || info.pbi_start_tvusec >= 1_000_000
        || info.pbi_flags & 4 != 0
        || info.pbi_status == 5
    {
        return Err(InspectionCode::IdentityChanged);
    }
    let mut path = [0u8; 4096];
    // SAFETY: bounded proc_pidpath copies executable path only, not argv/env.
    let len = unsafe { libc::proc_pidpath(pid, path.as_mut_ptr().cast(), path.len() as u32) };
    if len <= 0 {
        return Err(InspectionCode::Unavailable);
    }
    if len as usize >= path.len() {
        return Err(InspectionCode::Truncated);
    }
    let end = path
        .iter()
        .position(|b| *b == 0)
        .ok_or(InspectionCode::Truncated)?;
    if &path[..end] != expected.as_os_str().as_bytes() {
        return Err(InspectionCode::IdentityChanged);
    }
    let mut serial = Serial { high: 0, low: 0 };
    // SAFETY: fixed-size output pointer, positive verified PID.
    if unsafe { GetProcessForPID(pid, &mut serial) } != 0 {
        return Err(InspectionCode::Unavailable);
    }
    let mut actual = 0;
    // SAFETY: live initialized PSN maps an individual process instance, not a name.
    if unsafe { GetProcessPID(&serial, &mut actual) } != 0 || actual != pid {
        return Err(InspectionCode::IdentityChanged);
    }
    Ok(Stamp {
        pid,
        birth: (info.pbi_start_tvsec, info.pbi_start_tvusec),
        serial,
    })
}
fn dynamic_code(identity: &AppIdentity, pid: i32) -> Result<Owned, InspectionCode> {
    // SAFETY: CFNumber copies the i32; dictionary borrows objects kept alive for the call.
    unsafe {
        let number = Owned::new(CFNumberCreate(
            std::ptr::null(),
            3,
            (&pid as *const i32).cast(),
        ))
        .map_err(|_| InspectionCode::Unavailable)?;
        let key = kSecGuestAttributePid;
        let dictionary = Owned::new(CFDictionaryCreate(
            std::ptr::null(),
            &key,
            &number.0,
            1,
            std::ptr::null(),
            std::ptr::null(),
        ))
        .map_err(|_| InspectionCode::Unavailable)?;
        let mut code = std::ptr::null();
        if SecCodeCopyGuestWithAttributes(std::ptr::null(), dictionary.0, 0, &mut code) != 0 {
            return Err(InspectionCode::Denied);
        }
        let code = Owned::new(code).map_err(|_| InspectionCode::Unavailable)?;
        check_code(identity, &code)?;
        Ok(code)
    }
}
fn check_code(identity: &AppIdentity, code: &Owned) -> Result<(), InspectionCode> {
    let req = requirement(identity).map_err(|_| InspectionCode::Unavailable)?;
    // SAFETY: both references are live owned Security objects of the required types.
    if unsafe { SecCodeCheckValidity(code.0, 0, req.0) } != 0 {
        return Err(InspectionCode::IdentityChanged);
    }
    Ok(())
}
fn before_lock(stamp: &Stamp, lock: &singleton::Lock) -> bool {
    let birth = (stamp.birth.0 as i64, (stamp.birth.1 * 1000) as i64);
    birth <= lock.created && birth <= lock.modified
}
fn inspect(target: &ValidatedDesktopTarget) -> Result<Option<Process>, InspectionCode> {
    let identity = app_identity(target.snapshot.provider);
    if target.app.path != Path::new(identity.bundle) {
        return Err(InspectionCode::IdentityChanged);
    }
    target
        .recheck()
        .map_err(|_| InspectionCode::IdentityChanged)?;
    if target.snapshot.provider == Provider::Claude {
        return inspect_arguments(target, identity);
    }
    let hostname = singleton::hostname()?;
    let lock = match singleton::read(&target.snapshot.desktop, &hostname) {
        Ok(lock) => lock,
        Err(InspectionCode::Missing) => {
            target
                .recheck()
                .map_err(|_| InspectionCode::IdentityChanged)?;
            return match singleton::read(&target.snapshot.desktop, &hostname) {
                Err(InspectionCode::Missing) => Ok(None),
                _ => Err(InspectionCode::IdentityChanged),
            };
        }
        Err(code) => return Err(code),
    };
    let initial = match stamp(lock.pid, &target.app.executable_path) {
        Ok(stamp) => stamp,
        Err(InspectionCode::Stale) => {
            if singleton::read(&target.snapshot.desktop, &hostname)? != lock {
                return Err(InspectionCode::IdentityChanged);
            }
            // A positive PID can be reused between queries. Dead is accepted only
            // if a second targeted liveness query still reports ESRCH.
            if unsafe { libc::kill(lock.pid, 0) } == 0
                || std::io::Error::last_os_error().raw_os_error() != Some(libc::ESRCH)
            {
                return Err(InspectionCode::IdentityChanged);
            }
            return Ok(None);
        }
        Err(code) => return Err(code),
    };
    if !before_lock(&initial, &lock) {
        return Err(InspectionCode::IdentityChanged);
    }
    let code = dynamic_code(identity, lock.pid)?;
    let process = Process {
        stamp: initial,
        code,
        evidence: Evidence::Lock(lock),
    };
    recheck(target, &process)?;
    Ok(Some(process))
}
/// D75: Claude.app takes no `SingletonLock`, so the one same-uid instance of the bound
/// executable started with this profile's `--user-data-dir` is the running instance.
fn inspect_arguments(
    target: &ValidatedDesktopTarget,
    identity: &AppIdentity,
) -> Result<Option<Process>, InspectionCode> {
    let executable = target.app.executable_path.as_os_str().as_bytes();
    let Some(instance) =
        instances::find(&mut Native, executable, data_dir(&target.snapshot.desktop)?)?
    else {
        return Ok(None);
    };
    let initial = stamp(instance.pid, &target.app.executable_path)?;
    if initial.birth != instance.start {
        return Err(InspectionCode::IdentityChanged);
    }
    let code = dynamic_code(identity, instance.pid)?;
    let process = Process {
        stamp: initial,
        code,
        evidence: Evidence::Arguments(instance),
    };
    recheck(target, &process)?;
    Ok(Some(process))
}
fn recheck(target: &ValidatedDesktopTarget, process: &Process) -> Result<(), InspectionCode> {
    target
        .recheck()
        .map_err(|_| InspectionCode::IdentityChanged)?;
    check_code(app_identity(target.snapshot.provider), &process.code)?;
    let now = stamp(process.stamp.pid, &target.app.executable_path)?;
    if now != process.stamp {
        return Err(InspectionCode::IdentityChanged);
    }
    match &process.evidence {
        Evidence::Lock(lock) => {
            if !before_lock(&now, lock)
                || singleton::read(&target.snapshot.desktop, &singleton::hostname()?)? != *lock
            {
                return Err(InspectionCode::IdentityChanged);
            }
        }
        Evidence::Arguments(instance) => instances::still(
            &mut Native,
            *instance,
            target.app.executable_path.as_os_str().as_bytes(),
            data_dir(&target.snapshot.desktop)?,
        )?,
    }
    Ok(())
}
/// Claude.app (D75) refuses with a clear "unclear state" error; ChatGPT.app keeps stage 09's.
fn refused(target: &ValidatedDesktopTarget) -> Error {
    match target.snapshot.provider {
        Provider::Claude => Error::DesktopUnclear,
        Provider::Codex => Error::AdmissionChanged,
    }
}
pub(in crate::desktop) fn activity(target: &ValidatedDesktopTarget) -> Activity {
    let start = Instant::now();
    let result = inspect(target);
    if start.elapsed() > Duration::from_secs(2) {
        return Activity::Unknown(InspectionCode::Timeout);
    }
    match result {
        Ok(Some(_)) => Activity::KnownActive,
        Ok(None) => Activity::Inactive,
        Err(code) => Activity::Unknown(code),
    }
}
pub(in crate::desktop) fn open(
    target: &ValidatedDesktopTarget,
    mut revalidate: impl FnMut() -> Result<(), Error>,
    mut notice: impl FnMut(&'static str),
) -> Result<DesktopReceipt, Error> {
    let identity = app_identity(target.snapshot.provider);
    if target.app.path != Path::new(identity.bundle) {
        return Err(Error::ArtifactInvalid);
    }
    let deadline = Instant::now() + Duration::from_secs(10);
    let process = inspect(target).map_err(|_| refused(target))?;
    revalidate()?;
    target.recheck()?;
    if Instant::now() >= deadline {
        return Err(Error::AdmissionChanged);
    }
    if !super::tested_version(identity, &target.app.path) {
        notice(
            "desktop version has not been tested; native authentication and isolation are unverified",
        );
    }
    let outcome = if let Some(process) = process {
        recheck(target, &process).map_err(|_| refused(target))?;
        // PSN is retained process-instance identity: PID reuse cannot redirect this activation.
        // SAFETY: live checked PSN, native API performs activation only, never termination.
        if unsafe { SetFrontProcess(&process.stamp.serial) } != 0 {
            return Err(Error::AdmissionChanged);
        }
        recheck(target, &process).map_err(|_| refused(target))?;
        "focused"
    } else {
        launch(target, deadline, &mut revalidate)?;
        "launched"
    };
    Ok(DesktopReceipt {
        profile_id: target.snapshot.profile_id,
        provider: target.snapshot.provider,
        surface: "desktop",
        outcome,
        native_auth: "not_observed",
        unverified: !identity.verified,
    })
}

unsafe extern "C" {
    fn _NSGetEnviron() -> *mut *mut *mut libc::c_char;
}
fn environment_names() -> Result<Vec<std::ffi::OsString>, Error> {
    use std::os::unix::ffi::OsStringExt;
    let mut names = Vec::new();
    // SAFETY: this CLI performs dispatch on its main thread with no concurrent
    // environment mutation. Inspect only name bytes before '='; never read values.
    unsafe {
        let root = _NSGetEnviron();
        if root.is_null() || (*root).is_null() {
            return Err(Error::AdmissionChanged);
        }
        let entries = *root;
        for index in 0..4096 {
            let entry = *entries.add(index);
            if entry.is_null() {
                return Ok(names);
            }
            let mut name = Vec::new();
            let mut complete = false;
            for offset in 0..4096 {
                let byte = *entry.add(offset) as u8;
                if byte == b'=' {
                    complete = true;
                    break;
                }
                if byte == 0 {
                    return Err(Error::AdmissionChanged);
                }
                name.push(byte);
            }
            if !complete || name.is_empty() {
                return Err(Error::AdmissionChanged);
            }
            names.push(std::ffi::OsString::from_vec(name));
        }
    }
    Err(Error::AdmissionChanged)
}
fn launch(
    target: &ValidatedDesktopTarget,
    deadline: Instant,
    revalidate: &mut impl FnMut() -> Result<(), Error>,
) -> Result<(), Error> {
    use std::process::Stdio;
    require_open_environment()?;
    let names = environment_names()?;
    let mut command = crate::desktop::open_command(crate::desktop::open_arguments(target)?, names);
    command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    // System executable validation is separate from the retained vendor target.
    let (_, open_identity) =
        platform::system_executable(Path::new("/usr/bin/open"), &target.snapshot.root.path)?;
    let (resolved, current_identity) =
        platform::system_executable(Path::new("/usr/bin/open"), &target.snapshot.root.path)?;
    if open_identity != current_identity {
        return Err(Error::AdmissionChanged);
    }
    let open_file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
        .open(&resolved)
        .map_err(|_| Error::AdmissionChanged)?;
    let meta = open_file.metadata().map_err(|_| Error::AdmissionChanged)?;
    if open_identity
        != (platform::FileIdentity::Unix {
            dev: meta.dev(),
            ino: meta.ino(),
        })
    {
        return Err(Error::AdmissionChanged);
    }
    target.recheck()?;
    // An instance that appeared meanwhile is never joined by a second copy.
    if inspect(target).map_err(|_| refused(target))?.is_some() {
        return Err(refused(target));
    }
    if Instant::now() >= deadline {
        return Err(Error::AdmissionChanged);
    }
    revalidate()?;
    if Instant::now() >= deadline {
        return Err(Error::AdmissionChanged);
    }
    let mut child = command.spawn().map_err(|_| Error::AdmissionChanged)?;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                return if status.success() {
                    Ok(())
                } else {
                    Err(Error::AdmissionChanged)
                };
            }
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(10)),
            _ => {
                // Only our unreaped /usr/bin/open child can be terminated; never the vendor app.
                let _ = child.kill();
                let _ = child.wait();
                return Err(Error::AdmissionChanged);
            }
        }
    }
}

// macOS 13 introduced open --env; never fall back to an inherited LaunchServices environment.
fn require_open_environment() -> Result<(), Error> {
    let mut version = [0u8; 64];
    let mut length = version.len();
    // SAFETY: bounded output buffer and valid size pointer; this queries OS metadata only.
    let status = unsafe {
        libc::sysctlbyname(
            c"kern.osproductversion".as_ptr(),
            version.as_mut_ptr().cast(),
            &mut length,
            std::ptr::null_mut(),
            0,
        )
    };
    if status != 0
        || length == 0
        || length > version.len()
        || version[length - 1] != 0
        || !crate::desktop::supports_open_environment(&version[..length - 1])
    {
        return Err(Error::QualificationPending);
    }
    Ok(())
}
