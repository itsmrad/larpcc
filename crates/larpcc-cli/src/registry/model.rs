use super::NameError;
use serde::{Deserialize, Serialize};
use std::{fmt, path::PathBuf, str::FromStr};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Provider {
    Claude,
    Codex,
}
impl Provider {
    pub const ALL: [Provider; 2] = [Provider::Claude, Provider::Codex];
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Claude => "claude",
            Self::Codex => "codex",
        }
    }
}
impl fmt::Display for Provider {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}
impl FromStr for Provider {
    type Err = ();
    fn from_str(s: &str) -> Result<Self, ()> {
        match s {
            "claude" => Ok(Self::Claude),
            "codex" => Ok(Self::Codex),
            _ => Err(()),
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct ProfileId(u64);
impl ProfileId {
    pub(super) fn new(value: u64) -> Self {
        Self(value)
    }
    pub fn get(self) -> u64 {
        self.0
    }
}
impl fmt::Display for ProfileId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
#[serde(transparent)]
pub struct ProfileName(String);
impl ProfileName {
    pub fn parse(s: &str) -> Result<Self, NameError> {
        if s.is_empty()
            || s.len() > 32
            || !s.as_bytes()[0].is_ascii_lowercase()
            || !s
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'_')
        {
            return Err(NameError::Invalid { input: s.into() });
        }
        if matches!(s, "con" | "prn" | "aux" | "nul")
            || (s.len() == 4
                && (s.starts_with("com") || s.starts_with("lpt"))
                && matches!(s.as_bytes()[3], b'1'..=b'9'))
        {
            return Err(NameError::Reserved { input: s.into() });
        }
        Ok(Self(s.into()))
    }
    // Existing names remain addressable, including legacy registries using `larp`.
    pub fn parse_new(s: &str) -> Result<Self, NameError> {
        let name = Self::parse(s)?;
        if s == "larp" {
            return Err(NameError::Reserved { input: s.into() });
        }
        Ok(name)
    }
    pub fn as_str(&self) -> &str {
        &self.0
    }
}
impl FromStr for ProfileName {
    type Err = NameError;
    fn from_str(s: &str) -> Result<Self, NameError> {
        Self::parse(s)
    }
}
impl fmt::Display for ProfileName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}
impl<'de> Deserialize<'de> for ProfileName {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        Self::parse(&String::deserialize(d)?).map_err(serde::de::Error::custom)
    }
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Profile {
    pub id: ProfileId,
    pub name: ProfileName,
    pub provider: Provider,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub surfaces: Option<Surfaces>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub state: Option<ProfileState>,
    #[serde(default)]
    pub deletion_transaction: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub launch_args: Option<Vec<String>>,
}
/// An adopted provider default home (registry v5). Larp CC records only the
/// identity; the home itself is never created, read, moved or deleted.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExternalProfile {
    pub id: ProfileId,
    pub name: ProfileName,
    pub provider: Provider,
    /// The home as seen at adoption. Detection reports `drifted` and a future
    /// launch refuses when the current default home has another identity.
    pub home: ExternalHome,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExternalHome {
    pub path: PathBuf,
    pub dev: u64,
    pub ino: u64,
}
/// One provider's home to adopt, already checked by the caller.
#[derive(Clone, Debug)]
pub struct AdoptRequest {
    pub provider: Provider,
    pub name: ProfileName,
    pub path: PathBuf,
    pub dev: u64,
    pub ino: u64,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Surfaces {
    pub cli: bool,
    pub desktop: bool,
}
impl Default for Surfaces {
    fn default() -> Self {
        Self {
            cli: true,
            desktop: false,
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ProfileState {
    Active,
    Deleting,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Surface {
    Cli,
    Desktop,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Alias {
    pub name: ProfileName,
    pub profile_id: ProfileId,
    pub surface: Surface,
    /// Lowercase SHA-256 of the exact adjacent receipt bytes, owned independently of `<root>/bin`.
    pub receipt: String,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DesktopBinding {
    pub provider: Provider,
    pub path: PathBuf,
    pub recorded_version: Option<String>,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DirStatus {
    Ok,
    Missing,
    Unsafe(String),
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProfileEntry {
    pub profile: Profile,
    pub state_dir: PathBuf,
    pub status: DirStatus,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Binding {
    pub provider: Provider,
    pub executable: PathBuf,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BindingState {
    Unbound,
    Ok(Binding),
    Invalid(Binding, String),
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BindOutcome {
    Bound,
    Unchanged,
    Replaced { old: PathBuf },
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LaunchTarget {
    pub profile: Profile,
    pub state_dir: PathBuf,
    pub stored_executable: PathBuf,
    pub resolved_executable: PathBuf,
    pub identity: crate::platform::FileIdentity,
}

/// Recorded labels are bounded metadata, never executable qualification.
pub(crate) fn parse_recorded_version(value: &str) -> Result<String, &'static str> {
    if value.is_empty()
        || value.len() > 128
        || !value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._+-".contains(&b))
    {
        return Err("expected 1-128 ASCII letters, digits, '.', '_', '+', or '-'");
    }
    Ok(value.to_owned())
}
