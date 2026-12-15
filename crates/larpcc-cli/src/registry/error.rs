use super::{DirStatus, ProfileName, Provider};
use std::{fmt, io, path::PathBuf};
#[derive(Debug)]
#[allow(
    dead_code,
    reason = "The shared catalog includes synthetic-only and OS-specific errors, never reachable from ordinary run."
)]
pub enum Error {
    UsagePlanLabel,
    InvalidProfileExtras,
    ProfileExtrasWrite(Box<Error>),
    UnverifiedProfileHelpers,
    UsageUnsupported,
    StatuslineExists,
    StatuslineUnverifiable,
    LiveDisabled,
    UsageMode,
    UsageInterval,
    UsageRemoteUnsupported,
    UsageConfirmation,
    UnverifiedConfirmation,
    Conflict,
    ImportNotFound,
    ImportUnsupported,
    ImportChanged,
    ImportDuplicate,
    ImportPlatform,
    HostNotFound,
    CatalogDeadline,
    CatalogCancelled,
    Drift,
    SkillNotFound,
    AliasNotFound,
    /// Alias launcher, receipt or mapping ownership cannot be established.
    AliasInvalid,
    AliasImageUnverified,
    ForbiddenSource,
    McpNotFound,
    McpInvalid,
    SecretLiteral,
    SecretReference,
    Unsupported,
    InvalidVersionLabel,
    RecoveryRequired,
    ManagedMode {
        path: PathBuf,
        mode: u32,
        directory: bool,
    },
    QualificationPending,
    ArtifactInvalid,
    NamespaceUnverified,
    AuthBusy,
    /// Stage 29b (D75): Claude.app for this profile is in an unclear state.
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    DesktopUnclear,
    AdmissionChanged,
    ConfirmationRequired,
    ConfirmationDeclined,

    AlreadyBound {
        provider: Provider,
        old: PathBuf,
    },
    Unbound {
        provider: Provider,
    },
    InvalidExecutable {
        provider: Provider,
        path: PathBuf,
        reason: String,
    },
    HomeUnavailable {
        name: ProfileName,
        status: DirStatus,
    },
    EnvConflict {
        names: Vec<String>,
    },
    ArgConflict {
        label: &'static str,
    },
    Launch {
        path: PathBuf,
        source: io::Error,
    },
    Console {
        action: &'static str,
        source: io::Error,
    },
    Wait {
        source: io::Error,
        cleanup_failed: bool,
    },
    NoDataDir,
    InvalidRoot {
        path: PathBuf,
        reason: String,
    },
    Unsafe {
        path: PathBuf,
        reason: String,
    },
    Corrupt {
        path: PathBuf,
        reason: String,
    },
    NewerSchema {
        path: PathBuf,
        found: u64,
    },
    NotFound {
        name: ProfileName,
    },
    ExternalProfile {
        name: ProfileName,
    },
    DefaultHomeMissing {
        provider: Provider,
    },
    HomeNotOwned {
        provider: Provider,
    },
    UnsafeHome {
        provider: Provider,
        reason: &'static str,
    },
    NameTaken {
        name: ProfileName,
    },
    Busy {
        path: PathBuf,
    },
    TooLarge,
    Exhausted,
    /// Stage 27 managed provider installs.
    Install(crate::provider::managed::InstallError),
    Io {
        action: &'static str,
        path: PathBuf,
        source: io::Error,
    },
}
impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::LiveDisabled => f.write_str("LIVE usage is unavailable in this build"),
            Self::ProfileExtrasWrite(error) => error.fmt(f),
            Self::InvalidProfileExtras => f.write_str("provide a valid profile label or launch arguments, or use --clear"),
            Self::UnverifiedProfileHelpers => f.write_str("installed alias launchers or usage capture hooks require verified compatibility with registry v4"),
            Self::UsagePlanLabel => f.write_str("provide a valid plan label or --clear"),
            Self::Install(e) => write!(f, "{e}"),
            Self::UsageUnsupported => f.write_str("only Claude supports statusLine capture"),
            Self::StatuslineExists => f.write_str("this profile already has its own statusLine"),
            Self::StatuslineUnverifiable => {
                f.write_str("could not confirm that this profile has no statusLine")
            }
            Self::UsageMode => f.write_str("inherit requires --profile"),
            Self::UsageInterval => {
                f.write_str("the refresh interval must be off or 300–86400 seconds")
            }
            Self::UsageRemoteUnsupported => {
                f.write_str("this usage operation is unavailable on remote requests")
            }
            Self::UsageConfirmation => {
                f.write_str("enabling LIVE usage requires --acknowledge-risk")
            }
            Self::UnverifiedConfirmation => {
                f.write_str("turning on unverified launch requires --yes")
            }
            Self::InvalidVersionLabel => {
                f.write_str("recorded version label is invalid or exceeds 128 bytes")
            }
            Self::ForbiddenSource => {
                f.write_str("skill sources inside managed or vendor homes are forbidden")
            }
            Self::Drift => f.write_str("owned skills content or filesystem identity has drifted"),
            Self::SkillNotFound => f.write_str("skill was not found"),
            Self::McpNotFound => f.write_str("MCP server was not found"),
            Self::McpInvalid => f.write_str("MCP definition input is invalid"),
            Self::SecretLiteral => {
                f.write_str("MCP input looks like a literal value; only references are accepted")
            }
            Self::SecretReference => {
                f.write_str("MCP reference is missing, invalid or unsupported")
            }
            Self::Unsupported => f.write_str("MCP transport or adapter is unsupported"),
            Self::AliasNotFound => f.write_str("alias was not found"),
            Self::AliasInvalid => {
                f.write_str("alias launcher, receipt or mapping cannot be verified")
            }
            Self::AliasImageUnverified => {
                f.write_str("cannot verify the loaded Larp image for alias creation")
            }
            Self::Conflict => f.write_str("registry revision or references conflict"),
            Self::ImportNotFound => f.write_str("a selected ID is not in the current scan; scan again"),
            Self::ImportUnsupported => f.write_str("a selected item cannot be imported; scan again to see why"),
            Self::ImportChanged => f.write_str("Larp CC already has a different entry with this name; remove it first"),
            Self::ImportDuplicate => f.write_str("two selected IDs have the same name but different content; pick one"),
            Self::ImportPlatform => f.write_str("importing is supported on macOS and Linux"),
            Self::HostNotFound => f.write_str("SSH host was not found"),
            Self::CatalogCancelled => f.write_str("catalog preparation was cancelled"),
            Self::CatalogDeadline => f.write_str("catalog preparation exceeded its deadline"),
            Self::RecoveryRequired => {
                f.write_str("explicit profile migration or recovery is required")
            }
            Self::ManagedMode { path, mode, .. } => write!(
                f,
                "unsafe data path {}: has mode {mode:04o}; group and other access must be removed",
                crate::registry::display::path(path)
            ),
            Self::QualificationPending => {
                f.write_str("provider operation is disabled for this combination")
            }
            Self::ArtifactInvalid => f.write_str("provider installation qualification is invalid"),
            Self::NamespaceUnverified => {
                f.write_str("profile subscription namespace cannot be qualified")
            }
            Self::AuthBusy => f.write_str("profile authentication operation is busy"),
            Self::DesktopUnclear => {
                f.write_str("Claude.app for this profile is in an unclear state")
            }
            Self::AdmissionChanged => f.write_str("launch context changed during admission"),
            Self::ConfirmationRequired => {
                f.write_str("authentication operation requires confirmation")
            }
            Self::ConfirmationDeclined => f.write_str("authentication operation cancelled"),
            Self::AlreadyBound { provider, .. } => {
                write!(f, "refusing to rebind {provider} without --replace")
            }
            Self::Unbound { provider } => write!(f, "no executable bound for {provider}"),
            Self::InvalidExecutable {
                provider,
                path,
                reason,
            } => write!(
                f,
                "invalid {provider} executable {}: {reason}",
                crate::registry::display::path(path)
            ),
            Self::HomeUnavailable { name, status } => write!(
                f,
                "state directory for profile {name} is {}",
                match status {
                    DirStatus::Missing => "missing".into(),
                    DirStatus::Unsafe(r) => format!("unsafe: {r}"),
                    DirStatus::Ok => "ok".into(),
                }
            ),
            Self::EnvConflict { names } => {
                write!(f, "conflicting environment variables: {}", names.join(", "))
            }
            Self::ArgConflict { label } => write!(f, "unsupported launch argument: {label}"),
            Self::Launch { path, source } => {
                write!(
                    f,
                    "cannot launch {}: {source}",
                    crate::registry::display::path(path)
                )
            }
            Self::Console { action, source } => write!(f, "cannot {action}: {source}"),
            Self::Wait { source, .. } => write!(f, "cannot wait for provider: {source}"),
            Self::NoDataDir => f.write_str("cannot determine the data directory"),
            Self::InvalidRoot { path, reason } => {
                write!(
                    f,
                    "invalid data directory {}: {reason}",
                    crate::registry::display::path(path)
                )
            }
            Self::Unsafe { path, reason } => {
                write!(
                    f,
                    "unsafe data path {}: {reason}",
                    crate::registry::display::path(path)
                )
            }
            Self::Corrupt { path, reason } => {
                write!(
                    f,
                    "registry {} is invalid: {reason}",
                    crate::registry::display::path(path)
                )
            }
            Self::NewerSchema { path, found } => write!(
                f,
                "registry {} uses schema version {found}; this Larp CC supports version 5",
                crate::registry::display::path(path)
            ),
            Self::NotFound { name } => write!(f, "no profile named {name}"),
            Self::HomeNotOwned { provider } => {
                write!(f, "the {provider} default home is owned by another user")
            }
            Self::UnsafeHome { provider, reason } => {
                write!(f, "the {provider} default home cannot be adopted ({reason})")
            }
            Self::DefaultHomeMissing { provider } => {
                write!(f, "no existing {provider} default home was found")
            }
            Self::ExternalProfile { name } => write!(
                f,
                "profile {name} is an adopted external profile; Larp CC never modifies its home"
            ),
            Self::NameTaken { name } => write!(f, "a profile named {name} already exists"),
            Self::Busy { path } => write!(
                f,
                "registry is locked by another Larp CC process ({})",
                crate::registry::display::path(path)
            ),
            Self::TooLarge => f.write_str("prospective registry exceeds 1 MiB"),
            Self::Exhausted => f.write_str("registry counters are exhausted"),
            Self::Io {
                action,
                path,
                source,
            } => write!(
                f,
                "cannot {action} {}: {source}",
                crate::registry::display::path(path)
            ),
        }
    }
}
impl std::error::Error for Error {}
impl Error {
    pub fn hint(&self) -> Option<String> {
        Some(match self {
            Self::Install(e) => return e.hint(),
            Self::QualificationPending => {
                "review the documented qualification matrix".into()
            }
            Self::ArtifactInvalid => "use an already reviewed official artifact".into(),
            Self::NamespaceUnverified => "review the supported backend and native policy conditions".into(),
            Self::AuthBusy => "quiesce the selected profile before retrying".into(),
            Self::DesktopUnclear => "quit it and try again".into(),
            Self::AdmissionChanged => "retry after metadata changes have finished".into(),
            Self::ConfirmationRequired => "use a terminal or explicitly pass --yes".into(),
            Self::ConfirmationDeclined => return None,
            Self::AlreadyBound { old, .. } => {
                format!("currently bound to {}", crate::registry::display::path(old))
            }
            Self::Unbound { provider } => {
                format!("run 'larp cc provider bind {provider} <ABSOLUTE_PATH>'")
            }
            Self::InvalidExecutable { .. } => {
                "bind a supported absolute native executable path".into()
            }
            Self::HomeUnavailable { name, .. } => format!(
                "inspect it with 'larp cc profile show {name}'; Larp CC will not recreate it"
            ),
            Self::EnvConflict { .. } => "remove these overrides before launch".into(),
            Self::ArgConflict { .. } => {
                "the argument form has not been admitted by the launch policy".into()
            }
            Self::Launch { .. } => "check the native executable and its access permissions".into(),
            Self::Wait {cleanup_failed,..} => if *cleanup_failed {"the direct child may require manual cleanup; cleanup failed; the direct child may still be running"} else {"the direct child may require manual cleanup"}.into(),
            Self::NoDataDir | Self::InvalidRoot { .. } => {
                "set LARPCC_HOME to an absolute path".into()
            }
            Self::ManagedMode {
                path, directory, ..
            } => format!(
                "run: chmod {} {}",
                if *directory { "700" } else { "600" },
                crate::registry::display::path(path)
            ),
            Self::Unsafe { reason, .. } if reason == "has an extended ACL that grants access" => "remove the extended ACL manually after reviewing it".into(),
            #[cfg(windows)]
            Self::Unsafe { .. } => "use a private data root under trusted parents; review existing permissions manually; Larp CC will not repair or copy provider state".into(),
            #[cfg(not(windows))]
            Self::Unsafe { .. } => "fix or move it, or set LARPCC_HOME to another directory".into(),
            Self::Corrupt { path, .. } => format!(
                "Larp CC did not modify it; move it aside to start an empty registry (state directories under {} are not touched)",
                crate::registry::display::path(&path.parent()?.join("profiles"))
            ),
            Self::NewerSchema { .. } => "upgrade Larp CC; the file was not modified".into(),
            Self::NotFound { .. } => "run 'larp cc profile list'".into(),
            Self::ExternalProfile { name } => format!(
                "use the provider directly, or 'larp cc profile forget {name} --yes' to drop only the record"
            ),
            Self::AliasNotFound => "run 'larp cc alias list'".into(),
            Self::AliasInvalid => "run standard larp; restore the original alias files before retrying. For pending recovery or files you cannot restore, see Manual alias recovery in the Stage 05 guide".into(),
            Self::Busy { .. } => "retry when the other command finishes".into(),
            Self::TooLarge => "forget unused profiles or use a separate data root".into(),
            Self::Io {
                action: "create directory",
                source,
                ..
            } if source.kind() == io::ErrorKind::NotFound => {
                "choose a data root under an existing parent directory".into()
            }
            Self::Io {
                action: "sync",
                source,
                ..
            } if source.to_string().starts_with("the change was applied") => {
                "the change was applied but may not be durable; run 'larp cc profile list'".into()
            }
            _ => return None,
        })
    }
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NameError {
    Invalid { input: String },
    Reserved { input: String },
}
impl fmt::Display for NameError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Invalid { input } => write!(
                f,
                "invalid profile name {input:?}: use 1-32 characters from a-z, 0-9, '-' and '_', starting with a letter"
            ),
            Self::Reserved { input } => {
                write!(f, "invalid profile name {input:?}: reserved on Windows")
            }
        }
    }
}
impl std::error::Error for NameError {}

#[cfg(test)]
mod stage2_fixtures {
    use super::*;
    #[test]
    fn stage3_operation_error_literals() {
        for (error, message, hint) in [
            (
                Error::ArtifactInvalid,
                "provider installation qualification is invalid",
                Some("use an already reviewed official artifact"),
            ),
            (
                Error::NamespaceUnverified,
                "profile subscription namespace cannot be qualified",
                Some("review the supported backend and native policy conditions"),
            ),
            (
                Error::AuthBusy,
                "profile authentication operation is busy",
                Some("quiesce the selected profile before retrying"),
            ),
            (
                Error::AdmissionChanged,
                "launch context changed during admission",
                Some("retry after metadata changes have finished"),
            ),
            (
                Error::ConfirmationRequired,
                "authentication operation requires confirmation",
                Some("use a terminal or explicitly pass --yes"),
            ),
            (
                Error::ConfirmationDeclined,
                "authentication operation cancelled",
                None,
            ),
        ] {
            assert_eq!(error.to_string(), message);
            assert_eq!(error.hint().as_deref(), hint);
        }
    }
    #[test]
    fn fixed_launch_errors_do_not_echo_supplied_values() {
        let cases = [
            (
                Error::QualificationPending,
                "provider operation is disabled for this combination",
                Some("review the documented qualification matrix"),
            ),
            (
                Error::AlreadyBound {
                    provider: Provider::Codex,
                    old: "/native/codex".into(),
                },
                "refusing to rebind codex without --replace",
                Some("currently bound to /native/codex"),
            ),
            (
                Error::Unbound {
                    provider: Provider::Claude,
                },
                "no executable bound for claude",
                Some("run 'larp cc provider bind claude <ABSOLUTE_PATH>'"),
            ),
            (
                Error::EnvConflict {
                    names: vec!["CODEX_HOME".into()],
                },
                "conflicting environment variables: CODEX_HOME",
                Some("remove these overrides before launch"),
            ),
            (
                Error::ArgConflict {
                    label: "argument syntax",
                },
                "unsupported launch argument: argument syntax",
                Some("the argument form has not been admitted by the launch policy"),
            ),
        ];
        for (error, message, hint) in cases {
            assert_eq!(error.to_string(), message);
            assert_eq!(error.hint().as_deref(), hint);
        }
    }
}

#[cfg(test)]
mod wait_fixtures {
    use super::*;
    #[test]
    fn wait_source_and_cleanup_state_have_independent_rendering() {
        for cleanup_failed in [false, true] {
            let error = Error::Wait {
                source: io::Error::other("synthetic wait failure"),
                cleanup_failed,
            };
            assert_eq!(
                error.to_string(),
                "cannot wait for provider: synthetic wait failure"
            );
            assert_eq!(
                error.hint().unwrap(),
                if cleanup_failed {
                    "the direct child may require manual cleanup; cleanup failed; the direct child may still be running"
                } else {
                    "the direct child may require manual cleanup"
                }
            );
        }
    }
}
