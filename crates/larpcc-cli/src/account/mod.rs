mod capture;
mod parser;

use crate::{
    launch::admission::{self, Admitted, ArtifactRow, Operation},
    registry::{
        Error, ProfileName, Registry,
        usage::data::{clock, graph},
    },
};
use serde_json::{Value, json};
use std::time::Duration;

pub(crate) struct StatusRow {
    artifact: ArtifactRow,
    parser: parser::Parser,
    deadline: Duration,
}

// No native status build has passed qualification.
pub(crate) const ROWS: &[StatusRow] = &[];
const DEADLINE: Duration = Duration::from_secs(10);
// Stage 29: the unverified status plans. The exit code decides the state; Claude's
// default JSON output adds only allowlisted email and plan fields. The artifact is
// never matched; admission supplies the unverified command vector.
const UNVERIFIED_ARTIFACT: ArtifactRow = ArtifactRow {
    provider: crate::registry::Provider::Codex,
    release: "unverified",
    sha256: [0; 32],
    install_kind: "unverified",
    os: "",
    arch: "",
    operation: Operation::Status,
    interface: "unverified",
    backend: "unverified",
    policy_revision: 0,
    argv: &[],
    run_arg_vectors: &[],
    denied_env: &[],
    paths: &[],
    evidence: "docs/stages/29-unverified-launch.md",
};
static UNVERIFIED_STATUS: StatusRow = StatusRow {
    artifact: UNVERIFIED_ARTIFACT,
    parser: parser::exit_code,
    deadline: DEADLINE,
};
static UNVERIFIED_CLAUDE_STATUS: StatusRow = StatusRow {
    artifact: UNVERIFIED_ARTIFACT,
    parser: parser::claude_auth_status,
    deadline: DEADLINE,
};

enum Account {
    SignedIn {
        email: Option<String>,
        plan: Option<String>,
    },
    SignedOut,
    Unknown,
    NotQualified,
    Unavailable,
}

impl Account {
    fn json(self) -> Value {
        let (state, email, plan) = match self {
            Self::SignedIn { email, plan } => ("signed_in", email, plan),
            Self::SignedOut => ("signed_out", None, None),
            Self::Unknown => ("unknown", None, None),
            Self::NotQualified => ("not_qualified", None, None),
            Self::Unavailable => ("unavailable", None, None),
        };
        json!({"state": state, "email": email, "plan": plan})
    }

    fn human(&self) -> String {
        match self {
            Self::SignedIn { email, plan } => {
                let mut line = String::from("Signed in");
                if let Some(email) = email {
                    line.push_str(" as ");
                    line.push_str(email);
                }
                if let Some(plan) = plan {
                    line.push_str(" · ");
                    line.push_str(plan);
                }
                line
            }
            Self::SignedOut => "Signed out".into(),
            Self::Unknown => "account: unknown".into(),
            Self::NotQualified => "account: not qualified for this provider build".into(),
            Self::Unavailable => "account: unavailable".into(),
        }
    }
}

pub(crate) struct Summary {
    metadata: Value,
    display_name: Option<String>,
    account: Account,
    unverified: bool,
    version: Option<&'static str>,
    usage: Option<Value>,
    read_clock: i64,
}

impl Summary {
    pub(crate) fn json(self) -> Value {
        let mut metadata = self.metadata;
        let mut account = self.account.json();
        account["unverified"] = json!(self.unverified);
        json!({
            "profile": metadata["profile"].take(),
            "provider_version": self.version,
            "account": account,
            "usage": self.usage,
            "diagnostics": metadata["diagnostics"].take(),
        })
    }

    pub(crate) fn human(&self) -> String {
        let profile = &self.metadata["profile"];
        let name = self
            .display_name
            .as_deref()
            .or_else(|| profile["name"].as_str())
            .unwrap_or_default();
        let provider = profile["provider"].as_str().unwrap_or_default();
        let version = self.version.unwrap_or("version unknown");
        // Unverified account text stays in the JSON field only.
        let account = match &self.account {
            Account::SignedIn { .. } if self.unverified => "Signed in".to_owned(),
            account => account.human(),
        };
        format!(
            "{name} ({provider} {version})\n{}\n{}",
            account,
            graph::status_graph(self.usage.as_ref(), self.read_clock),
        )
    }
}

pub(crate) fn metadata_human(metadata: &Value) -> String {
    let profile = &metadata["profile"];
    let cli = &profile["surfaces"]["cli"];
    let binding = &metadata["detected_versions"][0]["binding"];
    let mut output = format!(
        "Name:      {}\nProvider:  {}\nID:        {}\nState dir: {}\nState:     {}\nCLI binding: {}\n",
        profile["name"].as_str().unwrap_or_default(),
        profile["provider"].as_str().unwrap_or_default(),
        profile["id"].as_str().unwrap_or_default(),
        cli["path"].as_str().unwrap_or_default(),
        cli["state"].as_str().unwrap_or_default(),
        binding["state"].as_str().unwrap_or_default(),
    );
    if let Some(path) = binding["path"].as_str() {
        output.push_str("Executable: ");
        output.push_str(path);
        output.push('\n');
    }
    output
}

enum Prepared<'a> {
    Observe(Box<Admitted<'a>>, &'a StatusRow),
    Complete(Account),
}

fn prepare<'a>(
    registry: &Registry,
    name: &ProfileName,
    metadata: &Value,
    rows: &'a [StatusRow],
    artifacts: &'a [ArtifactRow],
) -> Result<Prepared<'a>, Error> {
    let complete = |state| Ok(Prepared::Complete(state));
    if !artifacts
        .iter()
        .any(|row| row.operation == Operation::Status)
        && !(cfg!(unix) && registry.unverified_launch().unwrap_or(false))
    {
        return complete(Account::NotQualified);
    }
    let cli = &metadata["profile"]["surfaces"]["cli"];
    if cli["enabled"] != true
        || cli["state"] != "ok"
        || metadata["profile"]["state"] != "active"
        || metadata["detected_versions"][0]["binding"]["state"] == "unbound"
    {
        return complete(Account::Unavailable);
    }
    let keys = std::env::vars_os().map(|(key, _)| key).collect::<Vec<_>>();
    let admitted =
        match admission::admit(registry, Operation::Status, name, vec![], artifacts, &keys) {
            Ok(admitted) => admitted,
            Err(
                Error::QualificationPending
                | Error::ArtifactInvalid
                | Error::InvalidExecutable { .. },
            ) => {
                // Stage 08 has no approved version probe descriptor.
                return complete(Account::NotQualified);
            }
            Err(Error::Unbound { .. } | Error::HomeUnavailable { .. } | Error::Unsafe { .. }) => {
                return complete(Account::Unavailable);
            }
            Err(error) => return Err(error),
        };
    if admitted.unverified {
        let row = match admitted.snapshot.target.profile.provider {
            crate::registry::Provider::Claude => &UNVERIFIED_CLAUDE_STATUS,
            crate::registry::Provider::Codex => &UNVERIFIED_STATUS,
        };
        return Ok(Prepared::Observe(Box::new(admitted), row));
    }
    let mut matching = rows.iter().filter(|row| {
        row.artifact.operation == admitted.row.operation
            && row.artifact.provider == admitted.row.provider
            && row.artifact.os == admitted.row.os
            && row.artifact.arch == admitted.row.arch
            && row.artifact.sha256 == admitted.row.sha256
    });
    let Some(row) = matching.next() else {
        return complete(Account::NotQualified);
    };
    if matching.next().is_some()
        || crate::registry::parse_recorded_version(row.artifact.release).is_err()
    {
        return complete(Account::NotQualified);
    }
    Ok(Prepared::Observe(Box::new(admitted), row))
}

pub(crate) fn status(
    registry: &Registry,
    name: &ProfileName,
    expected_id: Option<u64>,
    json: bool,
    rows: &[StatusRow],
) -> Result<Summary, Error> {
    let read_clock = clock::now();
    let artifacts: Vec<_> = rows.iter().map(|row| row.artifact.clone()).collect();
    let (metadata, (prepared, usage, display_name)) =
        registry.with_status_profile_metadata(name, expected_id, |metadata, profile| {
            let prepared = prepare(registry, name, metadata, rows, &artifacts)?;
            let usage = registry.local_usage_row(profile, read_clock).ok().flatten();
            Ok((prepared, usage, profile.display_name.clone()))
        })?;
    let summary = finish(metadata, display_name, prepared, json, usage, read_clock)?;
    #[cfg(unix)]
    let summary = codex_account(registry, name, json, summary)?;
    Ok(summary)
}

/// Stage 29 (user request): `codex login status` reports no account, so a signed-in
/// unverified Codex profile asks the official app-server for its email and plan, only
/// with the stage 11 LIVE consent. JSON only; the values never reach human output or logs.
#[cfg(unix)]
fn codex_account(
    registry: &Registry,
    name: &ProfileName,
    json: bool,
    mut summary: Summary,
) -> Result<Summary, Error> {
    if json
        && summary.unverified
        && summary.metadata["profile"]["provider"] == "codex"
        && let Account::SignedIn { email, plan } = &mut summary.account
        && let Some(id) = summary.metadata["profile"]["id"].as_str()
        && let Some((found_email, found_plan)) =
            crate::registry::usage::data::live_client::codex_account(registry, name, id)?
    {
        *email = found_email.as_deref().and_then(parser::email);
        *plan = found_plan.and_then(parser::plan);
    }
    Ok(summary)
}

fn finish(
    metadata: Value,
    display_name: Option<String>,
    prepared: Prepared<'_>,
    json: bool,
    usage: Option<Value>,
    read_clock: i64,
) -> Result<Summary, Error> {
    let (admitted, row) = match prepared {
        Prepared::Observe(admitted, row) => (admitted, row),
        Prepared::Complete(account) => {
            return Ok(Summary {
                metadata,
                display_name,
                account,
                unverified: false,
                version: None,
                usage,
                read_clock,
            });
        }
    };
    let id = admitted.snapshot.target.profile.id;
    let guard = admission::acquire_auth_guard(&admitted.root, id).map_err(|error| match error {
        Error::AdmissionChanged => Error::Conflict,
        error => error,
    })?;
    let revalidate = || {
        admission::revalidate_guard(&admitted.root, id, &guard).map_err(|_| Error::Conflict)?;
        admission::revalidate(&admitted).map_err(|_| Error::Conflict)
    };
    let unverified = admitted.unverified;
    if !json {
        eprintln!("{}", admission::ROUTING_NOTICE);
        if unverified {
            eprintln!("{}", admission::UNVERIFIED_NOTICE);
        }
        if let Some(notice) = admission::credentials_notice(&admitted.plan.env_remove) {
            eprintln!("{notice}");
        }
        eprintln!("{}", admission::AUTH_NOTICE);
    }
    let captured = capture::run(&admitted.plan, DEADLINE.min(row.deadline), revalidate);
    let version = (!unverified).then_some(admitted.row.release);
    let account = match captured {
        Ok(capture::Captured::Cancelled(signal)) => {
            drop(guard);
            drop(admitted);
            capture::propagate(signal)?;
            return Err(Error::Conflict);
        }
        captured => {
            revalidate()?;
            match captured? {
                capture::Captured::Complete(exit, stdout, stderr) => {
                    (row.parser)(exit.code(), &stdout, &stderr)
                }
                capture::Captured::Incomplete => Account::Unknown,
                capture::Captured::Cancelled(_) => unreachable!(),
            }
        }
    };
    Ok(Summary {
        metadata,
        display_name,
        account,
        unverified,
        version,
        usage,
        read_clock,
    })
}

#[cfg(feature = "synthetic-launch")]
#[allow(
    dead_code,
    reason = "only the unpackaged synthetic driver injects a row"
)]
pub(crate) fn synthetic_row(sha256: [u8; 32]) -> StatusRow {
    use crate::registry::Provider;

    StatusRow {
        artifact: ArtifactRow {
            provider: Provider::Codex,
            release: "0.0.14-fixture",
            sha256,
            install_kind: "native-fixture",
            os: std::env::consts::OS,
            arch: std::env::consts::ARCH,
            operation: Operation::Status,
            interface: "invented-status-v1",
            backend: "no-auth-fixture",
            policy_revision: 1,
            argv: &["login", "status"],
            run_arg_vectors: &[],
            denied_env: &[],
            paths: &[],
            evidence: "test only",
        },
        parser: parser::invented,
        deadline: Duration::from_secs(4),
    }
}
