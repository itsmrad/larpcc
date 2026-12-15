use crate::platform::FileIdentity;
use std::{ffi::OsString, path::PathBuf};
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LaunchPlan {
    pub executable: PathBuf,
    pub argv0: OsString,
    pub argv: Vec<OsString>,
    pub cwd: Option<PathBuf>,
    pub env_delta: Vec<(OsString, OsString)>,
    /// Inherited variables the child must not see (stage 29 ambient credentials).
    pub env_remove: Vec<OsString>,
    pub identity: FileIdentity,
}
