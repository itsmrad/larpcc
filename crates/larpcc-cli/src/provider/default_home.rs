//! Stage 24: locate each provider's own default home without reading it.
//! Only the home path itself (and Claude's `~/.claude.json`) is ever passed to
//! `stat`; nothing inside a home is opened, read, hashed or listed.
use crate::registry::{Error, ProfileName, Provider, Registry};
use serde_json::{Value, json};
use std::{ffi::OsString, path::PathBuf};

#[derive(Clone, Debug, PartialEq, Eq)]
// Only `present` is read on Windows; the rest feeds macOS/Linux detection.
#[cfg_attr(not(unix), allow(dead_code))]
pub(crate) struct DefaultHome {
    pub provider: Provider,
    pub path: PathBuf,
    pub from_env: bool,
    pub present: bool,
    pub owner_matches: Option<bool>,
    pub config_present: Option<bool>,
}

fn absolute(value: Option<OsString>) -> Option<PathBuf> {
    value
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
}

/// `None` when neither the override variable nor `HOME` gives an absolute path.
pub(crate) fn locate(
    provider: Provider,
    env: &impl Fn(&str) -> Option<OsString>,
) -> Option<DefaultHome> {
    let (variable, leaf) = match provider {
        Provider::Claude => ("CLAUDE_CONFIG_DIR", ".claude"),
        Provider::Codex => ("CODEX_HOME", ".codex"),
    };
    let home = absolute(env("HOME"));
    let (path, from_env) = match absolute(env(variable)) {
        Some(path) => (path, true),
        None => (home.as_ref()?.join(leaf), false),
    };
    // stat (following a dotfile symlink) of the home path only.
    let metadata = std::fs::metadata(&path).ok().filter(|m| m.is_dir());
    let present = metadata.is_some();
    #[cfg(unix)]
    let owner_matches = metadata.map(|m| {
        use std::os::unix::fs::MetadataExt;
        // SAFETY: geteuid takes no arguments and has no memory safety preconditions.
        m.uid() == unsafe { libc::geteuid() }
    });
    #[cfg(not(unix))]
    let owner_matches: Option<bool> = None;
    let config_present = match provider {
        // Presence only: lstat, never opened.
        Provider::Claude => home.map(|h| std::fs::symlink_metadata(h.join(".claude.json")).is_ok()),
        Provider::Codex => None,
    };
    Some(DefaultHome {
        provider,
        path,
        from_env,
        present,
        owner_matches,
        config_present,
    })
}

fn env(key: &str) -> Option<OsString> {
    std::env::var_os(key)
}

pub(crate) fn default_name(provider: Provider) -> ProfileName {
    ProfileName::parse(match provider {
        Provider::Claude => "claude-default",
        Provider::Codex => "codex-default",
    })
    .expect("fixed default names are valid")
}

/// `provider.detect` rows, Claude before Codex. Detection is macOS/Linux only.
#[cfg(unix)]
pub(crate) fn rows(
    externals: &[crate::registry::ExternalProfile],
    provider: Option<Provider>,
) -> Value {
    Value::Array(
        Provider::ALL
            .into_iter()
            .filter(|p| provider.is_none_or(|wanted| wanted == *p))
            .filter_map(|p| locate(p, &env))
            .map(|home| {
                let profile = externals.iter().find(|e| e.provider == home.provider);
                json!({
                    "provider": home.provider,
                    "path": home.path.to_string_lossy(),
                    "source": if home.from_env { "env" } else { "default" },
                    "present": home.present,
                    "owner_matches": home.owner_matches,
                    "config_present": home.config_present,
                    "account": "unknown",
                    "adopted": profile.is_some(),
                    "profile": profile.map(|e| json!({"id": e.id.to_string(), "name": e.name})),
                })
            })
            .collect(),
    )
}

/// `profile adopt`: an explicit provider is strict; `None` adopts every present home.
pub(crate) fn adopt(
    registry: &Registry,
    provider: Option<Provider>,
    name: Option<ProfileName>,
) -> Result<Value, Error> {
    let strict = provider.is_some();
    let mut requests = Vec::new();
    let mut missing = Vec::new();
    for p in Provider::ALL {
        if provider.is_some_and(|wanted| wanted != p) {
            continue;
        }
        if locate(p, &env).is_some_and(|home| home.present) {
            requests.push((p, name.clone().unwrap_or_else(|| default_name(p))));
        } else if strict {
            return Err(Error::DefaultHomeMissing { provider: p });
        } else {
            missing.push((p, "not_present"));
        }
    }
    let (adopted, mut skipped) = registry.adopt(requests, strict)?;
    skipped.extend(missing);
    skipped.sort_by_key(|(p, _)| Provider::ALL.iter().position(|q| q == p));
    Ok(json!({
        "adopted": adopted.iter().map(|e| json!({
            "id": e.id.to_string(), "name": e.name, "provider": e.provider, "home": "external",
        })).collect::<Vec<_>>(),
        "skipped": skipped.iter().map(|(p, reason)| json!({"provider": p, "reason": reason})).collect::<Vec<_>>(),
    }))
}

pub(crate) fn adopt_human(data: &Value) -> String {
    use std::fmt::Write;
    let mut output = String::new();
    for row in data["adopted"].as_array().into_iter().flatten() {
        let _ = writeln!(
            output,
            "Adopted {} (ID {}) for the existing {} default home. Larp CC will never modify it.",
            row["name"].as_str().unwrap_or_default(),
            row["id"].as_str().unwrap_or_default(),
            row["provider"].as_str().unwrap_or_default(),
        );
    }
    for row in data["skipped"].as_array().into_iter().flatten() {
        let reason = match row["reason"].as_str() {
            Some("not_present") => "no default home found",
            Some("already_adopted") => "already adopted",
            _ => "the default name is taken; use profile adopt PROVIDER --name NAME",
        };
        let _ = writeln!(
            output,
            "Skipped {}: {reason}.",
            row["provider"].as_str().unwrap_or_default()
        );
    }
    if output.is_empty() {
        output.push_str("Nothing to adopt.\n");
    }
    output
}

pub(crate) fn human(rows: &Value) -> String {
    use std::fmt::Write;
    let mut output = String::new();
    for row in rows.as_array().into_iter().flatten() {
        let state = match (row["present"] == true, row["profile"]["name"].as_str()) {
            (_, Some(name)) => format!("adopted as {}", crate::registry::display::text(name)),
            (true, None) => "present, not adopted".into(),
            (false, None) => "not found".into(),
        };
        let _ = writeln!(
            output,
            "{} default home: {} ({state})",
            row["provider"].as_str().unwrap_or_default(),
            crate::registry::display::text(row["path"].as_str().unwrap_or_default()),
        );
    }
    output
}
