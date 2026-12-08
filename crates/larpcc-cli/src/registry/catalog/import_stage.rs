use super::{
    Error, ObjectKind, ProfileName, Registry, before_commit, frame_error, paths, platform, store,
};
use crate::{
    platform::{CheckedObject, FileIdentity},
    registry::json_object::ObjectOnly,
    remote::skill_frame,
    share::skills::Package,
};
use serde::{Deserialize, Serialize};
use std::{
    fs,
    io::{BufRead, BufReader, Read, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
    time::{Duration, Instant},
};

const PREFIX: &str = "skill-import-";
const FILE: &str = ".larp-import";
const OWNER_LIMIT: u64 = 512;
static STAGE_ID: AtomicU64 = AtomicU64::new(0);

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Owner {
    version: u64,
    root: FileIdentity,
    directory: FileIdentity,
    file: FileIdentity,
}

pub(super) struct ImportStage {
    path: PathBuf,
    root: CheckedObject,
    directory: Option<CheckedObject>,
    file: Option<CheckedObject>,
    _ancestors: platform::AnchoredPath,
}

impl ImportStage {
    pub(super) fn new(registry: &Registry) -> Result<Self, Error> {
        let root_path = registry.root();
        let _guard = store::lock(root_path, Duration::from_secs(10))?;
        let data = store::load(root_path)?;
        store::precondition(&data, registry.expected)?;
        store::require_current_layout(&data)?;
        let ancestors = platform::anchor(&root_path.join("import"))?;
        let root = inspect(root_path, ObjectKind::Directory)?;
        recover(root_path, &root)?;
        for _ in 0..32 {
            let sequence = STAGE_ID.fetch_add(1, Ordering::Relaxed);
            let path = root_path.join(format!("{PREFIX}{}-{sequence}", std::process::id()));
            match platform::create_directory(&path) {
                Ok(directory) => {
                    let mut stage = Self {
                        path,
                        root,
                        directory: Some(directory),
                        file: None,
                        _ancestors: ancestors,
                    };
                    stage.prepare()?;
                    return Ok(stage);
                }
                Err(Error::Io { source, .. })
                    if source.kind() == std::io::ErrorKind::AlreadyExists => {}
                Err(error) => return Err(error),
            }
        }
        Err(Error::RecoveryRequired)
    }

    fn prepare(&mut self) -> Result<(), Error> {
        let path = self.path.join(FILE);
        let file = platform::create_file(&path)?;
        let owner = Owner {
            version: 1,
            root: self.root.identity.clone(),
            directory: self.directory.as_ref().unwrap().identity.clone(),
            file: file.identity.clone(),
        };
        let mut bytes = serde_json::to_vec(&owner).map_err(|_| Error::RecoveryRequired)?;
        bytes.push(b'\n');
        self.file = Some(file);
        let file = &mut self.file.as_mut().unwrap().file;
        file.try_lock()
            .map_err(|error| paths::io("lock import stage", &path, error.into()))?;
        file.write_all(&bytes)
            .and_then(|()| file.sync_all())
            .map_err(|error| paths::io("record import ownership", &path, error))?;
        paths::sync(&self.path)?;
        paths::sync(self.path.parent().unwrap())
    }

    pub(super) fn stage(
        mut self,
        entry: &ProfileName,
        files: Vec<(String, Vec<u8>)>,
        sha256: &str,
        deadline: Option<Instant>,
    ) -> Result<Package, Error> {
        let frame = skill_frame::encode(
            entry,
            sha256,
            files
                .iter()
                .map(|(path, bytes)| (path.as_str(), bytes.as_slice())),
        )
        .map_err(frame_error)?;
        drop(files);
        before_commit(deadline)?;
        let file = &mut self.file.as_mut().unwrap().file;
        let offset = file
            .stream_position()
            .map_err(|e| paths::io("locate staged frame", &self.path, e))?;
        file.write_all(&frame)
            .and_then(|()| file.seek(SeekFrom::Start(offset)))
            .map_err(|e| paths::io("stage skill frame", &self.path, e))?;
        drop(frame);
        let files =
            skill_frame::decode(BufReader::new(file), entry, sha256).map_err(frame_error)?;
        before_commit(deadline)?;
        Ok(Package::from_catalog_frame(files, sha256))
    }
}

impl Drop for ImportStage {
    fn drop(&mut self) {
        let Some(directory) = self.directory.take() else {
            return;
        };
        let _ = remove_stage(&self.path, &self.root, directory, self.file.take());
    }
}

fn inspect(path: &Path, kind: ObjectKind) -> Result<CheckedObject, Error> {
    platform::inspect(path, kind)?.ok_or(Error::Drift)
}

fn recover(root_path: &Path, root: &CheckedObject) -> Result<(), Error> {
    let entries =
        fs::read_dir(root_path).map_err(|e| paths::io("list import stages", root_path, e))?;
    for entry in entries {
        let entry = entry.map_err(|e| paths::io("list import stages", root_path, e))?;
        if entry.file_name().to_str().is_some_and(stage_name) {
            // A busy or unverifiable stage is never adopted or removed.
            let _ = recover_stage(&entry.path(), root);
        }
    }
    Ok(())
}

fn stage_name(name: &str) -> bool {
    let Some((process, sequence)) = name
        .strip_prefix(PREFIX)
        .and_then(|rest| rest.split_once('-'))
    else {
        return false;
    };
    process
        .parse::<u32>()
        .is_ok_and(|n| n != 0 && n.to_string() == process)
        && sequence
            .parse::<u64>()
            .is_ok_and(|n| n.to_string() == sequence)
}

fn recover_stage(path: &Path, root: &CheckedObject) -> Result<(), Error> {
    let directory = inspect(path, ObjectKind::Directory)?;
    let leaf = path.join(FILE);
    let inspected = inspect(&leaf, ObjectKind::File)?;
    let options = paths::options();
    #[cfg(windows)]
    let options = {
        use std::os::windows::fs::OpenOptionsExt;
        use windows_sys::Win32::Storage::FileSystem::FILE_FLAG_OPEN_REPARSE_POINT;
        let mut options = options;
        options.custom_flags(FILE_FLAG_OPEN_REPARSE_POINT);
        options
    };
    let opened = options
        .open(&leaf)
        .map_err(|e| paths::io("open import stage", &leaf, e))?;
    let file = platform::verify_opened(opened, &leaf, ObjectKind::File)?;
    if file.identity != inspected.identity {
        return Err(Error::Drift);
    }
    platform::single_link(&file.file)?;
    file.file
        .try_lock()
        .map_err(|error| paths::io("lock import stage", &leaf, error.into()))?;
    let mut header = Vec::new();
    BufReader::new((&file.file).take(OWNER_LIMIT))
        .read_until(b'\n', &mut header)
        .map_err(|e| paths::io("read import ownership", &leaf, e))?;
    let header = header.strip_suffix(b"\n").ok_or(Error::Drift)?;
    let ObjectOnly(owner): ObjectOnly<Owner> =
        serde_json::from_slice(header).map_err(|_| Error::Drift)?;
    if owner.version != 1
        || owner.root != root.identity
        || owner.directory != directory.identity
        || owner.file != file.identity
    {
        return Err(Error::Drift);
    }
    drop(inspected);
    remove_stage(path, root, directory, Some(file))
}

fn remove_stage(
    path: &Path,
    root: &CheckedObject,
    directory: CheckedObject,
    file: Option<CheckedObject>,
) -> Result<(), Error> {
    let identity = directory.identity.clone();
    if let Some(file) = file {
        for entry in fs::read_dir(path).map_err(|e| paths::io("inspect import stage", path, e))? {
            if entry
                .map_err(|e| paths::io("inspect import stage", path, e))?
                .file_name()
                != FILE
            {
                return Err(Error::Drift);
            }
        }
        let leaf = path.join(FILE);
        let id = file.identity;
        // Windows must close the lock handle before unlink. The writer has finished
        // using the file, and another collector must verify the same identity.
        #[cfg(windows)]
        drop(file.file);
        platform::alias_unlink_at(&directory, &leaf, &id)?;
    }
    drop(directory);
    remove_directory(root, path, &identity)
}

#[cfg(unix)]
fn remove_directory(
    root: &CheckedObject,
    path: &Path,
    identity: &FileIdentity,
) -> Result<(), Error> {
    use std::{ffi::CString, os::fd::AsRawFd};
    let found =
        platform::alias_open_at(root, path, ObjectKind::Directory, false)?.ok_or(Error::Drift)?;
    if &found.identity != identity {
        return Err(Error::Drift);
    }
    let name = CString::new(path.file_name().ok_or(Error::Drift)?.as_encoded_bytes())
        .map_err(|_| Error::Drift)?;
    // SAFETY: live checked parent and a single NUL-terminated name from that directory.
    if unsafe { libc::unlinkat(root.file.as_raw_fd(), name.as_ptr(), libc::AT_REMOVEDIR) } != 0 {
        return Err(paths::io(
            "remove import directory",
            path,
            std::io::Error::last_os_error(),
        ));
    }
    Ok(())
}

#[cfg(windows)]
fn remove_directory(
    _root: &CheckedObject,
    path: &Path,
    identity: &FileIdentity,
) -> Result<(), Error> {
    platform::remove_skill_leaf(path, identity, ObjectKind::Directory)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stage13_import_recovers_only_owned_and_inactive_stages() {
        let parent = std::env::var_os("LARPCC_TEST_PARENT")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from(env!("CARGO_MANIFEST_DIR")));
        #[cfg(unix)]
        let temp = {
            use std::os::unix::fs::PermissionsExt;
            tempfile::Builder::new()
                .permissions(fs::Permissions::from_mode(0o700))
                .tempdir_in(parent)
                .unwrap()
        };
        #[cfg(windows)]
        let temp = platform::fixture_private::tempdir(&parent).unwrap();

        let registry = Registry::at(temp.path().join("managed")).unwrap();
        let active = ImportStage::new(&registry).unwrap();
        let mut abandoned = ImportStage::new(&registry).unwrap();
        let abandoned_path = abandoned.path.clone();
        abandoned
            .file
            .as_mut()
            .unwrap()
            .file
            .write_all(b"incomplete frame")
            .unwrap();
        // Simulate a crash after the ownership record but before the frame was written.
        let directory = abandoned.directory.take();
        drop(abandoned);
        drop(directory);

        let foreign = registry.root().join("skill-import-4294967295-0");
        platform::create_directory(&foreign).unwrap();
        let foreign_child = foreign.join("unowned");
        platform::create_directory(&foreign_child).unwrap();

        let copied = registry.root().join("skill-import-4294967295-1");
        platform::create_directory(&copied).unwrap();
        platform::create_file(&copied.join(FILE))
            .unwrap()
            .file
            .write_all(&fs::read(abandoned_path.join(FILE)).unwrap())
            .unwrap();

        let mut altered = ImportStage::new(&registry).unwrap();
        // The abandoned stage was collected before this stage was created.
        assert!(!abandoned_path.exists());
        assert!(active.path.join(FILE).is_file());
        assert!(foreign_child.is_dir());
        assert!(copied.join(FILE).is_file());
        let altered_path = altered.path.clone();
        let extra = altered_path.join("unowned");
        platform::create_directory(&extra).unwrap();
        let directory = altered.directory.take();
        drop(altered);
        drop(directory);

        let next = ImportStage::new(&registry).unwrap();
        assert!(extra.is_dir());
        assert!(altered_path.join(FILE).is_file());
        assert!(active.path.join(FILE).is_file());
        let next_path = next.path.clone();
        drop(next);
        assert!(!next_path.exists());
    }
}
