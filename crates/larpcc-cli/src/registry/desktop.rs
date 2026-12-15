use super::{Error, ProfileName, ProfileState, Provider, Registry, model::DesktopBinding, store};
use crate::{
    desktop::{self, CheckedApp, CheckedDirectory, CheckedSnapshot, SignatureCache},
    launch::admission::{AuthGuard, acquire_auth_guard},
    platform::{self, ObjectKind},
};
use std::{
    path::{Path, PathBuf},
    time::Duration,
};

fn directory(path: PathBuf) -> Result<CheckedDirectory, Error> {
    let ancestry = platform::anchor(&path)?;
    let object = platform::inspect(&path, ObjectKind::Directory)?.ok_or(Error::AdmissionChanged)?;
    Ok(CheckedDirectory {
        path,
        object,
        ancestry,
    })
}
fn desktop_admissible(provider: Provider, unverified_launch: bool) -> bool {
    desktop::app_identity(provider).verified || unverified_launch
}
fn binding_changed(
    old: Option<&DesktopBinding>,
    new: &DesktopBinding,
    replace: bool,
) -> Result<bool, Error> {
    match old {
        Some(old) if old == new => Ok(false),
        Some(old) if !replace => Err(Error::AlreadyBound {
            provider: new.provider,
            old: old.path.clone(),
        }),
        _ => Ok(true),
    }
}

impl Registry {
    pub(crate) fn desktop_target(
        &self,
        name: &ProfileName,
    ) -> Result<(CheckedSnapshot, CheckedApp, AuthGuard), Error> {
        self.desktop_target_with(name, |provider, path, cached| {
            desktop::validate_binding(provider, path, cached, false)
        })
    }

    pub(super) fn desktop_target_with(
        &self,
        name: &ProfileName,
        validate: impl FnOnce(
            Provider,
            &Path,
            Option<&SignatureCache>,
        ) -> Result<(CheckedApp, Option<SignatureCache>), Error>,
    ) -> Result<(CheckedSnapshot, CheckedApp, AuthGuard), Error> {
        let (id, revision) = {
            let (data, _lock) = store::snapshot(self.root(), self.expected)?;
            store::require_current_layout(&data)?;
            let p = data
                .profiles
                .iter()
                .find(|p| &p.name == name)
                .ok_or_else(|| Error::NotFound { name: name.clone() })?;
            if let Some(pin) = &self.alias_pin {
                if p.id != pin.profile_id() {
                    return Err(Error::AdmissionChanged);
                }
                pin.check(self.root(), &data)
                    .map_err(|_| Error::AdmissionChanged)?;
            }
            // Stage 29 (D66b): Claude.app opens only under the unverified-launch opt-in.
            // The revision check below refuses if the opt-in changes meanwhile.
            if !desktop_admissible(p.provider, data.unverified_launch) {
                return Err(Error::QualificationPending);
            }
            (p.id, data.revision)
        };
        // Lifecycle guard precedes registry lock and survives all native effects.
        let guard = acquire_auth_guard(self.root(), id)?;
        let (mut data, _lock) = store::snapshot(self.root(), self.expected)?;
        if _lock.is_none() {
            return Err(Error::AdmissionChanged);
        }
        if let Some(pin) = &self.alias_pin {
            pin.check(self.root(), &data)
                .map_err(|_| Error::AdmissionChanged)?;
        }
        if data.revision != revision {
            return Err(Error::AdmissionChanged);
        }
        let p = data
            .profiles
            .iter()
            .find(|p| p.id == id)
            .ok_or(Error::AdmissionChanged)?;
        if p.state != Some(ProfileState::Active) || !p.surfaces.is_some_and(|s| s.desktop) {
            return Err(Error::RecoveryRequired);
        }
        let b = data
            .desktop_bindings
            .iter()
            .find(|b| b.provider == p.provider)
            .ok_or(Error::Unbound {
                provider: p.provider,
            })?;
        let provider = p.provider;
        let recorded_version = b.recorded_version.clone();
        let path = b.path.clone();
        let slot = data.signature_cache(provider);
        let (app, cache) = validate(provider, &path, slot.as_ref())?;
        if cache != *slot {
            *slot = cache;
            let bytes = store::serialize(&data)?;
            app.recheck()?;
            store::persist(self.root(), &bytes, &mut false, &mut false)?;
        }
        let container = self.root().join("profiles").join(id.to_string());
        let snapshot = CheckedSnapshot {
            profile_id: id,
            provider,
            revision,
            recorded_version,
            root: directory(self.root().to_owned())?,
            cli: directory(container.join("cli"))?,
            desktop: directory(container.join("desktop"))?,
            container: directory(container)?,
        };
        self.observed.set(Some(revision));
        Ok((snapshot, app, guard))
    }
    pub(crate) fn recheck_desktop(
        &self,
        snapshot: &CheckedSnapshot,
        binding_path: &Path,
    ) -> Result<(), Error> {
        let (data, _lock) = store::snapshot(self.root(), self.expected)?;
        if let Some(pin) = &self.alias_pin {
            if snapshot.profile_id != pin.profile_id() {
                return Err(Error::AdmissionChanged);
            }
            pin.check(self.root(), &data)
                .map_err(|_| Error::AdmissionChanged)?;
        }
        if snapshot.root.path != self.root() || data.revision != snapshot.revision {
            return Err(Error::AdmissionChanged);
        }
        store::require_current_layout(&data)?;
        if !data.profiles.iter().any(|p| {
            p.id == snapshot.profile_id
                && p.provider == snapshot.provider
                && p.state == Some(ProfileState::Active)
                && p.surfaces.is_some_and(|s| s.desktop)
        }) || !data.desktop_bindings.iter().any(|b| {
            b.provider == snapshot.provider
                && b.path == binding_path
                && b.recorded_version == snapshot.recorded_version
        }) {
            return Err(Error::AdmissionChanged);
        }
        Ok(())
    }
    pub(crate) fn bind_desktop(
        &self,
        provider: Provider,
        path: PathBuf,
        recorded_version: Option<String>,
        replace: bool,
    ) -> Result<bool, Error> {
        let _lock = store::lock(self.root(), Duration::from_secs(10))?;
        let mut data = store::load(self.root())?;
        store::precondition(&data, self.expected)?;
        store::require_current_layout(&data)?;
        if recorded_version
            .as_deref()
            .is_some_and(|v| super::parse_recorded_version(v).is_err())
        {
            return Err(Error::InvalidVersionLabel);
        }
        if !desktop_admissible(provider, data.unverified_launch) {
            return Err(Error::QualificationPending);
        }
        let (checked, cache) = desktop::validate_binding(provider, &path, None, true)?;
        let binding = DesktopBinding {
            provider,
            path,
            recorded_version,
        };
        let old = data
            .desktop_bindings
            .iter()
            .position(|b| b.provider == provider);
        if !binding_changed(old.map(|i| &data.desktop_bindings[i]), &binding, replace)? {
            *data.signature_cache(provider) = cache;
            let bytes = store::serialize(&data)?;
            checked.recheck()?;
            store::persist(self.root(), &bytes, &mut false, &mut false)?;
            self.observed.set(Some(data.revision));
            return Ok(false);
        }
        *data.signature_cache(provider) = cache;
        if let Some(i) = old {
            data.desktop_bindings[i] = binding;
        } else {
            data.desktop_bindings.push(binding);
        }
        data.revision = data.revision.checked_add(1).ok_or(Error::Exhausted)?;
        let bytes = store::serialize(&data)?;
        checked.recheck()?;
        store::persist(self.root(), &bytes, &mut false, &mut false)?;
        self.observed.set(Some(data.revision));
        Ok(true)
    }
    pub(crate) fn open_desktop(
        &self,
        name: &ProfileName,
        json: bool,
    ) -> Result<desktop::DesktopReceipt, Error> {
        desktop::open_preflight()?;
        let (snapshot, app, _guard) = self.desktop_target(name)?;
        let target = desktop::ValidatedDesktopTarget::from_checked(snapshot, app)?;
        if let desktop::Activity::Unknown(_) = desktop::activity_for(&target) {
            // D75: Claude.app is found by process arguments; unclear never launches a copy.
            return Err(match target.snapshot().provider {
                Provider::Claude => Error::DesktopUnclear,
                Provider::Codex => Error::AdmissionChanged,
            });
        }
        desktop::open_target(
            &target,
            || self.recheck_desktop(target.snapshot(), target.binding_path()),
            |message| {
                if !json {
                    eprintln!("warning: {message}");
                }
            },
        )
        .inspect(|receipt| {
            if receipt.unverified && !json {
                eprintln!("{}", crate::launch::admission::UNVERIFIED_NOTICE);
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn stage09_desktop_rebind_requires_replace_without_native_validation() {
        let old = DesktopBinding {
            provider: Provider::Codex,
            path: PathBuf::from("old.app"),
            recorded_version: Some("1.0".into()),
        };
        let new = DesktopBinding {
            path: PathBuf::from("new.app"),
            ..old.clone()
        };
        assert!(
            matches!(binding_changed(Some(&old),&new,false),Err(Error::AlreadyBound{provider:Provider::Codex,old:path}) if path==old.path)
        );
        assert!(!binding_changed(Some(&old), &old, false).unwrap());
        assert!(binding_changed(Some(&old), &new, true).unwrap());
    }
}
