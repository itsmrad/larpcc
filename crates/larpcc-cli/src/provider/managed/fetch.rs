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
pub(super) const ARTIFACT_CAP: u64 = 512 * 1024 * 1024;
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
pub(super) const ARTIFACT: Limits = Limits {
    cap: ARTIFACT_CAP,
    max_time: Duration::from_secs(30 * 60),
};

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

/// Downloads `url` into the new file `out`, calling `progress(received)` while it runs.
pub(super) fn download(
    url: &str,
    out: &Path,
    limits: &Limits,
    mut progress: impl FnMut(u64),
) -> Result<u64, InstallError> {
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
        .args(["--silent", "--show-error", "--globoff"])
        .args(["--user-agent", "larpcc"])
        .args(["--connect-timeout", "20"])
        .args(["--speed-limit", "1024", "--speed-time", "60"])
        .arg("--max-time")
        .arg(limits.max_time.as_secs().to_string())
        .arg("--max-filesize")
        .arg(limits.cap.to_string())
        .args(["--write-out", "%{http_code}"])
        .arg("--output")
        .arg(out)
        .arg("--")
        .arg(url)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    for key in KEPT_ENV {
        if let Some(value) = std::env::var_os(key) {
            command.env(key, value);
        }
    }
    let host = host(url);
    let mut child = command.spawn().map_err(|_| InstallError::Tool("curl"))?;
    let deadline = Instant::now() + limits.max_time + Duration::from_secs(30);
    let status = loop {
        if let Some(status) = child.try_wait().map_err(|_| InstallError::Tool("curl"))? {
            break status;
        }
        if Instant::now() > deadline {
            let _ = child.kill();
            let _ = child.wait();
            return Err(InstallError::Network {
                host,
                reason: "timed out",
            });
        }
        if let Ok(meta) = std::fs::metadata(out) {
            progress(meta.len());
        }
        std::thread::sleep(Duration::from_millis(200));
    };
    let mut code = String::new();
    if let Some(stdout) = child.stdout.take() {
        use std::io::Read;
        let _ = stdout.take(16).read_to_string(&mut code);
    }
    let http: u16 = code.trim().parse().unwrap_or(0);
    let received = std::fs::metadata(out).map(|m| m.len()).unwrap_or(0);
    match status.code() {
        Some(0) if (200..300).contains(&http) => (),
        Some(0) if http == 404 => return Err(InstallError::NotPublished),
        Some(0) => {
            return Err(InstallError::Network {
                host,
                reason: "the server refused the request",
            });
        }
        Some(5..=7) => return Err(InstallError::Offline { host }),
        Some(28) => {
            return Err(InstallError::Network {
                host,
                reason: "timed out",
            });
        }
        Some(63) => return Err(InstallError::TooLarge),
        Some(18) => {
            return Err(InstallError::Network {
                host,
                reason: "the download ended early",
            });
        }
        Some(35 | 51 | 53 | 54 | 58 | 59 | 60 | 66 | 77 | 80 | 83 | 90 | 91) => {
            return Err(InstallError::Network {
                host,
                reason: "the TLS connection could not be verified",
            });
        }
        Some(1) => {
            return Err(InstallError::Network {
                host,
                reason: "the server redirected to a non-HTTPS address",
            });
        }
        _ => {
            return Err(InstallError::Network {
                host,
                reason: "the download failed",
            });
        }
    }
    if received > limits.cap {
        return Err(InstallError::TooLarge);
    }
    progress(received);
    Ok(received)
}

/// Fetches a small metadata document into memory through a private temporary file.
pub(super) fn metadata(url: &str, dir: &Path) -> Result<Vec<u8>, InstallError> {
    let path = dir.join(format!("metadata-{}.tmp", std::process::id()));
    let _ = std::fs::remove_file(&path);
    let result = download(url, &path, &METADATA, |_| {})
        .and_then(|_| std::fs::read(&path).map_err(|_| InstallError::Io("read metadata")));
    let _ = std::fs::remove_file(&path);
    result
}
