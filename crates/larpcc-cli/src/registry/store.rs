use super::{
    Error, Profile, ProfileEntry, ProfileId, ProfileName, Provider,
    paths::{self, io},
};
use serde::{Deserialize, Serialize};
use std::{
    collections::HashSet,
    fs::{self, File},
    io::{Read, Write},
    path::Path,
    thread,
    time::{Duration, Instant},
};
pub(super) const LIMIT: usize = 1_048_576;
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Data {
    pub version: u64,
    pub revision: u64,
    pub next_id: u64,
    pub profiles: Vec<Profile>,
    #[serde(default)]
    pub bindings: Vec<super::Binding>,
    #[serde(default)]
    pub aliases: Vec<super::model::Alias>,
    #[serde(default)]
    pub desktop_bindings: Vec<super::model::DesktopBinding>,
    /// ChatGPT.app's cached signature verdict (stage 09).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub desktop_signature_cache: Option<crate::desktop::SignatureCache>,
    /// Claude.app's own slot (stage 29b), so the two apps never evict each other.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub claude_desktop_signature_cache: Option<crate::desktop::SignatureCache>,
    /// Adopted provider default homes (v5). Managed-profile code never iterates them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub external_profiles: Vec<super::model::ExternalProfile>,
    /// Stage 29 opt-in (Unix): admit run, sign-in, status and LIVE usage without a
    /// qualification row, and Claude.app desktop dispatch on macOS (stage 29b).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub unverified_launch: bool,
}
impl Data {
    /// Each provider's app has its own verdict slot; the other slot is never consulted.
    pub(super) fn signature_cache(
        &mut self,
        provider: super::Provider,
    ) -> &mut Option<crate::desktop::SignatureCache> {
        match provider {
            super::Provider::Codex => &mut self.desktop_signature_cache,
            super::Provider::Claude => &mut self.claude_desktop_signature_cache,
        }
    }
    #[cfg(target_os = "macos")]
    pub(super) fn cached_signature(
        &self,
        provider: super::Provider,
    ) -> Option<&crate::desktop::SignatureCache> {
        match provider {
            super::Provider::Codex => self.desktop_signature_cache.as_ref(),
            super::Provider::Claude => self.claude_desktop_signature_cache.as_ref(),
        }
    }
}
impl Default for Data {
    fn default() -> Self {
        Self {
            version: 3,
            revision: 0,
            next_id: 1,
            profiles: Vec::new(),
            bindings: Vec::new(),
            aliases: Vec::new(),
            desktop_bindings: Vec::new(),
            desktop_signature_cache: None,
            claude_desktop_signature_cache: None,
            external_profiles: Vec::new(),
            unverified_launch: false,
        }
    }
}
pub(super) fn bounded(mut reader: impl Read) -> std::io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    reader
        .by_ref()
        .take((LIMIT + 1) as u64)
        .read_to_end(&mut bytes)?;
    Ok(bytes)
}
pub(super) fn parse(path: &Path, bytes: &[u8]) -> Result<Data, Error> {
    let corrupt = |reason: String| Error::Corrupt {
        path: path.into(),
        reason,
    };
    if bytes.len() > LIMIT {
        return Err(corrupt("exceeds 1 MiB".into()));
    }
    // Probe only the version first, so future schemas can contain future fields.
    let probe: serde_json::Value =
        serde_json::from_slice(bytes).map_err(|_| corrupt("invalid registry encoding".into()))?;
    let version = probe
        .get("version")
        .and_then(|v| v.as_u64())
        .ok_or_else(|| corrupt("missing or invalid version".into()))?;
    if version > 5 {
        #[derive(Deserialize)]
        struct VersionMarker {
            version: u64,
        }
        let marker: VersionMarker =
            serde_json::from_slice(bytes).map_err(|_| corrupt("invalid version marker".into()))?;
        return Err(Error::NewerSchema {
            path: path.into(),
            found: marker.version,
        });
    }
    let data: Data =
        serde_json::from_slice(bytes).map_err(|_| corrupt("invalid registry encoding".into()))?;
    if [
        &data.desktop_signature_cache,
        &data.claude_desktop_signature_cache,
    ]
    .into_iter()
    .flatten()
    .any(|cache| !cache.is_valid())
    {
        return Err(corrupt("invalid desktop signature cache".into()));
    }
    if !matches!(data.version, 1..=5) || data.next_id == 0 {
        return Err(corrupt("invalid version or next_id".into()));
    }
    if (version >= 2 && probe.get("bindings").is_none())
        || (version == 1 && probe.get("bindings").is_some())
    {
        return Err(corrupt("invalid bindings field".into()));
    }
    if version >= 3 {
        for field in ["bindings", "aliases", "desktop_bindings"] {
            if probe.get(field).is_none() {
                return Err(corrupt("missing v3 field".into()));
            }
        }
        for p in probe["profiles"]
            .as_array()
            .ok_or_else(|| corrupt("invalid profiles".into()))?
        {
            for field in ["surfaces", "state", "deletion_transaction"] {
                if p.get(field).is_none() {
                    return Err(corrupt("missing v3 profile field".into()));
                }
            }
        }
        for b in probe["desktop_bindings"]
            .as_array()
            .ok_or_else(|| corrupt("invalid desktop bindings".into()))?
        {
            if b.get("recorded_version").is_none() {
                return Err(corrupt("missing desktop binding label".into()));
            }
        }
        for p in &data.profiles {
            if p.surfaces.is_none()
                || p.state.is_none()
                || (p.state == Some(super::model::ProfileState::Deleting))
                    != p.deletion_transaction.is_some()
                || p.deletion_transaction
                    .as_ref()
                    .is_some_and(|t| t != &format!("delete-{}", p.id))
            {
                return Err(corrupt("invalid profile lifecycle".into()));
            }
        }
    } else if probe.get("aliases").is_some()
        || probe.get("desktop_bindings").is_some()
        || probe["profiles"].as_array().is_some_and(|ps| {
            ps.iter().any(|p| {
                ["surfaces", "state", "deletion_transaction"]
                    .iter()
                    .any(|f| p.get(f).is_some())
            })
        })
    {
        return Err(corrupt("v3 fields in legacy registry".into()));
    }
    for (raw, p) in probe["profiles"]
        .as_array()
        .into_iter()
        .flatten()
        .zip(&data.profiles)
    {
        if raw.get("display_name").is_some()
            && (version < 4
                || !p
                    .display_name
                    .as_deref()
                    .is_some_and(super::extras::valid_label))
            || raw.get("launch_args").is_some()
                && (version < 4
                    || !p
                        .launch_args
                        .as_ref()
                        .is_some_and(|args| super::extras::valid_args(args)))
        {
            return Err(corrupt("invalid profile extras".into()));
        }
    }
    let mut alias_names = HashSet::new();
    for a in &data.aliases {
        if a.name.as_str() == "larp"
            || ProfileName::parse_new(a.name.as_str()).is_err()
            || a.receipt.len() != 64
            || !a
                .receipt
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
            || !alias_names.insert(&a.name)
            || !data.profiles.iter().any(|p| p.id == a.profile_id)
        {
            return Err(corrupt("invalid alias reference".into()));
        }
    }
    let mut desktop_providers = HashSet::new();
    for b in &data.desktop_bindings {
        if !desktop_providers.insert(b.provider)
            || b.recorded_version
                .as_deref()
                .is_some_and(|v| super::parse_recorded_version(v).is_err())
            || !b.path.is_absolute()
            || b.path
                .components()
                .any(|c| c == std::path::Component::ParentDir)
        {
            return Err(corrupt("invalid desktop binding".into()));
        }
    }
    let mut previous_provider = None;
    for binding in &data.bindings {
        let index = Provider::ALL
            .iter()
            .position(|p| *p == binding.provider)
            .unwrap_or(0);
        if previous_provider.is_some_and(|previous| previous >= index)
            || crate::provider::lexical(&binding.executable).is_err()
        {
            return Err(corrupt("invalid or unsorted bindings".into()));
        }
        previous_provider = Some(index);
    }
    let mut names = HashSet::new();
    let mut previous = 0;
    for profile in &data.profiles {
        if profile.id.get() <= previous
            || profile.id.get() >= data.next_id
            || !names.insert(&profile.name)
        {
            return Err(corrupt("invalid IDs or duplicate names".into()));
        }
        previous = profile.id.get();
    }
    if !data.external_profiles.is_empty() && version < 5 {
        return Err(corrupt("external profiles in a pre-v5 registry".into()));
    }
    let mut providers = HashSet::new();
    for external in &data.external_profiles {
        if external.id.get() == 0
            || external.id.get() >= data.next_id
            || external.name.as_str() == "larp"
            || !external.home.path.is_absolute()
            || external
                .home
                .path
                .components()
                .any(|c| c == std::path::Component::ParentDir)
            || !names.insert(&external.name)
            || !providers.insert(external.provider)
            || data.profiles.iter().any(|p| p.id == external.id)
            || data
                .external_profiles
                .iter()
                .filter(|e| e.id == external.id)
                .count()
                != 1
        {
            return Err(corrupt("invalid external profiles".into()));
        }
    }
    Ok(data)
}
/// Fixed refusal for a name that belongs to an adopted external profile.
pub(super) fn refuse_external(data: &Data, name: &ProfileName) -> Result<(), Error> {
    if data.external_profiles.iter().any(|e| &e.name == name) {
        return Err(Error::ExternalProfile { name: name.clone() });
    }
    Ok(())
}
fn name_taken(data: &Data, name: &ProfileName) -> bool {
    data.profiles.iter().any(|p| &p.name == name)
        || data.external_profiles.iter().any(|e| &e.name == name)
}
pub(super) enum External {
    /// Requests are (provider, name); `strict` turns skips into errors.
    Adopt(Vec<super::model::AdoptRequest>, bool),
    Rename(ProfileName, ProfileName),
    Forget(ProfileName),
}
pub(super) struct ExternalOutcome {
    pub profiles: Vec<super::model::ExternalProfile>,
    pub skipped: Vec<(Provider, &'static str)>,
    pub revision: u64,
}
/// Registry-only changes to external records. Never touches any provider home.
/// Rename and forget return `None` when the name is not external.
pub(super) fn external(
    root: &Path,
    op: External,
    expected: Option<u64>,
) -> Result<Option<ExternalOutcome>, Error> {
    let _ancestors = crate::platform::anchor(root)?.ancestors;
    let _lock = lock(root, Duration::from_secs(10))?;
    let _fixed = fixed(root)?;
    let mut data = load(root)?;
    precondition(&data, expected)?;
    require_current_layout(&data)?;
    if data
        .profiles
        .iter()
        .any(|p| p.state == Some(super::model::ProfileState::Deleting))
    {
        return Err(Error::RecoveryRequired);
    }
    let mut outcome = ExternalOutcome {
        profiles: Vec::new(),
        skipped: Vec::new(),
        revision: data.revision,
    };
    match op {
        External::Adopt(requests, strict) => {
            for request in requests {
                let super::model::AdoptRequest {
                    provider,
                    name,
                    path,
                    dev,
                    ino,
                } = request;
                let reason = if data
                    .external_profiles
                    .iter()
                    .any(|e| e.provider == provider)
                {
                    "already_adopted"
                } else if name.as_str() == "larp" || name_taken(&data, &name) {
                    "name_taken"
                } else {
                    let id = ProfileId::new(data.next_id);
                    data.next_id = data.next_id.checked_add(1).ok_or(Error::Exhausted)?;
                    let record = super::model::ExternalProfile {
                        id,
                        name,
                        provider,
                        home: super::model::ExternalHome { path, dev, ino },
                    };
                    data.external_profiles.push(record.clone());
                    outcome.profiles.push(record);
                    continue;
                };
                if strict {
                    return Err(match reason {
                        "name_taken" => Error::NameTaken { name },
                        _ => Error::Conflict,
                    });
                }
                outcome.skipped.push((provider, reason));
            }
            if outcome.profiles.is_empty() {
                return Ok(Some(outcome));
            }
            data.external_profiles
                .sort_by_key(|e| Provider::ALL.iter().position(|p| *p == e.provider));
            if data.version < 5 {
                // Same installed-helper gate as the v3-to-v4 write.
                super::alias::verify_v4_helpers(root, &data)
                    .and_then(|()| super::usage::verify_no_capture_dependency(root))
                    .map_err(|_| Error::UnverifiedProfileHelpers)?;
                data.version = 5;
            }
        }
        External::Rename(from, to) => {
            let Some(index) = data.external_profiles.iter().position(|e| e.name == from) else {
                return Ok(None);
            };
            if to.as_str() == "larp" {
                return Err(Error::Conflict);
            }
            if name_taken(&data, &to) {
                return Err(Error::NameTaken { name: to });
            }
            data.external_profiles[index].name = to;
            outcome.profiles.push(data.external_profiles[index].clone());
        }
        External::Forget(name) => {
            let Some(index) = data.external_profiles.iter().position(|e| e.name == name) else {
                return Ok(None);
            };
            outcome.profiles.push(data.external_profiles.remove(index));
        }
    }
    data.revision = data.revision.checked_add(1).ok_or(Error::Exhausted)?;
    let bytes = serialize(&data)?;
    let mut applied = false;
    let mut created = false;
    let result = persist(root, &bytes, &mut applied, &mut created);
    if result.is_err() && !applied && created {
        let _ = fs::remove_file(root.join("registry.json.tmp"));
    }
    result?;
    outcome.revision = data.revision;
    Ok(Some(outcome))
}
/// Registry-only switch for the Stage 29 unverified-launch opt-in. Returns (changed, revision).
pub(super) fn set_unverified_launch(
    root: &Path,
    on: bool,
    expected: Option<u64>,
) -> Result<(bool, u64), Error> {
    let _ancestors = crate::platform::anchor(root)?.ancestors;
    let _lock = lock(root, Duration::from_secs(10))?;
    let _fixed = fixed(root)?;
    let mut data = load(root)?;
    precondition(&data, expected)?;
    require_current_layout(&data)?;
    if data.unverified_launch == on {
        return Ok((false, data.revision));
    }
    data.unverified_launch = on;
    data.revision = data.revision.checked_add(1).ok_or(Error::Exhausted)?;
    let bytes = serialize(&data)?;
    let mut applied = false;
    let mut created = false;
    let result = persist(root, &bytes, &mut applied, &mut created);
    if result.is_err() && !applied && created {
        let _ = fs::remove_file(root.join("registry.json.tmp"));
    }
    result?;
    Ok((true, data.revision))
}
pub(super) type RegistryLock = (File, Vec<crate::platform::CheckedObject>);
pub(super) fn snapshot(
    root: &Path,
    expected: Option<u64>,
) -> Result<(Data, Option<RegistryLock>), Error> {
    let _ancestors = crate::platform::anchor(root)?.ancestors;
    let _lock = if crate::platform::inspect_replaceable(&root.join("registry.lock"))
        .map_err(|_| Error::RecoveryRequired)?
        .is_some()
    {
        Some(admission_lock(root)?)
    } else {
        None
    };
    let data = load(root)?;
    precondition(&data, expected)?;
    Ok((data, _lock))
}
pub(super) fn load(root: &Path) -> Result<Data, Error> {
    if crate::share::pending(root) {
        return Err(Error::RecoveryRequired);
    }
    load_with(root, |_| {})
}
pub(super) fn load_unchecked(root: &Path) -> Result<Data, Error> {
    load_with(root, |_| {})
}
pub(super) fn load_with(root: &Path, mut before_open: impl FnMut(&Path)) -> Result<Data, Error> {
    let _ancestors = crate::platform::anchor(root)?.ancestors;
    let _fixed = fixed(root)?;
    if paths::inspect(root, true)?.is_none() {
        return Ok(Data::default());
    }
    paths::inspect(&root.join("profiles"), true)?;
    let path = root.join("registry.json");
    let checked = crate::platform::acquire_replaceable(&path, || {
        let Some(inspected) = crate::platform::inspect_replaceable(&path)? else {
            return Ok(None);
        };
        let meta = inspected
            .file
            .metadata()
            .map_err(|e| io("inspect", &path, e))?;
        if meta.len() > LIMIT as u64 {
            return Err(Error::Corrupt {
                path: path.clone(),
                reason: "exceeds 1 MiB".into(),
            }
            .into());
        }
        before_open(&path);
        let opened = paths::read_options()
            .open(&path)
            .map_err(|e| io("open", &path, e))?;
        let checked =
            crate::platform::verify_opened(opened, &path, crate::platform::ObjectKind::File)?;
        if checked.identity != inspected.identity {
            return Err(crate::platform::AcquisitionError::Changed);
        }
        Ok(Some(checked))
    })?;
    let Some(checked) = checked else {
        return Ok(Data::default());
    };
    let file = checked.file;
    let bytes = bounded(file).map_err(|e| io("read", &path, e))?;
    parse(&path, &bytes)
}
pub(super) fn serialize(data: &Data) -> Result<Vec<u8>, Error> {
    let mut bytes = Vec::new();
    let result = if data.version < 3 {
        #[derive(Serialize)]
        struct LegacyProfile<'a> {
            id: ProfileId,
            name: &'a ProfileName,
            provider: Provider,
        }
        let profiles: Vec<_> = data
            .profiles
            .iter()
            .map(|p| LegacyProfile {
                id: p.id,
                name: &p.name,
                provider: p.provider,
            })
            .collect();
        #[derive(Serialize)]
        struct Legacy<'a> {
            version: u64,
            revision: u64,
            next_id: u64,
            profiles: Vec<LegacyProfile<'a>>,
            #[serde(skip_serializing_if = "Option::is_none")]
            bindings: Option<&'a [super::Binding]>,
        }
        serde_json::to_writer_pretty(
            &mut bytes,
            &Legacy {
                version: data.version,
                revision: data.revision,
                next_id: data.next_id,
                profiles,
                bindings: if data.version == 2 {
                    Some(&data.bindings)
                } else {
                    None
                },
            },
        )
    } else {
        serde_json::to_writer_pretty(&mut bytes, data)
    };
    result.map_err(|e| {
        io(
            "write",
            Path::new("registry.json"),
            std::io::Error::other(e),
        )
    })?;
    bytes.push(b'\n');
    capacity(bytes)
}
pub(super) fn capacity(bytes: Vec<u8>) -> Result<Vec<u8>, Error> {
    if bytes.len() > LIMIT {
        Err(Error::TooLarge)
    } else {
        Ok(bytes)
    }
}
pub(super) fn lock(
    root: &Path,
    timeout: Duration,
) -> Result<(File, Vec<crate::platform::CheckedObject>), Error> {
    let _fixed = fixed(root)?;
    if paths::inspect(root, true)?.is_none()
        && paths::mkdir(root)?
        && let Some(parent) = root.parent()
    {
        paths::sync(parent)?;
    }
    let held = fixed(root)?;
    let mut known = false;
    let mut nonempty = false;
    for entry in fs::read_dir(root).map_err(|e| io("read", root, e))? {
        let entry = entry.map_err(|e| io("read", root, e))?;
        nonempty = true;
        known |= matches!(
            entry.file_name().to_str(),
            Some("registry.json" | "registry.lock" | "profiles")
        );
    }
    if nonempty && !known {
        return Err(Error::Unsafe {
            path: root.into(),
            reason: "is not empty and is not a Larp CC data directory".into(),
        });
    }
    let path = root.join("registry.lock");
    let file = match crate::platform::create_file(&path) {
        Ok(object) => object.file,
        Err(Error::Io { source, .. }) if source.kind() == std::io::ErrorKind::AlreadyExists => {
            let inspected = crate::platform::inspect(&path, crate::platform::ObjectKind::File)?
                .ok_or_else(|| Error::Unsafe {
                    path: path.clone(),
                    reason: "filesystem identity cannot be verified".into(),
                })?;
            let opened = paths::options()
                .open(&path)
                .map_err(|e| io("open", &path, e))?;
            let checked =
                crate::platform::verify_opened(opened, &path, crate::platform::ObjectKind::File)?;
            if checked.identity != inspected.identity {
                return Err(Error::Unsafe {
                    path: path.clone(),
                    reason: "filesystem identity cannot be verified".into(),
                });
            }
            checked.file
        }
        Err(e) => return Err(e),
    };
    let start = Instant::now();
    loop {
        match file.try_lock() {
            Ok(()) => {
                super::usage::recover(root)?;
                return Ok((file, held));
            }
            Err(std::fs::TryLockError::WouldBlock) => {
                if start.elapsed() >= timeout {
                    return Err(Error::Busy { path });
                }
                thread::sleep(Duration::from_millis(25));
            }
            Err(std::fs::TryLockError::Error(e)) => return Err(io("lock", &path, e)),
        }
    }
}
// Admission may never recreate vanished metadata while rechecking a snapshot.
pub(super) fn admission_lock(
    root: &Path,
) -> Result<(File, Vec<crate::platform::CheckedObject>), Error> {
    let held = fixed(root)?;
    let path = root.join("registry.lock");
    let inspected = crate::platform::inspect(&path, crate::platform::ObjectKind::File)?
        .ok_or(Error::AdmissionChanged)?;
    let opened = paths::options()
        .open(&path)
        .map_err(|e| io("open", &path, e))?;
    let checked = crate::platform::verify_opened(opened, &path, crate::platform::ObjectKind::File)?;
    if checked.identity != inspected.identity {
        return Err(Error::AdmissionChanged);
    }
    let start = Instant::now();
    loop {
        match checked.file.try_lock() {
            Ok(()) => {
                super::usage::recover(root)?;
                return Ok((checked.file, held));
            }
            Err(std::fs::TryLockError::WouldBlock) if start.elapsed() < Duration::from_secs(10) => {
                thread::sleep(Duration::from_millis(25))
            }
            Err(std::fs::TryLockError::WouldBlock) => return Err(Error::AdmissionChanged),
            Err(std::fs::TryLockError::Error(e)) => return Err(io("lock", &path, e)),
        }
    }
}
pub(super) enum Mutation {
    Add(ProfileName, Provider),
    Rename(ProfileName, ProfileName),
    Forget(ProfileName),
    Surface(ProfileName, super::model::Surface, bool),
}
#[cfg(test)]
pub(super) fn mutate(
    root: &Path,
    mutation: Mutation,
    timeout: Duration,
) -> Result<ProfileEntry, Error> {
    mutate_checked(root, mutation, timeout, None).map(|(entry, _, _)| entry)
}
pub(super) fn precondition(data: &Data, expected: Option<u64>) -> Result<(), Error> {
    if expected.is_some_and(|r| r != data.revision) {
        return Err(Error::Conflict);
    }
    Ok(())
}
pub(super) fn require_current_layout(data: &Data) -> Result<(), Error> {
    if data.version < 3 {
        return Err(Error::RecoveryRequired);
    }
    Ok(())
}
pub(super) fn mutate_checked(
    root: &Path,
    mutation: Mutation,
    timeout: Duration,
    expected: Option<u64>,
) -> Result<(ProfileEntry, u64, bool), Error> {
    let _ancestors = crate::platform::anchor(root)?.ancestors;
    let mut registry_lock = Some(lock(root, timeout)?);
    let _fixed = fixed(root)?;
    let mut data = load(root)?;
    precondition(&data, expected)?;
    require_current_layout(&data)?;
    let old_entries = paths::entries(root, &data.profiles)?;
    for p in &data.profiles {
        if p.state == Some(super::model::ProfileState::Deleting) {
            return Err(Error::RecoveryRequired);
        }
    }

    let (mut selected, add) = match mutation {
        Mutation::Add(name, provider) => {
            if name.as_str() == "larp" {
                return Err(Error::Conflict);
            }
            if name_taken(&data, &name) {
                return Err(Error::NameTaken { name });
            }
            (
                Profile {
                    id: ProfileId::new(data.next_id),
                    name,
                    provider,
                    surfaces: Some(Default::default()),
                    state: Some(super::model::ProfileState::Active),
                    deletion_transaction: None,
                    display_name: None,
                    launch_args: None,
                },
                true,
            )
        }
        Mutation::Rename(from, to) => {
            if to.as_str() == "larp" {
                return Err(Error::Conflict);
            }
            let index = data
                .profiles
                .iter()
                .position(|p| p.name == from)
                .ok_or(Error::NotFound { name: from })?;
            if name_taken(&data, &to) {
                return Err(Error::NameTaken { name: to });
            }
            data.profiles[index].name = to;
            (data.profiles[index].clone(), false)
        }
        Mutation::Surface(name, surface, enabled) => {
            let p = data
                .profiles
                .iter_mut()
                .find(|p| p.name == name)
                .ok_or(Error::NotFound { name })?;
            let surfaces = p.surfaces.as_mut().ok_or(Error::RecoveryRequired)?;
            let current = match surface {
                super::model::Surface::Cli => &mut surfaces.cli,
                super::model::Surface::Desktop => &mut surfaces.desktop,
            };
            if *current == enabled {
                let entry = old_entries
                    .into_iter()
                    .find(|e| e.profile.id == p.id)
                    .ok_or_else(|| Error::NotFound {
                        name: p.name.clone(),
                    })?;
                return Ok((entry, data.revision, false));
            }
            *current = enabled;
            (p.clone(), false)
        }
        Mutation::Forget(name) => {
            let index = data
                .profiles
                .iter()
                .position(|p| p.name == name)
                .ok_or(Error::NotFound { name })?;
            if data
                .aliases
                .iter()
                .any(|a| a.profile_id == data.profiles[index].id)
                || super::skills::has_profile_references(root, &data, data.profiles[index].id)?
                || super::mcp::has_profile_references(root, &data, data.profiles[index].id)?
            {
                return Err(Error::Conflict);
            }
            (data.profiles.remove(index), false)
        }
    };
    data.revision = data.revision.checked_add(1).ok_or(Error::Exhausted)?;
    let parent = root.join("profiles");
    let mut created_home = None;
    let mut _profiles_pins = None;
    let mut created_temp = false;
    let temp = root.join("registry.json.tmp");
    let mut applied = false;
    let operation = (|| {
        let bytes = if add {
            let mut attempts = 0;
            loop {
                if attempts >= 1000 {
                    return Err(Error::Unsafe {
                        path: parent.clone(),
                        reason: "contains too many unregistered directories".into(),
                    });
                }
                attempts += 1;
                let successor = selected.id.get().checked_add(1).ok_or(Error::Exhausted)?;
                let home = parent.join(selected.id.to_string());
                match fs::symlink_metadata(&home) {
                    Ok(_) => {
                        selected.id = ProfileId::new(successor);
                        continue;
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => (),
                    Err(e) => return Err(io("inspect", &home, e)),
                }
                data.next_id = successor;
                data.profiles.push(selected.clone());
                let bytes = serialize(&data)?;
                data.profiles.pop();
                if paths::mkdir(&parent)? {
                    paths::sync(root)?;
                }
                _profiles_pins = Some(fixed(root)?);
                // Unlike parent creation, an existing candidate is always an orphan.
                match crate::platform::create_directory(&home) {
                    Ok(_) => {
                        created_home = Some(home.clone());
                        paths::mkdir(&home.join("cli"))?;
                        paths::mkdir(&home.join("desktop"))?;
                        paths::sync(&home)?;
                        paths::sync(&parent)?;
                        data.profiles.push(selected.clone());
                        break bytes;
                    }
                    Err(Error::Io { source: e, .. })
                        if e.kind() == std::io::ErrorKind::AlreadyExists =>
                    {
                        selected.id = ProfileId::new(successor);
                    }
                    Err(e) => return Err(e),
                }
            }
        } else {
            serialize(&data)?
        };
        // MCP prepares without effects first, so its drift refuses before any commit.
        let mut mcp = super::mcp::profile_prepare(root, &data)?;
        if super::skills::profile_commit(root, &data, &mut registry_lock, expected, &mut mcp)? {
            applied = true;
        }
        if super::mcp::profile_apply(root, &data, mcp, &mut registry_lock, expected)? {
            applied = true;
        } else if !applied {
            persist(root, &bytes, &mut applied, &mut created_temp)?;
        }
        Ok(())
    })();
    if operation.is_err() && !applied && !crate::share::pending(root) {
        if let Some(home) = created_home {
            let _ = fs::remove_dir(home.join("cli"));
            let _ = fs::remove_dir(home.join("desktop"));
            let _ = fs::remove_dir(home);
        }
        if created_temp {
            let _ = fs::remove_file(&temp);
        }
    }
    operation?;
    // Include the forgotten entry in the identity scan, preserving its informational status.
    if !data.profiles.iter().any(|p| p.id == selected.id) {
        return old_entries
            .into_iter()
            .find(|e| e.profile.id == selected.id)
            .ok_or(Error::NotFound {
                name: selected.name,
            })
            .map(|entry| (entry, data.revision, true));
    }
    paths::entries(root, &data.profiles)?
        .into_iter()
        .find(|e| e.profile.id == selected.id)
        .ok_or(Error::NotFound {
            name: selected.name,
        })
        .map(|entry| (entry, data.revision, true))
}
pub(super) fn replace(from: &Path, to: &Path) -> Result<(), Error> {
    let retries = if cfg!(windows) { 10 } else { 0 };
    replace_retrying(to, retries, || Ok(()), || fs::rename(from, to))
}

pub(super) fn replace_checked(
    from: &Path,
    to: &Path,
    before_attempt: impl FnMut() -> Result<(), Error>,
) -> Result<(), Error> {
    let retries = if cfg!(windows) { 10 } else { 0 };
    #[cfg(windows)]
    let rename = crate::platform::journal_rename(from, to)?;
    #[cfg(not(windows))]
    let rename = || fs::rename(from, to);
    replace_retrying(to, retries, before_attempt, rename)
}

fn replace_retrying(
    to: &Path,
    retries: usize,
    mut before_attempt: impl FnMut() -> Result<(), Error>,
    mut rename: impl FnMut() -> std::io::Result<()>,
) -> Result<(), Error> {
    for _ in 0..retries {
        before_attempt()?;
        match rename() {
            Ok(()) => return Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied => {
                thread::sleep(Duration::from_millis(100))
            }
            Err(e) => return Err(io("rename", to, e)),
        }
    }
    before_attempt()?;
    rename().map_err(|e| io("rename", to, e))
}

#[cfg(test)]
#[test]
fn stage13_journal_replace_retry_rechecks_cancellation_and_deadline() {
    use std::cell::Cell;
    let to = Path::new("share-journal.json");
    for cancel in [true, false] {
        let deadline = Cell::new(None);
        let attempts = Cell::new(0);
        let result = replace_retrying(
            to,
            1,
            || super::catalog::before_commit(deadline.get()),
            || {
                attempts.set(attempts.get() + 1);
                if cancel {
                    crate::remote::set_test_cancellation(true);
                } else {
                    deadline.set(Some(Instant::now()));
                }
                Err(std::io::ErrorKind::PermissionDenied.into())
            },
        );
        crate::remote::set_test_cancellation(false);
        assert_eq!(attempts.get(), 1);
        if cancel {
            assert!(matches!(result, Err(Error::CatalogCancelled)));
        } else {
            assert!(matches!(result, Err(Error::CatalogDeadline)));
        }
    }
}

// Thread-local test failures never exist in the production binary.
#[cfg(test)]
pub(super) fn phase(action: &str, path: &Path) -> Result<(), Error> {
    super::tests::phase(action, path)
}

// Retain parent handles; data handles are released before atomic replacement.
pub(super) fn fixed(root: &Path) -> Result<Vec<crate::platform::CheckedObject>, Error> {
    use crate::platform::{ObjectKind, inspect};
    let mut held = Vec::new();
    for path in [
        root.to_path_buf(),
        root.join("profiles"),
        root.join("auth-locks"),
    ] {
        if let Some(object) = inspect(&path, ObjectKind::Directory)? {
            held.push(object);
        }
    }
    // The leaf is a syntactic sentinel only; anchor inspects its existing parents, never profile 1.
    held.extend(crate::platform::anchor(&root.join("profiles").join("1"))?.ancestors);
    for name in ["registry.json", "registry.lock", "registry.json.tmp"] {
        let path = root.join(name);
        if name == "registry.lock" {
            inspect(&path, ObjectKind::File)?;
        } else {
            crate::platform::acquire_replaceable(&path, || {
                crate::platform::inspect_replaceable(&path)
            })?;
        }
    }
    Ok(held)
}
pub(super) fn persist(
    root: &Path,
    bytes: &[u8],
    applied: &mut bool,
    created_temp: &mut bool,
) -> Result<(), Error> {
    let temp = root.join("registry.json.tmp");
    let target = root.join("registry.json");
    match fs::remove_file(&temp) {
        Ok(()) => (),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => (),
        Err(e) => return Err(io("remove", &temp, e)),
    }
    let mut file = crate::platform::create_file(&temp)?.file;
    *created_temp = true;
    #[cfg(test)]
    phase("write", &temp)?;
    file.write_all(bytes).map_err(|e| io("write", &temp, e))?;
    #[cfg(test)]
    phase("file sync", &temp)?;
    file.sync_all().map_err(|e| io("sync", &temp, e))?;
    drop(file);
    #[cfg(test)]
    phase("replace", &target)?;
    replace(&temp, &target)?;
    *applied = true;
    paths::sync(root).map_err(|e| {
        io(
            "sync",
            root,
            std::io::Error::other(format!(
                "the change was applied but may not be durable: {e}"
            )),
        )
    })?;
    Ok(())
}
pub(super) fn bind(
    root: &Path,
    provider: Provider,
    executable: std::path::PathBuf,
    replace_existing: bool,
    expected: Option<u64>,
) -> Result<(super::BindOutcome, u64), Error> {
    if expected.is_none() {
        crate::provider::input(provider, &executable, root)?;
    }

    let _ancestors = crate::platform::anchor(root)?.ancestors;
    let _lock = lock(root, Duration::from_secs(10))?;
    let _fixed = fixed(root)?;
    let mut data = load(root)?;
    precondition(&data, expected)?;
    require_current_layout(&data)?;
    if data
        .profiles
        .iter()
        .any(|p| p.state == Some(super::model::ProfileState::Deleting))
    {
        return Err(Error::RecoveryRequired);
    }
    crate::provider::input(provider, &executable, root)?;
    let old = data
        .bindings
        .iter()
        .find(|b| b.provider == provider)
        .map(|b| b.executable.clone());
    if let Some(old) = &old {
        if old == &executable {
            return Ok((super::BindOutcome::Unchanged, data.revision));
        }
        if !replace_existing {
            return Err(Error::AlreadyBound {
                provider,
                old: old.clone(),
            });
        }
    }
    crate::provider::validate(provider, &executable, root)?;
    data.revision = data.revision.checked_add(1).ok_or(Error::Exhausted)?;
    data.bindings.retain(|b| b.provider != provider);
    data.bindings.push(super::Binding {
        provider,
        executable,
    });
    data.bindings
        .sort_by_key(|b| Provider::ALL.iter().position(|p| *p == b.provider));
    let bytes = serialize(&data)?;
    let mut applied = false;
    let mut created = false;
    let result = persist(root, &bytes, &mut applied, &mut created);
    if result.is_err() && !applied && created {
        let _ = fs::remove_file(root.join("registry.json.tmp"));
    }
    result?;
    Ok((
        match old {
            Some(old) => super::BindOutcome::Replaced { old },
            None => super::BindOutcome::Bound,
        },
        data.revision,
    ))
}
