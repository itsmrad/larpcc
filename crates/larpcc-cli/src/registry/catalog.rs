use super::{
    Error, ProfileName, Registry,
    catalog_sharing::{self, Kind, Sharing},
    mcp, paths, skills, store,
};
use crate::{
    platform::{self, ObjectKind},
    remote::{mcp_frame, skill_frame},
    share::{self, mcp::Transport},
};
use serde_json::{Value, json};
use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

mod import_stage;
use import_stage::ImportStage;

pub(crate) fn list(registry: &Registry, kind: Kind) -> Result<(u64, Value), Error> {
    let (data, _guard) = store::snapshot(registry.root(), registry.expected)?;
    let flags = Sharing::load(registry.root())?;
    let (catalog_revision, rows) = match kind {
        Kind::Mcp => {
            let (revision, servers) = mcp::catalog_entries(registry.root(), &data)?;
            (
                revision,
                servers
                    .into_iter()
                    .map(|server| {
                        let digest = mcp_frame::encode(&server.name, &server.transport)
                            .ok()
                            .map(|(_, digest)| digest);
                        (server.name, digest)
                    })
                    .collect::<Vec<_>>(),
            )
        }
        Kind::Skills => skills::catalog_entries(registry.root(), &data)?,
    };
    if rows.len() > 256 {
        return Err(Error::TooLarge);
    }
    let entries: Vec<_> = rows.into_iter().map(|(name, digest)| {
        json!({"name":name,"all_machines":flags.opted_in(kind,catalog_revision,&name),"content_sha256":digest})
    }).collect();
    Ok((data.revision, json!({"kind":kind,"entries":entries})))
}

pub(crate) fn share(
    registry: &Registry,
    kind: Kind,
    entry: &ProfileName,
    enabled: bool,
) -> Result<(bool, u64), Error> {
    let root = registry.root();
    let _guard = store::lock(root, Duration::from_secs(10))?;
    let data = store::load(root)?;
    store::precondition(&data, registry.expected)?;
    store::require_current_layout(&data)?;
    let not_found = || Error::NotFound {
        name: entry.clone(),
    };
    let revision = match kind {
        Kind::Mcp => {
            let (revision, servers) = mcp::catalog_entries(root, &data)?;
            if !servers.iter().any(|server| &server.name == entry) {
                return Err(not_found());
            }
            revision
        }
        Kind::Skills => {
            let (revision, skills) = skills::catalog_entries(root, &data)?;
            if !skills.iter().any(|(name, _)| name == entry) {
                return Err(not_found());
            }
            revision
        }
    };
    journal_outcome(
        root,
        catalog_sharing::share(root, &data, kind, revision, entry, enabled),
    )
}

pub(crate) fn export(
    registry: &Registry,
    kind: Kind,
    entry: &ProfileName,
    deadline: Option<Instant>,
) -> Result<(Vec<u8>, String), Error> {
    let root = registry.root();
    let (data, _guard) = store::snapshot(root, registry.expected)?;
    let (frame, digest) = match kind {
        Kind::Mcp => {
            let (_, servers) = mcp::catalog_entries(root, &data)?;
            let server = servers
                .into_iter()
                .find(|s| &s.name == entry)
                .ok_or_else(|| Error::NotFound {
                    name: entry.clone(),
                })?;
            mcp_frame::encode(entry, &server.transport)?
        }
        Kind::Skills => {
            let package = skills::catalog_export(root, &data, entry)?;
            let frame = skill_frame::encode(entry, &package.sha256, package.catalog_files())
                .map_err(frame_error)?;
            (frame, package.sha256)
        }
    };
    before_commit(deadline)?;
    Ok((frame, digest))
}

pub(crate) fn import_preflight(
    registry: &Registry,
    entry: &ProfileName,
    sha256: &str,
) -> Result<(), Error> {
    let (data, _guard) = store::snapshot(registry.root(), registry.expected)?;
    store::require_current_layout(&data)?;
    skills::catalog_import_preflight(registry.root(), &data, entry, sha256)
}

pub(crate) fn import_skills(
    registry: &Registry,
    entry: &ProfileName,
    sha256: &str,
    files: Vec<(String, Vec<u8>)>,
    deadline: Option<Instant>,
) -> Result<(bool, u64), Error> {
    before_commit(deadline)?;
    import_preflight(registry, entry, sha256)?;
    let stage = ImportStage::new(registry)?;
    let package = stage.stage(entry, files, sha256, deadline)?;
    journal_outcome(
        registry.root(),
        skills::catalog_import(registry, entry, package, deadline),
    )
}

pub(crate) fn apply_mcp(
    registry: &Registry,
    entry: &ProfileName,
    definition: Transport,
    deadline: Option<Instant>,
) -> Result<(bool, u64), Error> {
    before_commit(deadline)?;
    journal_outcome(
        registry.root(),
        mcp::catalog_apply(registry, entry, definition, deadline),
    )
}

pub(crate) fn before_commit(deadline: Option<Instant>) -> Result<(), Error> {
    if crate::remote::cancellation_requested() {
        return Err(Error::CatalogCancelled);
    }
    if deadline.is_some_and(|deadline| Instant::now() >= deadline) {
        return Err(Error::CatalogDeadline);
    }
    Ok(())
}

pub(super) fn write_atomic(root: &Path, name: &str, bytes: &[u8]) -> Result<(), Error> {
    write_before_replace(root, name, bytes, store::replace)
}

pub(super) fn publish_intent(
    root: &Path,
    name: &str,
    bytes: &[u8],
    deadline: Option<Instant>,
) -> Result<(), Error> {
    write_before_replace(root, name, bytes, |from, to| {
        store::replace_checked(from, to, || before_commit(deadline))
    })?;
    #[cfg(test)]
    cancel_after_publication_if_set();
    Ok(())
}

fn write_before_replace(
    root: &Path,
    name: &str,
    bytes: &[u8],
    replace: impl FnOnce(&Path, &Path) -> Result<(), Error>,
) -> Result<(), Error> {
    let path = root.join(name);
    let tmp = root.join(format!("{name}.tmp"));
    if let Some(object) = platform::inspect(&tmp, ObjectKind::File)? {
        platform::single_link(&object.file)?;
        drop(object);
        fs::remove_file(&tmp).map_err(|e| paths::io("remove metadata temporary", &tmp, e))?;
    }
    let mut file = platform::create_file(&tmp)?.file;
    file.write_all(bytes)
        .and_then(|_| file.sync_all())
        .map_err(|e| paths::io("write metadata", &tmp, e))?;
    drop(file);
    match replace(&tmp, &path) {
        Err(error @ (Error::CatalogCancelled | Error::CatalogDeadline)) => {
            let _ = fs::remove_file(&tmp);
            return Err(error);
        }
        result => result?,
    }
    paths::sync(root)
}
#[cfg(test)]
thread_local! {
    pub(super) static CANCEL_AFTER_PUBLICATION: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

#[cfg(test)]
fn cancel_after_publication_if_set() {
    if CANCEL_AFTER_PUBLICATION.take() {
        crate::remote::set_test_cancellation(true);
    }
}

fn journal_outcome<T>(root: &Path, result: Result<T, Error>) -> Result<T, Error> {
    result.map_err(|error| {
        if matches!(error, Error::Io { .. }) && share::pending(root) {
            Error::RecoveryRequired
        } else {
            error
        }
    })
}

pub(crate) fn frame_error(error: skill_frame::Error) -> Error {
    let path = PathBuf::from("catalog frame");
    match error {
        skill_frame::Error::Corrupt => Error::Corrupt {
            path,
            reason: "invalid catalog frame".into(),
        },
        skill_frame::Error::Unsafe => Error::Unsafe {
            path,
            reason: "unsafe skill manifest path".into(),
        },
        skill_frame::Error::TooLarge => Error::TooLarge,
        skill_frame::Error::Io => paths::io(
            "read catalog frame",
            &path,
            std::io::Error::other("frame I/O failed"),
        ),
    }
}
