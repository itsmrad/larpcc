mod alias;
mod doctor;
mod extras;
mod json;
mod remote;
mod render;
mod shell_setup;
use crate::account::{self, StatusRow};
use crate::registry::usage::data::{cli as usage_cli, clock as usage_clock};
#[allow(unused_imports, reason = "the synthetic driver has its own entrypoint")]
pub use alias::gate;
#[cfg(feature = "synthetic-launch")]
#[allow(unused_imports, reason = "used by the nonpackaged synthetic driver")]
pub(crate) use alias::gate_with_rows;
use json::{execute_json, json_error, json_or_usage, json_success};

use crate::launch::admission::{self, Operation};
use crate::registry::{Error, ProfileName, Provider, Registry};
use clap::{Parser, Subcommand, builder::PossibleValuesParser};
use std::{
    io::{self, Write},
    process::ExitCode,
};

#[derive(Parser)]
#[command(
    name = "larp",
    bin_name = "larp",
    version,
    about = "Named Claude Code and Codex account profiles",
    arg_required_else_help = true,
    disable_help_subcommand = true
)]
struct Cli {
    /// Emit one local metadata JSON envelope
    #[arg(long, global = true)]
    json: bool,
    /// Refuse if the registry revision has changed
    #[arg(long, global = true, value_parser = parse_revision)]
    expected_revision: Option<u64>,
    /// Route a supported command to a configured SSH host
    #[arg(long, global = true, value_name = "NAME")]
    host: Option<ProfileName>,
    /// Refuse status if the profile identity has changed
    #[arg(long, global = true, hide = true, allow_hyphen_values = true)]
    expected_profile_id: Option<std::ffi::OsString>,
    /// Require a routing revision for remote status
    #[arg(long, global = true, hide = true, allow_hyphen_values = true)]
    expected_host_revision: Option<std::ffi::OsString>,
    #[arg(long, global = true, hide = true)]
    remote_request: bool,
    #[command(subcommand)]
    command: RootAction,
}

fn parse_revision(value: &str) -> Result<u64, &'static str> {
    if value.is_empty()
        || !value.bytes().all(|b| b.is_ascii_digit())
        || (value.len() > 1 && value.starts_with('0'))
    {
        return Err("expected a canonical decimal u64 revision");
    }
    value.parse().map_err(|_| "revision exceeds u64 range")
}

#[derive(Subcommand)]
enum RootAction {
    #[command(
        about = "Manage Claude Code and Codex profiles",
        arg_required_else_help = true,
        disable_help_subcommand = true,
        after_help = "Data directory: $LARPCC_HOME if set, otherwise $XDG_DATA_HOME/larpcc or ~/.local/share/larpcc (Linux), ~/Library/Application Support/larpcc (macOS), %LOCALAPPDATA%\\larpcc (Windows)."
    )]
    Cc {
        #[command(subcommand)]
        command: CcAction,
    },
}

#[derive(Subcommand)]
enum CcAction {
    /// Manage SSH hosts and machine catalogs
    Host {
        #[command(subcommand)]
        command: crate::remote::HostCommand,
    },
    /// Read LOCAL usage for one or all active profiles
    Usage(usage_cli::ReadUsage),
    /// Read or change usage and unverified-launch settings
    Settings {
        #[command(subcommand)]
        command: usage_cli::SettingsCommand,
    },
    /// Bind or open a verified desktop app (ChatGPT on macOS; Claude closed)
    #[command(arg_required_else_help = true, disable_help_subcommand = true)]
    App {
        #[command(subcommand)]
        command: AppCommand,
    },
    /// Manage explicit skill packages and per-profile sharing
    #[command(arg_required_else_help = true, disable_help_subcommand = true)]
    Skills {
        #[command(subcommand)]
        command: SkillsCommand,
    },
    /// Manage reference-only MCP definitions and per-profile switches
    #[command(arg_required_else_help = true, disable_help_subcommand = true)]
    Mcp {
        #[command(subcommand)]
        command: crate::share::mcp::cli::McpCommand,
    },
    #[command(
        about = "Manage native provider bindings",
        arg_required_else_help = true,
        disable_help_subcommand = true
    )]
    Provider {
        #[command(subcommand)]
        command: ProviderAction,
    },
    #[command(about = "Launch a profile (needs a qualification row or unverified launch)", after_help = admission::ROUTING_NOTICE)]
    Run {
        name: ProfileName,
        #[arg(last = true)]
        args: Vec<std::ffi::OsString>,
    },
    #[command(about = "Authenticate a profile", after_help = admission::AUTH_HELP)]
    Login {
        name: ProfileName,
        #[arg(long, help = "Confirm the authentication operation")]
        yes: bool,
    },
    #[command(about = "Show profile account status", after_help = STATUS_HELP)]
    Status {
        name: ProfileName,
        /// Show local metadata without running the provider
        #[arg(long)]
        no_account: bool,
    },
    #[command(about = "Log out a profile", after_help = admission::AUTH_HELP)]
    Logout {
        name: ProfileName,
        #[arg(long, help = "Confirm the authentication operation")]
        yes: bool,
    },
    #[command(
        about = "Manage profile records (no login, no provider launch)",
        arg_required_else_help = true,
        disable_help_subcommand = true
    )]
    Profile {
        #[command(subcommand)]
        command: ProfileAction,
    },
    /// Manage root-bound alias commands (see shell-setup for PATH)
    #[command(arg_required_else_help = true, disable_help_subcommand = true)]
    Alias {
        #[command(subcommand)]
        command: AliasCommand,
    },
    /// Add the alias commands folder to zsh's PATH
    ShellSetup {
        #[arg(value_parser = ["zsh"])]
        shell: String,
        /// Print the exact block without changing any file
        #[arg(long, required_unless_present = "apply", conflicts_with = "apply")]
        print: bool,
        /// Back up the rc file, then append the marked block once
        #[arg(long)]
        apply: bool,
        /// Confirm the rc file change
        #[arg(long)]
        yes: bool,
    },
    /// Report local metadata; --detect-versions runs a reviewed version-only probe
    Doctor {
        /// Profile name (all bindings when omitted)
        profile: Option<ProfileName>,
        /// Run the bounded version-only probe for each bound CLI executable
        #[arg(long)]
        detect_versions: bool,
    },
}

#[derive(Subcommand)]
enum AliasCommand {
    /// Install a Larp copy in the data directory's bin folder that launches PROFILE
    Add {
        /// Alias command name (profile-name grammar; `larp` and device names are reserved)
        #[arg(value_parser = ProfileName::parse_new)]
        name: ProfileName,
        /// Target profile; the alias follows its ID across renames
        profile: ProfileName,
        /// Open the profile's desktop app instead of running its CLI
        #[arg(long)]
        desktop: bool,
        /// Required for the names claude and codex; never overwrites an existing file
        #[arg(long)]
        shadow: bool,
        /// Atomically replace an existing alias of this name (any profile) or create it
        #[arg(long)]
        replace: bool,
    },
    /// List aliases
    List,
    /// Remove an alias after verifying its launcher and receipt
    Remove {
        /// Alias name
        name: ProfileName,
    },
    /// Atomically rename an alias; it keeps its profile and surface
    Rename {
        /// Current alias name
        old: ProfileName,
        /// New alias name (same rules as add)
        #[arg(value_parser = ProfileName::parse_new)]
        new: ProfileName,
        /// Required for the new names claude and codex; never overwrites an existing file
        #[arg(long)]
        shadow: bool,
    },
    /// Re-copy aliases left incompatible by a Larp update, one atomic step each
    Refresh,
}
impl AliasCommand {
    fn command(&self) -> &'static str {
        match self {
            Self::Add { .. } => "alias.add",
            Self::List => "alias.list",
            Self::Remove { .. } => "alias.remove",
            Self::Rename { .. } => "alias.rename",
            Self::Refresh => "alias.refresh",
        }
    }
    // Usage refusals precede every registry effect.
    fn usage(&self) -> Option<&'static str> {
        match self {
            Self::Add {
                name,
                shadow: false,
                ..
            }
            | Self::Rename {
                new: name,
                shadow: false,
                ..
            } if crate::aliases::shadow_required(name) => {
                Some("Aliases named claude or codex require --shadow.")
            }
            _ => None,
        }
    }
    fn execute(self, r: &Registry) -> Result<serde_json::Value, Error> {
        match self {
            Self::Add {
                name,
                profile,
                desktop,
                shadow,
                replace,
            } => {
                // An explicit shadow intends to precede a same-named command on PATH.
                let search_path = if shadow {
                    None
                } else {
                    std::env::var_os("PATH")
                };
                r.alias_add(
                    name,
                    &profile,
                    if desktop {
                        crate::registry::Surface::Desktop
                    } else {
                        crate::registry::Surface::Cli
                    },
                    search_path.as_deref(),
                    replace,
                )
            }
            Self::List => r.alias_list(),
            Self::Remove { name } => r.alias_remove(&name),
            Self::Rename { old, new, shadow } => {
                let search_path = if shadow {
                    None
                } else {
                    std::env::var_os("PATH")
                };
                r.alias_rename(&old, new, search_path.as_deref())
            }
            // Names that need --shadow skip the PATH check, as they did when added.
            Self::Refresh => r.alias_refresh(std::env::var_os("PATH").as_deref()),
        }
    }
}

#[derive(Subcommand)]
enum AppCommand {
    Bind {
        #[arg(value_parser = PossibleValuesParser::new(Provider::ALL.map(Provider::as_str)).try_map(|s| s.parse::<Provider>().map_err(|_| "invalid provider")))]
        provider: Provider,
        path: std::path::PathBuf,
        #[arg(long = "version", value_parser=crate::registry::parse_recorded_version)]
        recorded_version: Option<String>,
        #[arg(long)]
        replace: bool,
    },
    Open {
        name: ProfileName,
    },
}

#[derive(Clone, Subcommand)]
enum SkillsCommand {
    /// Copy one explicit package into the immutable managed store
    Add {
        path: std::path::PathBuf,
        #[arg(long, value_parser=ProfileName::parse_new)]
        name: ProfileName,
    },
    /// Remove a package after disabling all profile references
    Remove {
        name: ProfileName,
    },
    Enable {
        name: ProfileName,
        profile: ProfileName,
    },
    Disable {
        name: ProfileName,
        profile: ProfileName,
    },
    List,
    Matrix,
    /// Apply sharing changes or explicitly resume an interrupted transaction
    Sync,
    /// Scan for, or copy in, skills from existing Claude Code, Codex and skills.sh folders
    #[command(
        after_help = "Reads only <claude home>/skills, <codex home>/skills and ~/.agents/skills. Skills are copied into the managed store, never linked."
    )]
    Import {
        /// List importable skills instead of importing
        #[arg(long)]
        scan: bool,
        /// IDs from a scan
        ids: Vec<String>,
    },
}
impl SkillsCommand {
    fn action(&self) -> crate::registry::SkillsAction {
        self.clone().into_action()
    }
    fn into_action(self) -> crate::registry::SkillsAction {
        use crate::registry::SkillsAction as A;
        match self {
            Self::Add { path, name } => A::Add { source: path, name },
            Self::Remove { name } => A::Remove { name },
            Self::Enable { name, profile } => A::Switch {
                name,
                profile,
                enabled: true,
            },
            Self::Disable { name, profile } => A::Switch {
                name,
                profile,
                enabled: false,
            },
            Self::List => A::List,
            Self::Matrix => A::Matrix,
            Self::Sync => A::Sync,
            Self::Import { .. } => unreachable!("imports are dispatched before skills actions"),
        }
    }
}

#[derive(Subcommand)]
enum ProviderAction {
    /// Find provider installations for onboarding
    Detect {
        #[arg(long, value_parser = PossibleValuesParser::new(Provider::ALL.map(Provider::as_str)).try_map(|s| s.parse::<Provider>().map_err(|_| "invalid provider")))]
        provider: Option<Provider>,
    },
    #[command(about = "Bind an absolute native executable")]
    Bind {
        #[arg(value_parser = PossibleValuesParser::new(Provider::ALL.map(Provider::as_str)).try_map(|s| s.parse::<Provider>().map_err(|_| "invalid provider")))]
        provider: Provider,
        executable: std::path::PathBuf,
        #[arg(long, help = "Replace an existing provider binding")]
        replace: bool,
    },
    /// Install the provider's official CLI into Larp CC's data folder and bind it
    Install {
        #[arg(value_parser = PossibleValuesParser::new(Provider::ALL.map(Provider::as_str)).try_map(|s| s.parse::<Provider>().map_err(|_| "invalid provider")))]
        provider: Provider,
        /// Exact version (default: newest qualified, otherwise the vendor's stable version)
        #[arg(long, value_name = "VERSION", conflicts_with = "list_versions")]
        version: Option<String>,
        /// List qualified, installed and (with --yes) published versions instead of installing
        #[arg(long)]
        list_versions: bool,
        #[arg(
            long,
            help = "Replace an existing provider binding",
            conflicts_with = "list_versions"
        )]
        replace: bool,
        /// Allow the download from the vendor's official servers
        #[arg(long)]
        yes: bool,
        /// Report progress on stderr (NDJSON events with --json)
        #[arg(long)]
        progress: bool,
    },
    /// Remove Larp CC-managed provider versions (never the bound one)
    Uninstall {
        #[arg(value_parser = PossibleValuesParser::new(Provider::ALL.map(Provider::as_str)).try_map(|s| s.parse::<Provider>().map_err(|_| "invalid provider")))]
        provider: Provider,
        /// Managed version to remove
        #[arg(
            long,
            value_name = "VERSION",
            required_unless_present = "all",
            conflicts_with = "all"
        )]
        version: Option<String>,
        /// Remove every managed version except the bound one
        #[arg(long)]
        all: bool,
        /// Confirm the removal
        #[arg(long)]
        yes: bool,
    },
    #[command(about = "List provider bindings")]
    List,
    #[command(about = "Print identity and SHA-256 of the bound executable (runs nothing)")]
    Evidence {
        #[arg(value_parser = PossibleValuesParser::new(Provider::ALL.map(Provider::as_str)).try_map(|s| s.parse::<Provider>().map_err(|_| "invalid provider")))]
        provider: Provider,
    },
}

#[derive(Subcommand)]
enum ProfileAction {
    /// Set or clear a profile's display name
    DisplayName(extras::DisplayName),
    /// Set or clear a profile's default launch arguments
    LaunchArgs(extras::LaunchArgs),
    /// Set or clear a profile's usage plan label
    PlanLabel(usage_cli::PlanLabel),
    /// Enable or disable a profile surface (does not qualify native launch)
    Surface {
        name: ProfileName,
        #[arg(value_parser = ["cli", "desktop"])]
        surface: String,
        #[arg(value_parser = ["on", "off"])]
        enabled: String,
    },
    /// Register a profile and create its empty state directory
    Add {
        /// Profile name: 1-32 characters from a-z, 0-9, '-', '_', starting with a letter
        #[arg(value_parser = ProfileName::parse_new)]
        name: ProfileName,
        /// Provider this profile is for
        #[arg(long, value_name = "PROVIDER", value_parser = PossibleValuesParser::new(Provider::ALL.map(Provider::as_str)).try_map(|s| s.parse::<Provider>().map_err(|_| "invalid provider")))]
        provider: Provider,
    },
    /// Record an existing provider default home as an external profile (never modified)
    Adopt {
        /// Provider whose default home to adopt
        #[arg(required_unless_present = "all_detected", conflicts_with = "all_detected", value_parser = PossibleValuesParser::new(Provider::ALL.map(Provider::as_str)).try_map(|s| s.parse::<Provider>().map_err(|_| "invalid provider")))]
        provider: Option<Provider>,
        /// Profile name (default: claude-default or codex-default)
        #[arg(long, value_parser = ProfileName::parse_new, conflicts_with = "all_detected")]
        name: Option<ProfileName>,
        /// Adopt every detected default home that is not yet adopted
        #[arg(long)]
        all_detected: bool,
    },
    /// List profiles
    List,
    /// Show one profile
    Show {
        /// Profile name
        name: ProfileName,
        /// Inspect display name and default launch arguments with --json
        #[arg(long)]
        extras: bool,
    },
    /// Rename a profile; its ID and state directory do not change
    Rename {
        /// Profile name
        name: ProfileName,
        /// New profile name
        #[arg(value_parser = ProfileName::parse_new)]
        new_name: ProfileName,
    },
    /// Remove a profile from the registry; its state directory is kept
    Forget {
        /// Profile name
        name: ProfileName,
        /// Confirm removing the profile from the registry
        #[arg(long)]
        yes: bool,
    },
    /// Permanently delete a quiescent profile and its state directory
    Delete {
        name: ProfileName,
        #[arg(long)]
        yes: bool,
        #[arg(long)]
        logout: bool,
    },
    /// Resume an interrupted profile deletion after closing its sessions
    Recover {
        name: ProfileName,
        #[arg(long)]
        yes: bool,
    },
    /// Migrate eligible legacy profile homes to the current layout
    Migrate,
}

const KEYCHAIN_RETAINED: &str = "Keychain items and remote grants may remain.";
const STATUS_HELP: &str = "\
Profiles select native state, not a verified account, model or endpoint. Native project, configuration and administrator policy still apply. Provider restrictions remain possible.\n\
Quiesce relevant sessions before authentication changes. Refresh and logout may affect grants and integrations.\n\n\
Use --expected-profile-id ID to require the selected profile identity.\n\
Account details can appear in terminal scrollback and screenshots. Use --no-account to omit them.";

use clap::builder::TypedValueParser;

pub fn run() -> ExitCode {
    run_with_status_rows(account::ROWS)
}

#[cfg(windows)]
#[allow(dead_code, reason = "the synthetic driver has its own startup")]
pub fn start_windows(
    args: impl IntoIterator<Item = std::ffi::OsString>,
    image: impl FnOnce() -> io::Result<std::path::PathBuf>,
    start: impl FnOnce() -> ExitCode,
) -> ExitCode {
    let mut args = args.into_iter().peekable();
    let standard = |path: &std::ffi::OsStr| matches!(crate::aliases::invocation(path), Ok(None));
    if args.peek().is_some_and(|arg| standard(arg))
        && let Ok(cli) = Cli::try_parse_from(args)
    {
        let RootAction::Cc { command } = cli.command;
        // The loaded module path is available without opening the executable.
        if cli.host.is_none()
            && !cli.remote_request
            && let Some(discriminator) = windows_usage_command(&command)
            && image().is_ok_and(|path| standard(path.as_os_str()))
        {
            return windows_usage_output(cli.json, discriminator);
        }
    }
    start()
}

/// Stage 26 import requests, dispatched before ordinary skills/MCP actions.
fn import_request(command: &CcAction) -> Option<crate::registry::import::Request> {
    use crate::registry::import::{Kind, Request};
    match command {
        CcAction::Skills {
            command: SkillsCommand::Import { scan, ids },
        } => Some(Request {
            kind: Kind::Skills,
            scan: *scan,
            ids: ids.clone(),
            projects: Vec::new(),
        }),
        CcAction::Mcp {
            command:
                crate::share::mcp::cli::McpCommand::Import {
                    scan,
                    ids,
                    projects,
                },
        } => Some(Request {
            kind: Kind::Mcp,
            scan: *scan,
            ids: ids.clone(),
            projects: projects.clone(),
        }),
        _ => None,
    }
}

fn import_output(
    request: &crate::registry::import::Request,
    is_json: bool,
    expected: Option<u64>,
) -> ExitCode {
    use crate::registry::import;
    let command = request.command();
    if let Some(message) = request.usage() {
        return json_or_usage(is_json, command, "usage", message);
    }
    if !import::SUPPORTED {
        return json_or_usage(is_json, command, "unsupported", import::UNSUPPORTED_MESSAGE);
    }
    let result = Registry::locate().and_then(|r| {
        let r = r.expecting(expected);
        let data = import::run(&r, request)?;
        Ok((r.revision(), data))
    });
    match result {
        Ok((revision, outcome)) if is_json => {
            json_success(command, revision.or(Some(0)), outcome.data)
        }
        Ok((_, outcome)) => write_output(
            import::human(&outcome.data, &outcome.paths).as_bytes(),
            &mut io::stdout().lock(),
            &mut io::stderr().lock(),
        ),
        Err(error) if is_json => json::failure(command, error),
        Err(error) => operational_error(error),
    }
}

fn windows_usage_command(command: &CcAction) -> Option<&'static str> {
    match command {
        CcAction::Usage(_) => Some("usage"),
        CcAction::Settings {
            command: usage_cli::SettingsCommand::UnverifiedLaunch { .. },
        } => None,
        CcAction::Settings { command } => Some(command.discriminator()),
        CcAction::Profile {
            command: ProfileAction::PlanLabel(_),
        } => Some("profile.plan-label"),
        _ => None,
    }
}

fn windows_usage_output(json: bool, discriminator: &str) -> ExitCode {
    if discriminator != "settings.usage" {
        return json_or_usage(
            json,
            discriminator,
            "unsupported",
            usage_cli::WINDOWS_UNSUPPORTED,
        );
    }
    let data = usage_cli::empty_settings();
    if json {
        json_success(discriminator, Some(0), data)
    } else {
        write_output(
            usage_cli::human(discriminator, &data).as_bytes(),
            &mut io::stdout().lock(),
            &mut io::stderr().lock(),
        )
    }
}

pub(crate) fn run_with_status_rows(rows: &[StatusRow]) -> ExitCode {
    run_with_rows(rows, admission::ROWS)
}

pub(crate) fn run_with_rows(rows: &[StatusRow], run_rows: &[admission::ArtifactRow]) -> ExitCode {
    let args: Vec<_> = std::env::args_os().collect();
    let separator = args.iter().skip(1).any(|arg| arg == "--");
    let early_json = args
        .iter()
        .skip(1)
        .take_while(|a| *a != "--")
        .any(|a| a == "--json");
    let has_option = |option: &str| {
        args.iter().skip(1).take_while(|a| *a != "--").any(|a| {
            a.to_str().is_some_and(|s| {
                s == option || s.split_once('=').is_some_and(|(key, _)| key == option)
            })
        })
    };
    let profile_id_present = has_option("--expected-profile-id");
    let host_revision_present = has_option("--expected-host-revision");
    let expected_present =
        has_option("--expected-revision") || profile_id_present || host_revision_present;
    let cli = match Cli::try_parse_from(&args) {
        Ok(cli) => cli,
        Err(mut error) => {
            use clap::error::ErrorKind;
            let informational = matches!(
                error.kind(),
                ErrorKind::DisplayHelp | ErrorKind::DisplayVersion
            );
            if informational && expected_present {
                return json_or_usage(
                    early_json,
                    "parse",
                    "usage",
                    if profile_id_present || host_revision_present {
                        "Help and version do not accept a precondition."
                    } else {
                        "Help and version do not accept a revision precondition."
                    },
                );
            }
            if early_json {
                if informational {
                    let (command, data) = if error.kind() == ErrorKind::DisplayVersion {
                        (
                            "version",
                            serde_json::json!({"version":env!("CARGO_PKG_VERSION")}),
                        )
                    } else {
                        ("help", serde_json::json!({"text":error.to_string()}))
                    };
                    return json_success(command, None, data);
                }
                return json_error("parse", "usage", "Invalid command or arguments.", 2);
            }
            if profile_id_present
                || host_revision_present
                || (!informational
                    && error.kind() != ErrorKind::DisplayHelpOnMissingArgumentOrSubcommand
                    && (invocation_starts_with(&args, &["cc", "mcp"])
                        || invocation_starts_with(&args, &["cc", "host"])
                        || has_option("--host")
                        || invocation_starts_with(&args, &["cc", "profile", "plan-label"])
                        || invocation_starts_with(&args, &["cc", "profile", "display-name"])
                        || invocation_starts_with(&args, &["cc", "profile", "launch-args"])))
            {
                return json_or_usage(false, "parse", "usage", "Invalid command or arguments.");
            }
            escape_error_values(&mut error);
            if !error.use_stderr() {
                return write_output(
                    error.to_string().as_bytes(),
                    &mut io::stdout().lock(),
                    &mut io::stderr().lock(),
                );
            }
            let _ = write!(io::stderr().lock(), "{error}");
            return ExitCode::from(2);
        }
    };
    let RootAction::Cc { command } = cli.command;
    if cli.host.is_some() || cli.remote_request || matches!(&command, CcAction::Host { .. }) {
        return remote::routed(
            command,
            cli.host,
            cli.expected_revision,
            cli.expected_host_revision,
            cli.expected_profile_id,
            cli.remote_request,
            cli.json,
        );
    }
    if cfg!(windows)
        && let Some(discriminator) = windows_usage_command(&command)
    {
        return windows_usage_output(cli.json, discriminator);
    }
    if let Some(name) = external_target(&command)
        && let Ok(registry) = Registry::locate()
        && let Err(error @ Error::ExternalProfile { .. }) = registry
            .expecting(cli.expected_revision)
            .refuse_external(name)
    {
        return if cli.json {
            json::failure(guard_command(&command), error)
        } else {
            operational_error(error)
        };
    }
    let read_clock = usage_clock::now();
    if let CcAction::Status { name, no_account } = &command {
        let command = if *no_account {
            "status"
        } else {
            "status.account"
        };
        let expected_id = match cli.expected_profile_id.as_deref() {
            Some(value) => match value
                .to_str()
                .and_then(|id| parse_revision(id).ok())
                .filter(|id| *id != 0)
            {
                Some(id) => Some(id),
                None => {
                    return json_or_usage(
                        cli.json,
                        command,
                        "usage",
                        "Expected profile ID must be a canonical nonzero decimal u64.",
                    );
                }
            },
            None => None,
        };
        if let Some(value) = cli.expected_host_revision.as_deref() {
            if value
                .to_str()
                .is_none_or(|revision| parse_revision(revision).is_err())
            {
                return json_or_usage(
                    cli.json,
                    command,
                    "usage",
                    "Expected host revision must be a canonical decimal u64.",
                );
            }
            const UNSUPPORTED: &str =
                "Host revision preconditions require remote routing, which is unavailable.";
            return if cli.json {
                json_error(command, "unsupported", UNSUPPORTED, 1)
            } else {
                eprintln!("error: {UNSUPPORTED}");
                ExitCode::FAILURE
            };
        }
        return status(
            name,
            *no_account,
            expected_id,
            cli.expected_revision,
            cli.json,
            rows,
        );
    }
    if let CcAction::ShellSetup { apply, yes, .. } = &command {
        if cli.expected_revision.is_some()
            || cli.expected_profile_id.is_some()
            || cli.expected_host_revision.is_some()
        {
            return json_or_usage(
                cli.json,
                "shell-setup",
                "usage",
                "shell-setup does not accept preconditions.",
            );
        }
        return shell_setup_output(cli.json, *apply, *yes);
    }
    if cli.expected_profile_id.is_some() || cli.expected_host_revision.is_some() {
        return json_or_usage(
            cli.json,
            "parse",
            "usage",
            "These preconditions are only accepted by status.",
        );
    }
    if matches!(
        &command,
        CcAction::Provider {
            command: ProviderAction::Detect { .. }
        }
    ) && !crate::provider::detect::SUPPORTED
    {
        return json_or_usage(
            cli.json,
            "provider.detect",
            "unsupported",
            crate::provider::detect::UNSUPPORTED_MESSAGE,
        );
    }
    if let CcAction::Provider {
        command: ProviderAction::Install { .. } | ProviderAction::Uninstall { .. },
    } = &command
    {
        let name = json::command_name(&command);
        if !crate::provider::managed::SUPPORTED {
            return json_or_usage(
                cli.json,
                name,
                "unsupported",
                crate::provider::managed::UNSUPPORTED_MESSAGE,
            );
        }
        if let CcAction::Provider {
            command: ProviderAction::Uninstall { yes: false, .. },
        } = &command
        {
            return json_or_usage(cli.json, name, "usage", "This operation requires --yes.");
        }
    }
    if matches!(
        &command,
        CcAction::Profile {
            command: ProfileAction::Adopt { .. }
        }
    ) && !crate::provider::default_home::SUPPORTED
    {
        return json_or_usage(
            cli.json,
            "profile.adopt",
            "unsupported",
            crate::provider::default_home::UNSUPPORTED_MESSAGE,
        );
    }
    if let Some(request) = import_request(&command) {
        return import_output(&request, cli.json, cli.expected_revision);
    }
    let command = match command {
        CcAction::Profile {
            command: ProfileAction::DisplayName(args),
        } => {
            return extras::edit_output(
                extras::DISPLAY_NAME,
                cli.json,
                cli.expected_revision,
                args.edit(separator),
                run_rows,
            );
        }
        CcAction::Profile {
            command: ProfileAction::LaunchArgs(args),
        } => {
            return extras::edit_output(
                extras::LAUNCH_ARGS,
                cli.json,
                cli.expected_revision,
                args.edit(separator),
                run_rows,
            );
        }
        CcAction::Profile {
            command: ProfileAction::Show { name, extras: true },
        } => {
            return extras::show_output(cli.json, cli.expected_revision, name);
        }
        command => command,
    };
    if cli.json {
        return execute_json(
            command,
            cli.expected_revision,
            read_clock,
            cli.remote_request,
        );
    }
    let expected = cli.expected_revision;
    let command = match command {
        CcAction::App { command } => {
            let preflight = if matches!(&command, AppCommand::Open { .. }) {
                crate::desktop::open_preflight()
            } else {
                crate::desktop::preflight()
            };
            if let Err(e) = preflight {
                return operational_error(e);
            }
            return match Registry::locate().and_then(|r| {
                let r = r.expecting(expected);
                match command {
                    AppCommand::Bind {
                        provider,
                        path,
                        recorded_version,
                        replace,
                    } => r
                        .bind_desktop(provider, path, recorded_version, replace)
                        .map(|_| {
                            eprintln!("Desktop app signature verified.");
                            "Desktop binding saved.\n".to_owned()
                        }),
                    AppCommand::Open { name } => r
                        .open_desktop(&name, false)
                        .map(|receipt| format!("Desktop {}.\n", receipt.outcome)),
                }
            }) {
                Ok(output) => write_output(
                    output.as_bytes(),
                    &mut io::stdout().lock(),
                    &mut io::stderr().lock(),
                ),
                Err(e) => operational_error(e),
            };
        }
        CcAction::Skills { command } => {
            return match Registry::locate()
                .and_then(|r| r.expecting(expected).skills(command.into_action()))
            {
                Ok(data) => write_output(
                    render::skills(&data).as_bytes(),
                    &mut io::stdout().lock(),
                    &mut io::stderr().lock(),
                ),
                Err(error) => operational_error(error),
            };
        }
        CcAction::Mcp { command } => {
            return match Registry::locate()
                .and_then(|r| r.expecting(expected).mcp(command.into_action()))
            {
                Ok(data) => write_output(
                    crate::share::mcp::cli::human(&data).as_bytes(),
                    &mut io::stdout().lock(),
                    &mut io::stderr().lock(),
                ),
                Err(error) => operational_error(error),
            };
        }
        CcAction::Run { name, args } => {
            return operation(
                Operation::Run,
                name,
                separator.then_some(args),
                false,
                run_rows,
            );
        }
        CcAction::Login { name, yes } => {
            return operation(Operation::Login, name, None, yes, run_rows);
        }
        CcAction::Status { .. } => unreachable!(),
        CcAction::Logout { name, yes } => {
            return operation(Operation::Logout, name, None, yes, run_rows);
        }
        CcAction::Provider { command } => {
            return match Registry::locate().and_then(|r| match command {
                ProviderAction::Detect { provider } => {
                    crate::provider::detect::collect(&r.expecting(expected), provider)
                        .map(|data| crate::provider::detect::human(&data))
                }
                ProviderAction::Evidence { provider } => {
                    crate::provider::evidence::collect(&r.expecting(expected), provider)
                        .map(|e| e.human())
                }
                ProviderAction::List => r.expecting(expected).bindings().map(render::bindings),
                ProviderAction::Install {
                    provider,
                    list_versions: true,
                    yes,
                    ..
                } => crate::provider::managed::versions(&r.expecting(expected), provider, yes)
                    .map(|data| crate::provider::managed::versions_human(&data)),
                ProviderAction::Install {
                    provider,
                    version,
                    replace,
                    yes,
                    progress,
                    ..
                } => {
                    if yes {
                        eprintln!("{}", crate::provider::managed::consent_text(provider));
                    }
                    crate::provider::managed::install(
                        &r.expecting(expected),
                        crate::provider::managed::InstallArgs {
                            provider,
                            version,
                            replace,
                            yes,
                        },
                        &crate::provider::managed::Progress {
                            json: false,
                            enabled: progress,
                        },
                    )
                    .map(|o| crate::provider::managed::outcome_human(&o))
                }
                ProviderAction::Uninstall {
                    provider, version, ..
                } => crate::provider::managed::uninstall(
                    &r.expecting(expected),
                    crate::provider::managed::UninstallArgs { provider, version },
                )
                .map(|data| crate::provider::managed::uninstall_human(&data)),
                ProviderAction::Bind {
                    provider,
                    executable,
                    replace,
                } => r
                    .expecting(expected)
                    .bind(provider, executable.clone(), replace)
                    .map(|outcome| render::bound(provider, &executable, outcome)),
            }) {
                Ok(output) => write_output(
                    output.as_bytes(),
                    &mut io::stdout().lock(),
                    &mut io::stderr().lock(),
                ),
                Err(error) => operational_error(error),
            };
        }
        CcAction::Alias { command } => {
            if let Some(message) = command.usage() {
                return json_or_usage(false, command.command(), "usage", message);
            }
            let kind = command.command();
            return match Registry::locate().and_then(|r| {
                let r = r.expecting(expected);
                command
                    .execute(&r)
                    .map(|data| render::alias(r.root(), kind, &data))
            }) {
                Ok(output) => write_output(
                    output.as_bytes(),
                    &mut io::stdout().lock(),
                    &mut io::stderr().lock(),
                ),
                Err(error) => operational_error(error),
            };
        }
        CcAction::Doctor {
            profile,
            detect_versions,
        } => {
            return match Registry::locate().and_then(|r| {
                doctor::data(&r.expecting(expected), profile.as_ref(), detect_versions)
            }) {
                Ok(data) => write_output(
                    doctor::human(&data, detect_versions).as_bytes(),
                    &mut io::stdout().lock(),
                    &mut io::stderr().lock(),
                ),
                Err(error) => operational_error(error),
            };
        }
        CcAction::Usage(args) => {
            return usage_output("usage", expected, |registry| {
                args.execute(registry, read_clock, cli.remote_request)
            });
        }
        CcAction::Settings { command } => {
            return usage_output(command.discriminator(), expected, |registry| {
                command.execute(registry, cli.remote_request)
            });
        }
        CcAction::Profile { command } => command,
        CcAction::Host { .. } => unreachable!("host commands are dispatched by the router"),
        CcAction::ShellSetup { .. } => unreachable!("shell setup is dispatched before JSON"),
    };
    if matches!(
        command,
        ProfileAction::Delete { yes: false, .. } | ProfileAction::Recover { yes: false, .. }
    ) {
        let _ = writeln!(io::stderr().lock(), "error: this operation requires --yes");
        return ExitCode::from(2);
    }
    if matches!(command, ProfileAction::Delete { logout: true, .. }) {
        return operational_error(Error::QualificationPending);
    }
    let registry = match Registry::locate() {
        Ok(registry) => registry.expecting(expected),
        Err(error) => return operational_error(error),
    };
    // Confirmation is read-only, including when the selected profile is missing.
    if let ProfileAction::Forget { name, yes: false } = &command {
        if registry
            .externals()
            .is_ok_and(|e| e.iter().any(|e| &e.name == name))
        {
            let _ = writeln!(
                io::stderr().lock(),
                "error: refusing to forget profile {name} without --yes\nhint: only the registry record would be removed; the provider's default home is never touched"
            );
            return ExitCode::from(2);
        }
        return match registry.get(name) {
            Ok(entry) => {
                let _ = writeln!(
                    io::stderr().lock(),
                    "error: refusing to forget profile {name} without --yes\nhint: the registry entry would be removed; the state directory {} is kept and this version cannot attach it to a new profile",
                    crate::registry::display::path(&entry.state_dir)
                );
                ExitCode::from(2)
            }
            Err(error) => operational_error(error),
        };
    }
    match execute(command, &registry) {
        Ok(output) => write_output(
            output.as_bytes(),
            &mut io::stdout().lock(),
            &mut io::stderr().lock(),
        ),
        Err(error) => operational_error(error),
    }
}

fn shell_setup_output(json: bool, apply: bool, yes: bool) -> ExitCode {
    const COMMAND: &str = "shell-setup";
    if cfg!(windows) {
        return json_or_usage(json, COMMAND, "unsupported", shell_setup::UNSUPPORTED);
    }
    if apply && !yes {
        return json_or_usage(json, COMMAND, "usage", "This operation requires --yes.");
    }
    let result = Registry::locate().and_then(|registry| {
        let block = shell_setup::block(registry.root())?;
        shell_setup::check_root(registry.root())?;
        let rc = shell_setup::rc_path()?;
        if !apply {
            return Ok(shell_setup::data(&rc, &block, "printed", None));
        }
        #[cfg(unix)]
        let (outcome, backup) = shell_setup::apply(&rc, &block)?;
        #[cfg(not(unix))]
        let (outcome, backup): (&str, Option<std::path::PathBuf>) = ("unchanged", None);
        Ok(shell_setup::data(&rc, &block, outcome, backup.as_deref()))
    });
    match result {
        Ok(data) if json => json_success(COMMAND, None, data),
        Ok(data) => write_output(
            shell_setup::human(&data).as_bytes(),
            &mut io::stdout().lock(),
            &mut io::stderr().lock(),
        ),
        Err(error) if json => json::failure(COMMAND, error),
        Err(error) => operational_error(error),
    }
}

fn status(
    name: &ProfileName,
    no_account: bool,
    expected_id: Option<u64>,
    expected_revision: Option<u64>,
    json: bool,
    rows: &[StatusRow],
) -> ExitCode {
    let command = if no_account {
        "status"
    } else {
        "status.account"
    };
    let result = Registry::locate().and_then(|registry| {
        let registry = registry.expecting(expected_revision);
        let output = if no_account {
            let (metadata, ()) = registry.with_status_metadata(name, expected_id, |_| Ok(()))?;
            if json {
                return Ok(json_success(command, registry.revision(), metadata));
            }
            account::metadata_human(&metadata)
        } else {
            let summary = account::status(&registry, name, expected_id, json, rows)?;
            if json {
                return Ok(json_success(command, registry.revision(), summary.json()));
            }
            summary.human()
        };
        Ok(write_output(
            output.as_bytes(),
            &mut io::stdout().lock(),
            &mut io::stderr().lock(),
        ))
    });
    match result {
        Ok(code) => code,
        Err(error) if json => json::failure(command, error),
        Err(error) => operational_error(error),
    }
}

fn invocation_starts_with(args: &[std::ffi::OsString], commands: &[&str]) -> bool {
    let mut args = args.iter().skip(1);
    let mut commands = commands.iter().copied();
    while let Some(arg) = args.next() {
        if arg == "--expected-revision" {
            args.next();
            continue;
        }
        if arg == "--json"
            || arg == "--remote-request"
            || arg
                .to_str()
                .is_some_and(|s| s.starts_with("--expected-revision="))
        {
            continue;
        }
        if commands.next().is_none_or(|command| arg != command) {
            return false;
        }
        if commands.len() == 0 {
            return true;
        }
    }
    false
}

// Clap echoes user values independently of the domain parser's escaped message.
fn escape_error_values(error: &mut clap::Error) {
    use clap::error::ContextValue;
    let replacements: Vec<_> = error
        .context()
        .filter_map(|(kind, value)| {
            let escaped = match value {
                ContextValue::String(value) => {
                    ContextValue::String(value.chars().flat_map(char::escape_debug).collect())
                }
                ContextValue::Strings(values) => ContextValue::Strings(
                    values
                        .iter()
                        .map(|v| v.chars().flat_map(char::escape_debug).collect())
                        .collect(),
                ),
                _ => return None,
            };
            Some((kind, escaped))
        })
        .collect();
    for (kind, value) in replacements {
        error.insert(kind, value);
    }
}

/// The profile a command would act on, for the Stage 24 external-profile refusal.
/// `profile rename` and `profile forget` change only the registry record and are absent.
fn external_target(command: &CcAction) -> Option<&ProfileName> {
    match command {
        CcAction::Run { name, .. }
        | CcAction::Login { name, .. }
        | CcAction::Logout { name, .. }
        | CcAction::Status { name, .. }
        | CcAction::App {
            command: AppCommand::Open { name },
        } => Some(name),
        CcAction::Skills {
            command: SkillsCommand::Enable { profile, .. } | SkillsCommand::Disable { profile, .. },
        }
        | CcAction::Alias {
            command: AliasCommand::Add { profile, .. },
        } => Some(profile),
        CcAction::Mcp { command } => command.target_profile(),
        CcAction::Usage(args) => args.target_profile(),
        CcAction::Settings { command } => command.target_profile(),
        CcAction::Doctor { profile, .. } => profile.as_ref(),
        CcAction::Profile { command } => match command {
            ProfileAction::DisplayName(args) => Some(args.target_profile()),
            ProfileAction::LaunchArgs(args) => Some(args.target_profile()),
            ProfileAction::PlanLabel(args) => Some(args.target_profile()),
            ProfileAction::Surface { name, .. }
            | ProfileAction::Show { name, .. }
            | ProfileAction::Delete { name, .. }
            | ProfileAction::Recover { name, .. } => Some(name),
            _ => None,
        },
        _ => None,
    }
}

fn guard_command(command: &CcAction) -> &'static str {
    match command {
        CcAction::Profile {
            command: ProfileAction::DisplayName(_),
        } => extras::DISPLAY_NAME,
        CcAction::Profile {
            command: ProfileAction::LaunchArgs(_),
        } => extras::LAUNCH_ARGS,
        CcAction::Profile {
            command: ProfileAction::Show { extras: true, .. },
        } => extras::SHOW,
        command => json::command_name(command),
    }
}

fn execute(command: ProfileAction, registry: &Registry) -> Result<String, Error> {
    Ok(match command {
        ProfileAction::PlanLabel(args) => {
            usage_cli::human("profile.plan-label", &args.execute(registry)?)
        }
        ProfileAction::Surface {
            name,
            surface,
            enabled,
        } => {
            let (entry, _) = registry.surface(
                name,
                if surface == "cli" {
                    crate::registry::Surface::Cli
                } else {
                    crate::registry::Surface::Desktop
                },
                enabled == "on",
            )?;
            render::show(&entry)
        }
        ProfileAction::Add { name, provider } => render::added(&registry.add(name, provider)?),
        ProfileAction::Adopt { provider, name, .. } => crate::provider::default_home::adopt_human(
            &crate::provider::default_home::adopt(registry, provider, name)?,
        ),
        ProfileAction::List => {
            let mut output = render::list(registry.list()?);
            for e in registry.externals()? {
                output.push_str(&format!(
                    "{} ({}, ID {}): external, the provider's own default home\n",
                    e.name, e.provider, e.id
                ));
            }
            output
        }
        ProfileAction::Show { name, .. } => render::show_with_extras(&registry.get(&name)?),
        ProfileAction::DisplayName(_) | ProfileAction::LaunchArgs(_) => unreachable!(),
        ProfileAction::Rename { name, new_name } => {
            match registry.change_external(&name, Some(new_name.clone()))? {
                Some(e) => format!(
                    "Renamed external profile {name} to {} (ID {}).\n",
                    e.name, e.id
                ),
                None => render::renamed(&name, &registry.rename(&name, new_name)?),
            }
        }
        ProfileAction::Forget { name, .. } => match registry.change_external(&name, None)? {
            Some(e) => format!(
                "Forgot external profile {name} (ID {}). The provider's default home was not touched.\n",
                e.id
            ),
            None => render::forgotten(&registry.forget(&name)?),
        },
        ProfileAction::Delete { name, .. } => {
            let id = registry.delete_profile(name.clone(), false)?;
            let _ = writeln!(io::stderr().lock(), "warning: {KEYCHAIN_RETAINED}");
            format!("Deleted profile {name} (ID {id}).\n")
        }
        ProfileAction::Recover { name, .. } => {
            let id = registry.delete_profile(name.clone(), true)?;
            format!("Completed deletion of profile {name} (ID {id}).\n")
        }
        ProfileAction::Migrate => {
            if registry.migrate_profiles()? {
                "Migrated profiles to the current layout.\n".into()
            } else {
                "Profile layout is current.\n".into()
            }
        }
    })
}

pub(super) fn operational_error(error: Error) -> ExitCode {
    let mut stderr = io::stderr().lock();
    let _ = writeln!(
        stderr,
        "error: {}",
        crate::registry::display::text(&error.to_string())
    );
    if let Some(hint) = error.hint() {
        let _ = writeln!(stderr, "hint: {}", crate::registry::display::text(&hint));
    }
    if matches!(
        error,
        Error::AlreadyBound { .. }
            | Error::Install(
                crate::provider::managed::InstallError::Consent
                    | crate::provider::managed::InstallError::InvalidVersion
                    | crate::provider::managed::InstallError::Platform
                    | crate::provider::managed::InstallError::Tool(_)
            )
            | Error::InvalidVersionLabel
            | Error::McpInvalid
            | Error::InvalidProfileExtras
            | Error::UsagePlanLabel
            | Error::UsageMode
            | Error::UsageInterval
            | Error::UsageRemoteUnsupported
            | Error::UsageConfirmation
            | Error::UnverifiedConfirmation
    ) {
        ExitCode::from(2)
    } else {
        ExitCode::FAILURE
    }
}

fn usage_output(
    command: &str,
    expected: Option<u64>,
    action: impl FnOnce(&Registry) -> Result<serde_json::Value, Error>,
) -> ExitCode {
    match Registry::locate().and_then(|registry| action(&registry.expecting(expected))) {
        Ok(data) => write_output(
            usage_cli::human(command, &data).as_bytes(),
            &mut io::stdout().lock(),
            &mut io::stderr().lock(),
        ),
        Err(error) => operational_error(error),
    }
}

fn write_output(output: &[u8], stdout: &mut impl Write, stderr: &mut impl Write) -> ExitCode {
    match stdout.write_all(output).and_then(|()| stdout.flush()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            if error.kind() != io::ErrorKind::BrokenPipe {
                let _ = writeln!(stderr, "error: cannot write output: {error}");
            }
            ExitCode::FAILURE
        }
    }
}

fn operation(
    op: Operation,
    name: ProfileName,
    args: Option<Vec<std::ffi::OsString>>,
    yes: bool,
    rows: &[admission::ArtifactRow],
) -> ExitCode {
    match admission::invoke(op, &name, args, yes, rows) {
        Ok(code) => std::process::exit(code as i32),
        Err(Error::ConfirmationRequired) => {
            let _ = operational_error(Error::ConfirmationRequired);
            ExitCode::from(2)
        }
        Err(error) => operational_error(error),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(windows)]
    #[test]
    fn stage11_windows_usage_skips_startup_file_io() {
        let run = |command: &[&str], code| {
            use std::ffi::OsString;
            let args = ["larp.exe", "cc"]
                .into_iter()
                .chain(command.iter().copied())
                .map(OsString::from);
            assert_eq!(
                start_windows(
                    args,
                    || Ok("larp.exe".into()),
                    || panic!("filesystem startup ran")
                ),
                ExitCode::from(code),
            );
        };
        run(&["usage"], 2);
        run(&["settings", "usage", "interval", "300"], 2);
        run(&["profile", "plan-label", "codex-45", "Plus"], 2);
        run(&["settings", "usage"], 0);
        let args = ["larp.exe", "cc", "usage"].map(std::ffi::OsString::from);
        assert_eq!(
            start_windows(args, || Ok("codex-45.exe".into()), || ExitCode::FAILURE),
            ExitCode::FAILURE
        );
    }
    #[test]
    fn stdout_failure_is_reported_without_panicking() {
        struct Fails(io::ErrorKind);
        impl Write for Fails {
            fn write(&mut self, _: &[u8]) -> io::Result<usize> {
                Err(self.0.into())
            }
            fn flush(&mut self) -> io::Result<()> {
                Err(self.0.into())
            }
        }
        for kind in [io::ErrorKind::BrokenPipe, io::ErrorKind::StorageFull] {
            let mut stderr = Vec::new();
            assert_eq!(
                write_output(b"output", &mut Fails(kind), &mut stderr),
                ExitCode::FAILURE
            );
            if kind == io::ErrorKind::BrokenPipe {
                assert!(stderr.is_empty());
            } else {
                assert!(
                    String::from_utf8(stderr)
                        .unwrap()
                        .starts_with("error: cannot write output: ")
                );
            }
        }
    }
}
