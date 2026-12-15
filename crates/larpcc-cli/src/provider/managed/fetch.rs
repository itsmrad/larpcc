//! The only network client in Larp CC: the system curl at a fixed path, run with
//! `-q` (no curlrc), HTTPS only (redirects too), a size cap and timeouts, and an
//! environment holding nothing but proxy and CA settings. No credentials are sent.
use super::InstallError;
use std::{
    path::Path,
    process::{Command, Stdio},
    time::{Duration, Instant},
};

pub(super) const METADATA_CAP: u64 = 1024 * 1024;
const ARTIFACT_CAP: u64 = 512 * 1024 * 1024;
const CURL: &[&str] = &["/usr/bin/curl"];
/// Passed through so corporate proxies and CA bundles keep working.
const KEPT_ENV: &[&str] = &[
    "HTTPS_PROXY",
    "https_proxy",
    "ALL_PROXY",
    "all_proxy",
    "NO_PROXY",
    "no_proxy",
    "SSL_CERT_FILE",
    "SSL_CERT_DIR",
    "CURL_CA_BUNDLE",
];

pub(super) struct Limits {
    pub cap: u64,
    pub max_time: Duration,
}
pub(super) const METADATA: Limits = Limits {
    cap: METADATA_CAP,
    max_time: Duration::from_secs(60),
};
pub(super) fn artifact() -> Limits {
    Limits {
        cap: artifact_cap(),
        max_time: Duration::from_secs(30 * 60),
    }
}

/// The artifact size cap. Test builds may lower it so the cap itself can be exercised.
pub(super) fn artifact_cap() -> u64 {
    #[cfg(feature = "synthetic-launch")]
    if let Some(cap) = std::env::var("LARPCC_SYNTHETIC_ARTIFACT_CAP")
        .ok()
        .and_then(|c| c.parse::<u64>().ok())
        .filter(|c| (1..ARTIFACT_CAP).contains(c))
    {
        return cap;
    }
    ARTIFACT_CAP
}

fn curl() -> Result<&'static str, InstallError> {
    CURL.iter()
        .copied()
        .find(|p| Path::new(p).is_file())
        .ok_or(InstallError::Tool("curl"))
}

/// Test builds may point every origin at a local fake server (plain HTTP on loopback).
pub(super) fn synthetic_origin() -> Option<String> {
    #[cfg(feature = "synthetic-launch")]
    if let Some(origin) = std::env::var("LARPCC_SYNTHETIC_DOWNLOAD_ORIGIN")
        .ok()
        .filter(|o| o.starts_with("http://127.0.0.1:"))
    {
        return Some(origin);
    }
    None
}

pub(super) fn host(url: &str) -> String {
    url.split("://")
        .nth(1)
        .and_then(|rest| rest.split('/').next())
        .unwrap_or_default()
        .to_owned()
}

/// Runs a helper (curl or tar) in its own process group so a terminal's SIGINT
/// reaches only larp, and on Linux has it killed if larp itself dies first.
#[cfg(unix)]
pub(super) fn isolate(command: &mut Command) {
    use std::os::unix::process::CommandExt;
    command.process_group(0);
    #[cfg(target_os = "linux")]
    {
        // SAFETY: getpid has no preconditions.
        let parent = unsafe { libc::getpid() };
        // SAFETY: the closure runs in the forked child before exec, calls only
        // async-signal-safe functions (prctl, getppid) and does not allocate.
        unsafe {
            command.pre_exec(move || {
                if libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL) != 0
                    || libc::getppid() != parent
                {
                    // The parent already exited: refuse to run orphaned.
                    return Err(std::io::Error::from_raw_os_error(libc::ESRCH));
                }
                Ok(())
            });
        }
    }
}
#[cfg(not(unix))]
pub(super) fn isolate(_command: &mut Command) {}

/// Kills the helper's whole process group and reaps it.
pub(super) fn kill(child: &mut std::process::Child) {
    #[cfg(unix)]
    if let Ok(pid) = libc::pid_t::try_from(child.id()) {
        // SAFETY: signals only the group this child leads (process_group(0)).
        unsafe { libc::kill(-pid, libc::SIGKILL) };
    }
    let _ = child.kill();
    let _ = child.wait();
}

/// True once SIGINT, SIGTERM or SIGHUP arrived while the install guard was held.
pub(super) fn cancelled() -> bool {
    crate::remote::cancel::requested()
}

/// The least time between two in-flight progress reports. Keeps the progress stream
/// small however long a slow download runs; the app caps that stream (stage 28).
pub(super) const PROGRESS_EVERY: Duration = Duration::from_secs(1);

/// `%{http_code}` is always exactly three digits.
const STATUS_LEN: u64 = 3;

enum Sink<'a> {
    File(&'a Path),
    Memory,
}

/// Downloads `url` into the new file `out`, calling `progress(received)` while it runs:
/// at most once per [`PROGRESS_EVERY`] and only when `received` changed, plus once at the end.
pub(super) fn download(
    url: &str,
    out: &Path,
    limits: &Limits,
    progress: impl FnMut(u64),
) -> Result<u64, InstallError> {
    transfer(url, Sink::File(out), limits, progress).map(|(n, _)| n)
}

/// Fetches a small metadata document straight into memory; no file is written.
pub(super) fn metadata(url: &str) -> Result<Vec<u8>, InstallError> {
    transfer(url, Sink::Memory, &METADATA, |_| {}).map(|(_, body)| body)
}

fn transfer(
    url: &str,
    sink: Sink<'_>,
    limits: &Limits,
    mut progress: impl FnMut(u64),
) -> Result<(u64, Vec<u8>), InstallError> {
    let proto = if synthetic_origin().is_some() {
        "=http,https"
    } else {
        "=https"
    };
    let mut command = Command::new(curl()?);
    command
        .env_clear()
        .arg("-q")
        .args(["--proto", proto, "--proto-redir", proto])
        .args(["--tlsv1.2", "--location", "--max-redirs", "5"])
        .args(["--silent", "--globoff"])
        .args(["--user-agent", "larpcc"])
        .args(["--connect-timeout", "20"])
        .args(["--speed-limit", "1024", "--speed-time", "60"])
        .arg("--max-time")
        .arg(limits.max_time.as_secs().to_string())
        .arg("--max-filesize")
        .arg(limits.cap.to_string())
        // The status is always three digits ("000" when there is none) and comes
        // last on stdout, after a metadata body. This works with any curl since 7.18.
        .args(["--write-out", "%{http_code}"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    if let Sink::File(out) = sink {
        command.arg("--output").arg(out);
    }
    command.arg("--").arg(url);
    for key in KEPT_ENV {
        if let Some(value) = std::env::var_os(key) {
            command.env(key, value);
        }
    }
    isolate(&mut command);
    let host = host(url);
    let mut child = command.spawn().map_err(|_| InstallError::Tool("curl"))?;
    let cap = limits.cap;
    let reader = child.stdout.take().map(|stdout| {
        std::thread::spawn(move || {
            use std::io::Read;
            let mut body = Vec::new();
            let _ = stdout.take(cap + 1 + STATUS_LEN).read_to_end(&mut body);
            body
        })
    });
    let deadline = Instant::now() + limits.max_time + Duration::from_secs(30);
    let mut reported: Option<(Instant, u64)> = None;
    let status = loop {
        if let Some(status) = child.try_wait().map_err(|_| InstallError::Tool("curl"))? {
            break status;
        }
        let received = match sink {
            Sink::File(out) => std::fs::metadata(out).map_or(0, |m| m.len()),
            Sink::Memory => 0,
        };
        let failure = if cancelled() {
            Some(InstallError::Cancelled)
        } else if received > cap {
            Some(InstallError::TooLarge)
        } else if Instant::now() > deadline {
            Some(InstallError::Network {
                host: host.clone(),
                reason: "timed out",
            })
        } else {
            None
        };
        if let Some(failure) = failure {
            kill(&mut child);
            if let Some(reader) = reader {
                let _ = reader.join();
            }
            return Err(failure);
        }
        if reported.is_none_or(|(at, n)| n != received && at.elapsed() >= PROGRESS_EVERY) {
            progress(received);
            reported = Some((Instant::now(), received));
        }
        std::thread::sleep(Duration::from_millis(100));
    };
    let mut body = reader
        .map(|r| r.join().unwrap_or_default())
        .unwrap_or_default();
    if cancelled() {
        return Err(InstallError::Cancelled);
    }
    if body.len() as u64 > cap + STATUS_LEN {
        return Err(InstallError::TooLarge);
    }
    let code = body.split_off(body.len().saturating_sub(STATUS_LEN as usize));
    let http: u16 = std::str::from_utf8(&code)
        .ok()
        .and_then(|c| c.parse().ok())
        .unwrap_or(0);
    let received = match sink {
        Sink::File(out) => std::fs::metadata(out).map_or(0, |m| m.len()),
        Sink::Memory => body.len() as u64,
    };
    if received > cap {
        return Err(InstallError::TooLarge);
    }
    let reason = match status.code() {
        Some(0) if (200..300).contains(&http) => None,
        Some(0) if http == 404 => return Err(InstallError::NotPublished),
        Some(0) => Some("the server refused the request"),
        Some(5..=7) => return Err(InstallError::Offline { host }),
        Some(63) => return Err(InstallError::TooLarge),
        Some(28) => Some("timed out"),
        Some(18) => Some("the download ended early"),
        Some(35 | 51 | 53 | 54 | 58 | 59 | 60 | 66 | 77 | 80 | 83 | 90 | 91) => {
            Some("the TLS connection could not be verified")
        }
        Some(1) => Some("the server redirected to a non-HTTPS address"),
        _ => Some("the download failed"),
    };
    if let Some(reason) = reason {
        return Err(InstallError::Network { host, reason });
    }
    progress(received);
    Ok((received, body))
}
