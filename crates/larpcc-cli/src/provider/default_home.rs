//! Stage 24: locate each provider's own default home without reading it.
//! Only `stat` and symlink resolution of the home path itself, its ancestors,
//! the data root's ancestors, `$HOME`, and Claude's `~/.claude.json` are used;
//! nothing inside a home is opened, read, hashed or listed.
use crate::registry::{Error, ProfileName, Provider, Registry};
use serde_json::{Value, json};

pub(crate) const SUPPORTED: bool = cfg!(unix);
pub(crate) const UNSUPPORTED_MESSAGE: &str = "Profile adoption is supported on macOS and Linux.";

/// Why a located home may not be adopted. The wire names are fixed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(not(unix), allow(dead_code, reason = "adoption is macOS/Linux only"))]
pub(crate) enum Refusal {
    /// The override variable is set but not an absolute path.
    RelativeEnv,
    /// The home is, contains, or lies inside the Larp CC data root.
    DataRootOverlap,
    /// The home is `$HOME` or one of its ancestors.
    HomeDir,
    /// Both providers resolve to the same directory, or one contains the other.
    SharedHome,
    /// Another user owns the home.
    NotOwned,
}
impl Refusal {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::RelativeEnv => "relative_env",
            Self::DataRootOverlap => "data_root_overlap",
            Self::HomeDir => "home_dir",
            Self::SharedHome => "shared_home",
            Self::NotOwned => "not_owned",
        }
    }
}

#[cfg_attr(not(unix), allow(dead_code, reason = "adoption is macOS/Linux only"))]
pub(crate) fn default_name(provider: Provider) -> ProfileName {
    ProfileName::parse(match provider {
        Provider::Claude => "claude-default",
        Provider::Codex => "codex-default",
    })
    .expect("fixed default names are valid")
}

#[cfg(unix)]
mod unix {
    use super::Refusal;
    use crate::registry::Provider;
    use std::{
        ffi::OsString,
        fs,
        os::unix::fs::MetadataExt,
        path::{Path, PathBuf},
    };

    pub(crate) type Identity = (u64, u64);

    #[derive(Clone, Debug)]
    pub(crate) struct DefaultHome {
        pub provider: Provider,
        pub path: PathBuf,
        pub from_env: bool,
        pub present: bool,
        pub owner_matches: Option<bool>,
        pub config_present: Option<bool>,
        pub identity: Option<Identity>,
        pub refusal: Option<Refusal>,
        /// The data root is this home or lies inside it, so any registry write
        /// would land in the home.
        pub contains_root: bool,
    }

    fn identity(path: &Path) -> Option<Identity> {
        fs::metadata(path).ok().map(|m| (m.dev(), m.ino()))
    }

    /// Identities of the resolved path and all its ancestors. A missing path
    /// uses its deepest existing ancestor (where it would be created).
    fn chain(path: &Path) -> Vec<Identity> {
        let existing = path.ancestors().find_map(|p| fs::canonicalize(p).ok());
        existing
            .iter()
            .flat_map(|p| p.ancestors())
            .filter_map(identity)
            .collect()
    }

    fn locate(provider: Provider, env: &impl Fn(&str) -> Option<OsString>) -> Option<DefaultHome> {
        let (variable, leaf) = match provider {
            Provider::Claude => ("CLAUDE_CONFIG_DIR", ".claude"),
            Provider::Codex => ("CODEX_HOME", ".codex"),
        };
        let home = env("HOME")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .filter(|p| p.is_absolute());
        let config_present = match provider {
            // Presence only: lstat, never opened.
            Provider::Claude => home
                .as_ref()
                .map(|h| fs::symlink_metadata(h.join(".claude.json")).is_ok()),
            Provider::Codex => None,
        };
        let (path, from_env) = match env(variable).filter(|v| !v.is_empty()) {
            Some(value) => (PathBuf::from(value), true),
            None => (home?.join(leaf), false),
        };
        if !path.is_absolute() {
            return Some(DefaultHome {
                provider,
                path,
                from_env,
                present: false,
                owner_matches: None,
                config_present,
                identity: None,
                refusal: Some(Refusal::RelativeEnv),
                contains_root: false,
            });
        }
        // stat (following a dotfile symlink) of the home path only.
        let metadata = fs::metadata(&path).ok().filter(|m| m.is_dir());
        Some(DefaultHome {
            provider,
            from_env,
            present: metadata.is_some(),
            // SAFETY: geteuid takes no arguments and has no memory safety preconditions.
            owner_matches: metadata
                .as_ref()
                .map(|m| m.uid() == unsafe { libc::geteuid() }),
            config_present,
            identity: metadata.as_ref().map(|m| (m.dev(), m.ino())),
            refusal: None,
            contains_root: false,
            path,
        })
    }

    /// Both providers' homes with refusals computed against the data root,
    /// `$HOME` and each other. Precedence: overlap, home dir, shared, owner.
    pub(crate) fn locate_all(
        root: &Path,
        env: &impl Fn(&str) -> Option<OsString>,
    ) -> Vec<DefaultHome> {
        let mut homes: Vec<_> = Provider::ALL
            .into_iter()
            .filter_map(|p| locate(p, env))
            .collect();
        let root_identity = identity(root);
        let root_chain = chain(root);
        let user_chain = env("HOME")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
            .map(|p| chain(&p))
            .unwrap_or_default();
        let chains: Vec<_> = homes
            .iter()
            .map(|h| {
                if h.present {
                    chain(&h.path)
                } else {
                    Vec::new()
                }
            })
            .collect();
        for index in 0..homes.len() {
            let Some(id) = homes[index].identity.filter(|_| homes[index].present) else {
                continue;
            };
            let other = (0..homes.len()).filter(|i| *i != index).find_map(|i| {
                homes[i]
                    .identity
                    .filter(|_| homes[i].present)
                    .map(|o| (o, &chains[i]))
            });
            homes[index].contains_root = root_chain.contains(&id);
            homes[index].refusal = if homes[index].contains_root
                || root_identity.is_some_and(|r| chains[index].contains(&r))
            {
                Some(Refusal::DataRootOverlap)
            } else if user_chain.contains(&id) {
                Some(Refusal::HomeDir)
            } else if other.is_some_and(|(o, other_chain)| {
                chains[index].contains(&o) || other_chain.contains(&id)
            }) {
                Some(Refusal::SharedHome)
            } else if homes[index].owner_matches == Some(false) {
                Some(Refusal::NotOwned)
            } else {
                None
            };
        }
        homes
    }

    pub(crate) fn env(key: &str) -> Option<OsString> {
        std::env::var_os(key)
    }
}

/// `provider.detect` rows, Claude before Codex. Detection is macOS/Linux only.
/// `adopted` requires the recorded identity; any other recorded home is `drifted`.
#[cfg(unix)]
pub(crate) fn rows(
    registry: &Registry,
    externals: &[crate::registry::ExternalProfile],
    provider: Option<Provider>,
) -> Value {
    Value::Array(
        unix::locate_all(registry.root(), &unix::env)
            .into_iter()
            .filter(|h| provider.is_none_or(|wanted| wanted == h.provider))
            .map(|home| {
                let profile = externals.iter().find(|e| e.provider == home.provider);
                let matches = profile.is_some_and(|e| {
                    home.present && home.identity == Some((e.home.dev, e.home.ino))
                });
                json!({
                    "provider": home.provider,
                    "path": home.path.to_string_lossy(),
                    "source": if home.from_env { "env" } else { "default" },
                    "present": home.present,
                    "owner_matches": home.owner_matches,
                    "config_present": home.config_present,
                    "account": "unknown",
                    "refusal": home.refusal.map(Refusal::as_str),
                    "adopted": matches,
                    "drifted": profile.is_some() && !matches,
                    "profile": profile.map(|e| json!({"id": e.id.to_string(), "name": e.name})),
                })
            })
            .collect(),
    )
}

/// `profile adopt`: an explicit provider is strict (errors); `None` adopts every
/// eligible home and reports the rest as skipped.
#[cfg(unix)]
pub(crate) fn adopt(
    registry: &Registry,
    provider: Option<Provider>,
    name: Option<ProfileName>,
) -> Result<Value, Error> {
    let strict = provider.is_some();
    let homes = unix::locate_all(registry.root(), &unix::env);
    // Adopting anything would write the registry into a provider home.
    if let Some(home) = homes.iter().find(|h| h.contains_root) {
        return Err(Error::UnsafeHome {
            provider: home.provider,
            reason: Refusal::DataRootOverlap.as_str(),
        });
    }
    let mut requests = Vec::new();
    let mut refused = Vec::new();
    for p in Provider::ALL {
        if provider.is_some_and(|wanted| wanted != p) {
            continue;
        }
        let home = homes.iter().find(|h| h.provider == p);
        let reason = match home {
            Some(h) if h.refusal.is_some() => h.refusal.map(Refusal::as_str).unwrap_or_default(),
            Some(h) if h.present => {
                let (dev, ino) = h
                    .identity
                    .ok_or(Error::DefaultHomeMissing { provider: p })?;
                requests.push(crate::registry::AdoptRequest {
                    provider: p,
                    name: name.clone().unwrap_or_else(|| default_name(p)),
                    path: h.path.clone(),
                    dev,
                    ino,
                });
                continue;
            }
            _ => "not_present",
        };
        if strict {
            return Err(match reason {
                "not_present" => Error::DefaultHomeMissing { provider: p },
                "not_owned" => Error::HomeNotOwned { provider: p },
                reason => Error::UnsafeHome {
                    provider: p,
                    reason,
                },
            });
        }
        refused.push((p, reason));
    }
    let (adopted, mut skipped) = registry.adopt(requests, strict)?;
    skipped.extend(refused);
    skipped.sort_by_key(|(p, _)| Provider::ALL.iter().position(|q| q == p));
    Ok(json!({
        "adopted": adopted.iter().map(|e| json!({
            "id": e.id.to_string(), "name": e.name, "provider": e.provider, "home": "external",
        })).collect::<Vec<_>>(),
        "skipped": skipped.iter().map(|(p, reason)| json!({"provider": p, "reason": reason})).collect::<Vec<_>>(),
    }))
}

#[cfg(not(unix))]
pub(crate) fn adopt(
    _registry: &Registry,
    _provider: Option<Provider>,
    _name: Option<ProfileName>,
) -> Result<Value, Error> {
    Err(Error::Unsupported)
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
            Some("name_taken") => {
                "the default name is taken; use profile adopt PROVIDER --name NAME"
            }
            Some("not_owned") => "the home is owned by another user",
            Some("relative_env") => "its override variable is not an absolute path",
            Some("data_root_overlap") => "the home overlaps the Larp CC data directory",
            Some("home_dir") => "the home is your home directory or contains it",
            _ => "both providers share one home",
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
        let state = match (
            row["profile"]["name"].as_str(),
            row["drifted"] == true,
            row["refusal"].as_str(),
            row["present"] == true,
        ) {
            (Some(name), false, ..) => {
                format!("adopted as {}", crate::registry::display::text(name))
            }
            (Some(name), true, ..) => format!(
                "{} no longer matches this home",
                crate::registry::display::text(name)
            ),
            (None, _, Some(refusal), _) => format!("cannot be adopted: {refusal}"),
            (None, _, None, true) => "present, not adopted".into(),
            (None, _, None, false) => "not found".into(),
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
