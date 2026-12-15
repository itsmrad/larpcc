use super::{json, operational_error, write_output};
use crate::{
    launch::admission::ArtifactRow,
    registry::{Error, ProfileName, Registry, extras::Edit},
};
use clap::Args;
use serde_json::Value;
use std::{ffi::OsString, io, process::ExitCode};

pub(super) const SHOW: &str = "profile.show.extras";
pub(super) const DISPLAY_NAME: &str = "profile.display-name";
pub(super) const LAUNCH_ARGS: &str = "profile.launch-args";

#[derive(Args)]
pub(super) struct DisplayName {
    /// Profile name
    name: ProfileName,
    /// Display label (1–64 printable ASCII bytes)
    label: Option<OsString>,
    /// Literal label following --
    #[arg(last = true, value_name = "LABEL", conflicts_with = "label")]
    literal: Option<OsString>,
    /// Clear the display label
    #[arg(long, conflicts_with_all = ["label", "literal"])]
    clear: bool,
}

#[derive(Args)]
pub(super) struct LaunchArgs {
    /// Profile name
    name: ProfileName,
    /// Complete argument vector following --
    #[arg(last = true, value_name = "ARG")]
    args: Vec<OsString>,
    /// Clear the default launch arguments
    #[arg(long, conflicts_with = "args")]
    clear: bool,
}

impl DisplayName {
    pub(super) fn target_profile(&self) -> &ProfileName {
        &self.name
    }
    pub(super) fn edit(self, separator: bool) -> Result<(ProfileName, Edit), Error> {
        let value = match (self.clear, separator, self.label, self.literal) {
            (true, false, None, None) => None,
            (false, false, Some(label), None) | (false, true, None, Some(label)) => Some(
                label
                    .into_string()
                    .map_err(|_| Error::InvalidProfileExtras)?,
            ),
            _ => return Err(Error::InvalidProfileExtras),
        };
        Ok((self.name, Edit::DisplayName(value)))
    }
}

impl LaunchArgs {
    pub(super) fn target_profile(&self) -> &ProfileName {
        &self.name
    }
    pub(super) fn edit(self, separator: bool) -> Result<(ProfileName, Edit), Error> {
        let value = match (self.clear, separator, self.args.is_empty()) {
            (true, false, true) => None,
            (false, true, false) => Some(
                self.args
                    .into_iter()
                    .map(OsString::into_string)
                    .collect::<Result<Vec<_>, _>>()
                    .map_err(|_| Error::InvalidProfileExtras)?,
            ),
            _ => return Err(Error::InvalidProfileExtras),
        };
        Ok((self.name, Edit::LaunchArgs(value)))
    }
}

pub(super) fn edit_output(
    command: &str,
    json: bool,
    expected: Option<u64>,
    edit: Result<(ProfileName, Edit), Error>,
    rows: &[ArtifactRow],
) -> ExitCode {
    output(
        command,
        json,
        expected,
        edit.map(|(name, edit)| move |r: &Registry| r.edit_profile_extras(&name, edit, rows)),
    )
}

pub(super) fn show_output(json: bool, expected: Option<u64>, name: ProfileName) -> ExitCode {
    if !json {
        return super::json_or_usage(
            false,
            SHOW,
            "usage",
            "Profile extras inspection requires --json.",
        );
    }
    output(
        SHOW,
        true,
        expected,
        Ok(|r: &Registry| r.profile_extras(&name)),
    )
}

fn output(
    command: &str,
    json: bool,
    expected: Option<u64>,
    execute: Result<impl FnOnce(&Registry) -> Result<Value, Error>, Error>,
) -> ExitCode {
    let result = execute.and_then(|execute| {
        let registry = Registry::locate()?.expecting(expected);
        let data = execute(&registry)?;
        Ok((data, registry.revision()))
    });
    match result {
        Ok((data, revision)) if json => json::json_success(command, revision, data),
        Ok((data, _)) => {
            let message = if data["changed"] == true {
                "Profile updated.\n"
            } else {
                "Profile already up to date.\n"
            };
            write_output(
                message.as_bytes(),
                &mut io::stdout().lock(),
                &mut io::stderr().lock(),
            )
        }
        Err(error) if json => json::failure(command, error),
        Err(error) => operational_error(error),
    }
}
