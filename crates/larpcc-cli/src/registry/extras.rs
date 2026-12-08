use super::{Error, Profile, ProfileName, ProfileState, Registry, store};
use crate::launch::admission::{self, ArtifactRow};
use serde_json::{Value, json};
use std::{fs, time::Duration};

pub(crate) enum Edit {
    DisplayName(Option<String>),
    LaunchArgs(Option<Vec<String>>),
}

pub(crate) fn valid_label(label: &str) -> bool {
    (1..=64).contains(&label.len())
        && !label.starts_with(' ')
        && !label.ends_with(' ')
        && label
            .bytes()
            .all(|b| (b' '..=b'~').contains(&b) && b != b'@')
}

pub(crate) fn valid_args<T: AsRef<str>>(args: &[T]) -> bool {
    (1..=16).contains(&args.len())
        && args.iter().all(|arg| {
            let arg = arg.as_ref();
            (1..=128).contains(&arg.len()) && arg != "--" && !arg.chars().any(char::is_control)
        })
}

fn selected<'a>(data: &'a store::Data, name: &ProfileName) -> Result<&'a Profile, Error> {
    data.profiles
        .iter()
        .find(|p| &p.name == name)
        .ok_or_else(|| Error::NotFound { name: name.clone() })
}

impl Registry {
    pub(crate) fn profile_extras(&self, name: &ProfileName) -> Result<Value, Error> {
        let (data, _lock) = store::snapshot(self.root(), self.expected)?;
        let profile = selected(&data, name)?;
        self.observed.set(Some(data.revision));
        Ok(json!({
            "profile_id": profile.id.to_string(),
            "name": profile.name,
            "display_name": profile.display_name,
            "launch_args": profile.launch_args.as_deref().unwrap_or_default(),
        }))
    }

    pub(crate) fn edit_profile_extras(
        &self,
        name: &ProfileName,
        edit: Edit,
        rows: &[ArtifactRow],
    ) -> Result<Value, Error> {
        let root = self.root();
        let _ancestors = crate::platform::anchor(root)?.ancestors;
        let _lock = store::lock(root, Duration::from_secs(10))?;
        let mut data = store::load_unchecked(root)?;
        store::precondition(&data, self.expected)?;
        if crate::share::pending(root) {
            return Err(Error::RecoveryRequired);
        }
        store::require_current_layout(&data)?;
        let profile = selected(&data, name)?;
        if profile.state == Some(ProfileState::Deleting) {
            return Err(Error::RecoveryRequired);
        }

        let changed = match &edit {
            Edit::DisplayName(label) => {
                if label.as_deref().is_some_and(|v| !valid_label(v)) {
                    return Err(Error::InvalidProfileExtras);
                }
                &profile.display_name != label
            }
            Edit::LaunchArgs(args) => {
                if let Some(args) = args {
                    if !valid_args(args) {
                        return Err(Error::InvalidProfileExtras);
                    }
                    let provider = profile.provider;
                    let binding = data.bindings.iter().find(|b| b.provider == provider);
                    admission::qualify_default_args(root, provider, binding, args, rows)?;
                }
                &profile.launch_args != args
            }
        };
        let id = profile.id;
        if changed {
            if data.version == 3 {
                super::alias::verify_v4_helpers(root, &data)
                    .and_then(|()| super::usage::verify_no_capture_dependency(root))
                    .map_err(|_| Error::UnverifiedProfileHelpers)?;
                data.version = 4;
            }
            let profile = data
                .profiles
                .iter_mut()
                .find(|p| p.id == id)
                .ok_or(Error::Conflict)?;
            match edit {
                Edit::DisplayName(label) => profile.display_name = label,
                Edit::LaunchArgs(args) => profile.launch_args = args,
            }
            data.revision = data.revision.checked_add(1).ok_or(Error::Exhausted)?;
            let bytes = store::serialize(&data)?;
            let (mut applied, mut created) = (false, false);
            if let Err(error) = store::persist(root, &bytes, &mut applied, &mut created) {
                if created && !applied {
                    let _ = fs::remove_file(root.join("registry.json.tmp"));
                }
                return Err(Error::ProfileExtrasWrite(Box::new(error)));
            }
        }
        self.observed.set(Some(data.revision));
        Ok(json!({"changed": changed, "profile_id": id.to_string(), "name": name, "warnings": []}))
    }
}
