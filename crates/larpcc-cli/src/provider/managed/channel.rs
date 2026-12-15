//! Fixed vendor endpoints and the trusted metadata that names each artifact's digest.
//! See docs/stages/27-managed-install.md for the cited vendor documentation.
use super::{InstallError, fetch};
use crate::registry::Provider;
use serde_json::Value;

/// Claude Code's native-installer release base (`DOWNLOAD_BASE_URL` in claude.ai/install.sh).
const CLAUDE_BASE: &str = "https://downloads.claude.ai/claude-code-releases";
const GITHUB_API: &str = "https://api.github.com";
const GITHUB: &str = "https://github.com";

pub(super) enum Archive {
    /// The artifact is the executable itself.
    Raw,
    /// A gzip tar holding the executable at this member name.
    TarGz { member: String },
}

pub(super) struct Release {
    pub version: String,
    pub url: String,
    pub sha256: [u8; 32],
    pub size: Option<u64>,
    pub archive: Archive,
    pub prerelease: bool,
}

fn claude_base() -> String {
    fetch::synthetic_origin().map_or(CLAUDE_BASE.into(), |o| format!("{o}/claude-code-releases"))
}
fn api() -> String {
    fetch::synthetic_origin().unwrap_or_else(|| GITHUB_API.into())
}
fn github() -> String {
    fetch::synthetic_origin().unwrap_or_else(|| GITHUB.into())
}

/// Hosts a user may see contacted, for consent text and docs.
pub(super) fn hosts(provider: Provider) -> &'static str {
    match provider {
        Provider::Claude => "downloads.claude.ai (Anthropic's Claude Code releases)",
        Provider::Codex => {
            "api.github.com and github.com (openai/codex releases; downloads redirect to GitHub's release asset host)"
        }
    }
}

/// The vendor's own platform name for this machine, or None when unsupported.
pub(super) fn platform(provider: Provider) -> Option<String> {
    let (os, arch) = (std::env::consts::OS, std::env::consts::ARCH);
    Some(match provider {
        Provider::Claude => {
            let os = match os {
                "macos" => "darwin",
                "linux" => "linux",
                _ => return None,
            };
            let arch = match arch {
                "x86_64" => "x64",
                "aarch64" => "arm64",
                _ => return None,
            };
            let musl = os == "linux" && musl();
            format!("{os}-{arch}{}", if musl { "-musl" } else { "" })
        }
        Provider::Codex => {
            let arch = match arch {
                "x86_64" | "aarch64" => arch,
                _ => return None,
            };
            match os {
                "macos" => format!("{arch}-apple-darwin"),
                "linux" => format!("{arch}-unknown-linux-musl"),
                _ => return None,
            }
        }
    })
}

fn musl() -> bool {
    std::fs::read_dir("/lib").is_ok_and(|entries| {
        entries.flatten().any(|e| {
            e.file_name()
                .to_str()
                .is_some_and(|n| n.starts_with("ld-musl-") || n.starts_with("libc.musl-"))
        })
    })
}

pub(super) fn valid_version(v: &str) -> bool {
    let (core, pre) = v.split_once('-').map_or((v, None), |(c, p)| (c, Some(p)));
    let parts: Vec<&str> = core.split('.').collect();
    v.len() <= 64
        && parts.len() == 3
        && parts
            .iter()
            .all(|p| !p.is_empty() && p.len() <= 9 && p.bytes().all(|b| b.is_ascii_digit()))
        && pre.is_none_or(|p| {
            !p.is_empty()
                && p.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'-')
                && !p.starts_with(['.', '-'])
        })
}

/// Orders versions numerically; a prerelease sorts before its release.
pub(super) fn version_key(v: &str) -> (u64, u64, u64, bool, String) {
    let (core, pre) = v.split_once('-').map_or((v, ""), |(c, p)| (c, p));
    let mut n = core.split('.').map(|p| p.parse::<u64>().unwrap_or(0));
    (
        n.next().unwrap_or(0),
        n.next().unwrap_or(0),
        n.next().unwrap_or(0),
        pre.is_empty(),
        pre.to_owned(),
    )
}

fn json(bytes: &[u8]) -> Result<Value, InstallError> {
    serde_json::from_slice(bytes).map_err(|_| InstallError::BadMetadata)
}

pub(super) fn hex32(value: &str) -> Option<[u8; 32]> {
    if value.len() != 64 {
        return None;
    }
    let mut out = [0; 32];
    for (i, chunk) in value.as_bytes().chunks(2).enumerate() {
        out[i] = u8::from_str_radix(std::str::from_utf8(chunk).ok()?, 16).ok()?;
    }
    Some(out)
}

/// The channel pointers this provider publishes, newest first, as (channel, version).
/// With `all` false only the stable pointer is read.
pub(super) fn channels(
    provider: Provider,
    all: bool,
) -> Result<Vec<(&'static str, String)>, InstallError> {
    let mut out = Vec::new();
    match provider {
        Provider::Claude => {
            for channel in if all {
                &["stable", "latest"][..]
            } else {
                &["stable"][..]
            } {
                let bytes = fetch::metadata(&format!("{}/{channel}", claude_base()))?;
                let version = String::from_utf8(bytes)
                    .map_err(|_| InstallError::BadMetadata)?
                    .trim()
                    .to_owned();
                if !valid_version(&version) {
                    return Err(InstallError::BadMetadata);
                }
                out.push((*channel, version));
            }
        }
        Provider::Codex => {
            let value = json(&fetch::metadata(&format!(
                "{}/repos/openai/codex/releases/latest",
                api()
            ))?)?;
            let version = codex_version(&value)?;
            out.push(("stable", version));
        }
    }
    Ok(out)
}

fn codex_version(release: &Value) -> Result<String, InstallError> {
    release["tag_name"]
        .as_str()
        .and_then(|t| t.strip_prefix("rust-v"))
        .filter(|v| valid_version(v))
        .map(str::to_owned)
        .ok_or(InstallError::BadMetadata)
}

/// Fetches the vendor's metadata for one exact version and platform.
pub(super) fn release(
    provider: Provider,
    version: &str,
    platform: &str,
) -> Result<Release, InstallError> {
    match provider {
        Provider::Claude => {
            let base = claude_base();
            let manifest = json(&fetch::metadata(&format!(
                "{base}/{version}/manifest.json"
            ))?)?;
            if manifest["version"].as_str() != Some(version) {
                return Err(InstallError::BadMetadata);
            }
            let entry = &manifest["platforms"][platform];
            if entry.is_null() {
                return Err(InstallError::NotPublished);
            }
            if entry["binary"].as_str().is_some_and(|b| b != "claude") {
                return Err(InstallError::BadMetadata);
            }
            let sha256 = entry["checksum"]
                .as_str()
                .and_then(hex32)
                .ok_or(InstallError::BadMetadata)?;
            Ok(Release {
                version: version.into(),
                url: format!("{base}/{version}/{platform}/claude"),
                sha256,
                size: entry["size"].as_u64(),
                archive: Archive::Raw,
                prerelease: false,
            })
        }
        Provider::Codex => {
            let tag = format!("rust-v{version}");
            let value = json(&fetch::metadata(&format!(
                "{}/repos/openai/codex/releases/tags/{tag}",
                api()
            ))?)?;
            if value["tag_name"].as_str() != Some(tag.as_str()) {
                return Err(InstallError::BadMetadata);
            }
            let name = format!("codex-{platform}.tar.gz");
            let asset = value["assets"]
                .as_array()
                .into_iter()
                .flatten()
                .find(|a| a["name"].as_str() == Some(name.as_str()))
                .ok_or(InstallError::NotPublished)?;
            // The download must stay on the vendor's own release path.
            let url = format!("{}/openai/codex/releases/download/{tag}/{name}", github());
            if asset["browser_download_url"].as_str() != Some(url.as_str()) {
                return Err(InstallError::BadMetadata);
            }
            // Older releases predate GitHub's asset digests: nothing to verify against.
            let sha256 = match asset["digest"].as_str() {
                None => return Err(InstallError::NoDigest),
                Some(d) => d
                    .strip_prefix("sha256:")
                    .and_then(hex32)
                    .ok_or(InstallError::BadMetadata)?,
            };
            Ok(Release {
                version: version.into(),
                url,
                sha256,
                size: asset["size"].as_u64(),
                archive: Archive::TarGz {
                    member: format!("codex-{platform}"),
                },
                prerelease: value["prerelease"].as_bool().unwrap_or(false),
            })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn versions_are_strict_and_ordered() {
        for ok in ["2.1.3", "0.46.0", "0.47.0-alpha.1", "10.0.0-rc-2"] {
            assert!(valid_version(ok), "{ok}");
        }
        for bad in [
            "",
            "1.2",
            "1.2.3.4",
            "v1.2.3",
            "1.2.3-",
            "1.2.3/../x",
            "1..3",
            "1.2.3-.a",
            "1.2.3 ",
        ] {
            assert!(!valid_version(bad), "{bad}");
        }
        let mut v = vec!["0.47.0", "0.47.0-alpha.1", "0.100.0", "0.9.9"];
        v.sort_by_key(|v| version_key(v));
        assert_eq!(v, ["0.9.9", "0.47.0-alpha.1", "0.47.0", "0.100.0"]);
    }
    #[test]
    fn digests_parse_only_full_hex() {
        assert!(hex32(&"ab".repeat(32)).is_some());
        assert!(hex32(&"ab".repeat(31)).is_none());
        assert!(hex32(&"zz".repeat(32)).is_none());
    }
    #[test]
    fn platform_names_follow_the_vendor_scheme() {
        if let Some(p) = platform(Provider::Claude) {
            assert!(p.starts_with("linux-") || p.starts_with("darwin-"));
        }
        if let Some(p) = platform(Provider::Codex) {
            assert!(p.ends_with("-unknown-linux-musl") || p.ends_with("-apple-darwin"));
        }
    }
}
