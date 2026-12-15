//! Skills filesystem operations. Callers must hold the registry lock and journal
//! every mutation before calling these primitives; this module creates no locks.
use crate::{
    platform::{self, CheckedObject, FileIdentity, ObjectKind},
    registry::ProfileName,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeSet,
    fs::{self, File},
    io::Read,
    path::{Component, Path, PathBuf},
};

pub const MAX_FILES: usize = 1_000;
pub const MAX_BYTES: u64 = 16 * 1024 * 1024;
pub const MAX_DEPTH: usize = 16;

#[derive(Debug, PartialEq, Eq)]
pub enum Error {
    Unsafe,
    FileLimit,
    TooLarge,
    Collision,
    Drift,
    Io,
}
pub type Result<T> = std::result::Result<T, Error>;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Entry {
    path: String,
    bytes: Vec<u8>,
}
/// Bounded snapshot; never rereads a source during installation.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Package {
    files: Vec<Entry>,
    directories: Vec<String>,
    pub sha256: String,
    /// `.DS_Store` files and `.git` entries an import skipped; never stored.
    #[serde(skip)]
    skipped: usize,
}

/// How a package is read: `skills add`, a trusted source, or a stage 26 import.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    Add,
    Source,
    #[cfg_attr(not(unix), allow(dead_code))]
    Import,
}

/// What an import skips inside a skill, never opening, entering or following
/// it: Finder's `.DS_Store` regular files and `.git` folders, regular files
/// (submodule or worktree pointers) or links. The name is checked first;
/// `meta` (no-follow) is called only for those two names.
pub(crate) fn import_noise(
    name: &str,
    meta: impl FnOnce() -> std::io::Result<fs::Metadata>,
) -> bool {
    match name {
        ".DS_Store" => meta().is_ok_and(|m| m.is_file()),
        ".git" => meta().is_ok_and(|m| m.is_dir() || m.is_file() || m.file_type().is_symlink()),
        _ => false,
    }
}

fn io_error(error: std::io::Error) -> Error {
    if platform::fd_exhausted(&error) {
        Error::FileLimit
    } else {
        Error::Io
    }
}
fn safety_error(error: crate::registry::Error) -> Error {
    if matches!(error,crate::registry::Error::Io{ref source,..} if platform::fd_exhausted(source)) {
        Error::FileLimit
    } else {
        Error::Unsafe
    }
}

fn checked(path: &Path, kind: ObjectKind) -> Result<CheckedObject> {
    platform::inspect(path, kind)
        .map_err(safety_error)?
        .ok_or(Error::Unsafe)
}

/// Retain existing trusted ancestry and additionally refuse symlink spelling.
fn ancestry(path: &Path) -> Result<platform::AnchoredPath> {
    if !path.is_absolute()
        || path.components().any(|c| {
            !matches!(
                c,
                Component::RootDir | Component::Prefix(_) | Component::Normal(_)
            )
        })
    {
        return Err(Error::Unsafe);
    }
    for parent in path.ancestors().skip(1) {
        let meta = fs::symlink_metadata(parent).map_err(io_error)?;
        if !meta.is_dir() || meta.file_type().is_symlink() {
            return Err(Error::Unsafe);
        }
        #[cfg(windows)]
        {
            use std::os::windows::fs::MetadataExt;
            if meta.file_attributes() & 0x400 != 0 {
                return Err(Error::Unsafe);
            }
        }
    }
    platform::anchor(path).map_err(safety_error)
}

fn single_link(file: &File) -> Result<()> {
    platform::single_link(file).map_err(safety_error)
}

// Portable spelling prevents ADS/device paths and case-insensitive collisions.
pub(crate) fn component(name: &str) -> Result<()> {
    let lower = name.to_ascii_lowercase();
    // No dot entries or credential-shaped names, including supporting directories.
    if name.starts_with('.')
        || lower == "auth.json"
        || lower.ends_with(".pem")
        || lower.starts_with("id_")
    {
        return Err(Error::Unsafe);
    }
    if name.is_empty()
        || name.len() > 255
        || name == "."
        || name == ".."
        || name.ends_with(['.', ' '])
        || name
            .chars()
            .any(|c| c.is_control() || !c.is_ascii() || "<>:\"/\\|?*".contains(c))
    {
        return Err(Error::Unsafe);
    }
    let stem = name.split('.').next().unwrap().to_ascii_lowercase();
    if matches!(stem.as_str(), "con" | "prn" | "aux" | "nul")
        || (stem.len() == 4
            && (stem.starts_with("com") || stem.starts_with("lpt"))
            && matches!(stem.as_bytes()[3], b'1'..=b'9'))
    {
        return Err(Error::Unsafe);
    }
    Ok(())
}

/// Validate only directory metadata before the registry authorizes package reads.
pub(crate) fn source_directory(path: &Path) -> Result<(CheckedObject, platform::AnchoredPath)> {
    let held = ancestry(path)?;
    let path: PathBuf = path.components().collect();
    let object =
        platform::read_skill_object(&path, ObjectKind::Directory, true).map_err(safety_error)?;
    Ok((object, held))
}

impl Package {
    /// File count and total bytes, for import scans.
    #[cfg(unix)]
    pub(crate) fn stats(&self) -> (usize, u64, usize) {
        (
            self.files.len(),
            self.files.iter().map(|f| f.bytes.len() as u64).sum(),
            self.skipped,
        )
    }
    pub(crate) fn catalog_files(&self) -> impl Iterator<Item = (&str, &[u8])> + Clone {
        self.files
            .iter()
            .map(|file| (file.path.as_str(), file.bytes.as_slice()))
    }

    /// The frame decoder has already verified the paths, ordering and package digest.
    pub(crate) fn from_catalog_frame(files: Vec<(String, Vec<u8>)>, sha256: &str) -> Self {
        let mut directories = BTreeSet::new();
        for (path, _) in &files {
            directories.extend(path.match_indices('/').map(|(end, _)| &path[..end]));
        }
        let directories = directories.into_iter().map(str::to_owned).collect();
        Self {
            files: files
                .into_iter()
                .map(|(path, bytes)| Entry { path, bytes })
                .collect(),
            directories,
            sha256: sha256.into(),
            skipped: 0,
        }
    }

    pub fn read(source: &Path) -> Result<Self> {
        Self::read_with(source, Mode::Add, None, MAX_BYTES)
    }
    pub fn source(source: &Path, expected: &FileIdentity) -> Result<Self> {
        Self::read_with(source, Mode::Source, Some(expected), MAX_BYTES)
    }
    /// Like `source`, but reads at most `limit` bytes in all (`TooLarge` beyond).
    #[cfg(unix)]
    pub(crate) fn source_within(
        source: &Path,
        expected: &FileIdentity,
        limit: u64,
    ) -> Result<Self> {
        Self::read_with(source, Mode::Import, Some(expected), limit.min(MAX_BYTES))
    }
    fn read_with(
        source: &Path,
        mode: Mode,
        expected: Option<&FileIdentity>,
        limit: u64,
    ) -> Result<Self> {
        let trusted_source = mode != Mode::Add;
        let _ancestors = ancestry(source)?;
        let source: PathBuf = source.components().collect();
        let _root = platform::read_skill_object(&source, ObjectKind::Directory, trusted_source)
            .map_err(safety_error)?;
        if expected.is_some_and(|identity| identity != &_root.identity) {
            return Err(Error::Unsafe);
        }
        let entry =
            platform::read_skill_object(&source.join("SKILL.md"), ObjectKind::File, trusted_source)
                .map_err(safety_error)?;
        single_link(&entry.file)?;
        let mut package = Self {
            files: Vec::new(),
            directories: Vec::new(),
            sha256: String::new(),
            skipped: 0,
        };
        let mut total = 0;
        package.walk(&source, "", 0, &mut total, mode, limit)?;
        if !package.files.iter().any(|f| f.path == "SKILL.md") {
            return Err(Error::Unsafe);
        }
        package.files.sort_by(|a, b| a.path.cmp(&b.path));
        package.directories.sort();
        let mut digest = Sha256::new();
        for entry in &package.files {
            digest.update((entry.path.len() as u64).to_be_bytes());
            digest.update(entry.path.as_bytes());
            digest.update((entry.bytes.len() as u64).to_be_bytes());
            digest.update(&entry.bytes);
        }
        package.sha256 = format!("{:x}", digest.finalize());
        Ok(package)
    }

    fn walk(
        &mut self,
        root: &Path,
        relative: &str,
        depth: usize,
        total: &mut u64,
        mode: Mode,
        limit: u64,
    ) -> Result<()> {
        let trusted_source = mode != Mode::Add;
        let path = if relative.is_empty() {
            root.to_path_buf()
        } else {
            root.join(relative)
        };
        let _directory = platform::read_skill_object(&path, ObjectKind::Directory, trusted_source)
            .map_err(safety_error)?;
        let mut names = BTreeSet::new();
        for entry in fs::read_dir(&path).map_err(io_error)? {
            let entry = entry.map_err(io_error)?;
            let name = entry.file_name().into_string().map_err(|_| Error::Unsafe)?;
            // `DirEntry::metadata` does not follow symlinks.
            if mode == Mode::Import && import_noise(&name, || entry.metadata()) {
                self.skipped += 1;
                continue;
            }
            component(&name)?;
            if !names.insert(name.to_ascii_lowercase()) {
                return Err(Error::Collision);
            }
            if depth + 1 > MAX_DEPTH {
                return Err(Error::TooLarge);
            }
            let relative = if relative.is_empty() {
                name
            } else {
                format!("{relative}/{name}")
            };
            let path = root.join(&relative);
            let meta = fs::symlink_metadata(&path).map_err(io_error)?;
            if meta.is_dir() && !meta.file_type().is_symlink() {
                // Bound empty directories too, so enumeration cannot exhaust memory.
                if self.directories.len() >= MAX_FILES {
                    return Err(Error::TooLarge);
                }
                self.directories.push(relative.clone());
                self.walk(root, &relative, depth + 1, total, mode, limit)?;
            } else {
                if self.files.len() >= MAX_FILES {
                    return Err(Error::TooLarge);
                }
                let object = platform::read_skill_object(&path, ObjectKind::File, trusted_source)
                    .map_err(safety_error)?;
                single_link(&object.file)?;
                let len = object.file.metadata().map_err(io_error)?.len();
                if len > limit - *total {
                    return Err(Error::TooLarge);
                }
                let mut bytes = Vec::new();
                (&object.file)
                    .take(limit - *total + 1)
                    .read_to_end(&mut bytes)
                    .map_err(io_error)?;
                if bytes.len() as u64 != len {
                    return Err(Error::Unsafe);
                }
                single_link(&object.file)?;
                *total += len;
                self.files.push(Entry {
                    path: relative,
                    bytes,
                });
            }
        }
        Ok(())
    }

    /// Destination must be absent and its parent prepared by the transaction.
    /// Failure leaves only journal-owned partial output for explicit recovery.
    #[cfg(test)]
    #[allow(dead_code)]
    pub fn copy_new(&self, destination: &Path) -> Result<FileIdentity> {
        use std::io::Write;
        let _ancestors = ancestry(destination)?;
        absent(destination)?;
        let directory = platform::create_directory(destination).map_err(safety_error)?;
        for relative in &self.directories {
            platform::create_directory(&destination.join(relative)).map_err(safety_error)?;
        }
        for entry in &self.files {
            let mut file = platform::create_file(&destination.join(&entry.path))
                .map_err(safety_error)?
                .file;
            file.write_all(&entry.bytes).map_err(io_error)?;
            file.sync_all().map_err(io_error)?;
        }
        Ok(directory.identity)
    }
}

#[cfg(any(unix, test))]
fn absent(path: &Path) -> Result<()> {
    match fs::symlink_metadata(path) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Ok(_) => Err(Error::Collision),
        Err(_) => Err(Error::Io),
    }
}

pub fn store_path(root: &Path, name: &ProfileName) -> PathBuf {
    root.join("shared/skills").join(name.as_str())
}

/// Copy ownership includes each regular file identity as well as its digest.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct OwnedCopy {
    identity: FileIdentity,
    files: Vec<(String, FileIdentity, String, u64)>,
    directories: Vec<(String, FileIdentity)>,
    sha256: String,
}
impl OwnedCopy {
    pub fn capture(path: &Path, sha256: &str) -> Result<Self> {
        let package = Package::read(path)?;
        if package.sha256 != sha256 {
            return Err(Error::Drift);
        }
        let mut files = Vec::new();
        for entry in package.files {
            files.push((
                entry.path.clone(),
                checked(&path.join(&entry.path), ObjectKind::File)?.identity,
                format!("{:x}", Sha256::digest(&entry.bytes)),
                entry.bytes.len() as u64,
            ));
        }
        let mut directories = Vec::new();
        for relative in package.directories {
            directories.push((
                relative.clone(),
                checked(&path.join(&relative), ObjectKind::Directory)?.identity,
            ));
        }
        Ok(Self {
            identity: checked(path, ObjectKind::Directory)?.identity,
            files,
            directories,
            sha256: sha256.into(),
        })
    }
    pub fn verify(&self, path: &Path) -> Result<()> {
        self.verify_contents(path, false).map_err(|_| Error::Drift)
    }

    /// Unlink exact proven leaves; never recursive deletion or following a target.
    #[cfg(test)]
    #[allow(dead_code)]
    pub fn remove(&self, path: &Path) -> Result<()> {
        self.verify(path)?;
        #[cfg(unix)]
        {
            self.remove_unix(path)
        }
        #[cfg(windows)]
        {
            self.remove_windows(path)
        }
    }
}

#[cfg(unix)]
impl OwnedCopy {
    fn remove_unix(&self, path: &Path) -> Result<()> {
        use std::{
            ffi::CString,
            os::{
                fd::{AsRawFd, FromRawFd},
                unix::fs::MetadataExt,
            },
        };
        fn name(value: &std::ffi::OsStr) -> Result<CString> {
            CString::new(value.as_encoded_bytes()).map_err(|_| Error::Unsafe)
        }
        fn open_directory(parent: &File, leaf: &std::ffi::OsStr) -> Result<File> {
            let leaf = name(leaf)?;
            // SAFETY: retained directory fd, valid C string; no symlink following.
            let fd = unsafe {
                libc::openat(
                    parent.as_raw_fd(),
                    leaf.as_ptr(),
                    libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
                )
            };
            if fd < 0 {
                return Err(Error::Drift);
            }
            // SAFETY: openat returned a newly owned fd.
            Ok(unsafe { File::from_raw_fd(fd) })
        }
        fn identity(file: &File) -> Result<FileIdentity> {
            let meta = file.metadata().map_err(io_error)?;
            Ok(FileIdentity::Unix {
                dev: meta.dev(),
                ino: meta.ino(),
            })
        }
        fn unlink(parent: &File, leaf: &std::ffi::OsStr, directory: bool) -> Result<()> {
            let leaf = name(leaf)?;
            // SAFETY: retained directory fd; unlinkat never traverses the leaf.
            if unsafe {
                libc::unlinkat(
                    parent.as_raw_fd(),
                    leaf.as_ptr(),
                    if directory { libc::AT_REMOVEDIR } else { 0 },
                )
            } != 0
                && std::io::Error::last_os_error().kind() != std::io::ErrorKind::NotFound
            {
                return Err(Error::Io);
            }
            io_phase("unlink")?;
            Ok(())
        }
        let _ancestors = ancestry(path)?;
        let parent = checked(path.parent().ok_or(Error::Unsafe)?, ObjectKind::Directory)?.file;
        let leaf = path.file_name().ok_or(Error::Unsafe)?;
        if !path.try_exists().map_err(io_error)? {
            return Ok(());
        }
        let root = open_directory(&parent, leaf)?;
        if identity(&root)? != self.identity {
            return Err(Error::Drift);
        }
        let mut held = std::collections::BTreeMap::new();
        held.insert(String::new(), root);
        for (relative, expected) in &self.directories {
            let relative_path = Path::new(relative);
            let parent_name = relative_path
                .parent()
                .and_then(Path::to_str)
                .ok_or(Error::Unsafe)?;
            if !path.join(relative).try_exists().map_err(io_error)? {
                continue;
            }
            let directory = open_directory(
                held.get(parent_name).ok_or(Error::Unsafe)?,
                relative_path.file_name().ok_or(Error::Unsafe)?,
            )?;
            if &identity(&directory)? != expected {
                return Err(Error::Drift);
            }
            held.insert(relative.clone(), directory);
        }
        for (relative, _, _, _) in &self.files {
            if !path.join(relative).try_exists().map_err(io_error)? {
                continue;
            }
            let relative_path = Path::new(relative);
            let parent_name = relative_path
                .parent()
                .and_then(Path::to_str)
                .ok_or(Error::Unsafe)?;
            unlink(
                held.get(parent_name).ok_or(Error::Unsafe)?,
                relative_path.file_name().ok_or(Error::Unsafe)?,
                false,
            )?;
        }
        for (relative, _) in self.directories.iter().rev() {
            if !path.join(relative).try_exists().map_err(io_error)? {
                continue;
            }
            let relative_path = Path::new(relative);
            let parent_name = relative_path
                .parent()
                .and_then(Path::to_str)
                .ok_or(Error::Unsafe)?;
            unlink(
                held.get(parent_name).ok_or(Error::Unsafe)?,
                relative_path.file_name().ok_or(Error::Unsafe)?,
                true,
            )?;
        }
        unlink(&parent, leaf, true)
    }
}

#[cfg(unix)]
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct OwnedLink {
    identity: FileIdentity,
    #[serde(with = "native_path")]
    target: PathBuf,
}
#[cfg(unix)]
impl OwnedLink {
    pub fn create(root: &Path, name: &ProfileName, path: &Path, sha256: &str) -> Result<Self> {
        let target = store_path(root, name);
        use std::os::unix::fs::MetadataExt;
        let _ancestors = ancestry(path)?;
        if Package::read(&target)?.sha256 != sha256 {
            return Err(Error::Drift);
        }
        absent(path)?;
        std::os::unix::fs::symlink(&target, path).map_err(io_error)?;
        let meta = fs::symlink_metadata(path).map_err(io_error)?;
        Ok(Self {
            identity: FileIdentity::Unix {
                dev: meta.dev(),
                ino: meta.ino(),
            },
            target,
        })
    }
    pub fn verify(&self, path: &Path) -> Result<()> {
        use std::os::unix::fs::MetadataExt;
        let _ancestors = ancestry(path)?;
        let meta = fs::symlink_metadata(path).map_err(|_| Error::Drift)?;
        if !meta.file_type().is_symlink()
            || (FileIdentity::Unix {
                dev: meta.dev(),
                ino: meta.ino(),
            }) != self.identity
            || fs::read_link(path).map_err(|_| Error::Drift)? != self.target
        {
            return Err(Error::Drift);
        }
        Ok(())
    }
    pub fn remove(&self, path: &Path) -> Result<()> {
        self.verify(path)?;
        fs::remove_file(path).map_err(io_error)
    }
}

impl Package {
    pub(crate) fn validate(&self) -> Result<()> {
        if self.files.len() > MAX_FILES || self.directories.len() > MAX_FILES {
            return Err(Error::TooLarge);
        }
        let mut total = 0u64;
        let mut paths = BTreeSet::new();
        for path in self
            .directories
            .iter()
            .map(String::as_str)
            .chain(self.files.iter().map(|f| f.path.as_str()))
        {
            relative(path)?;
            if !paths.insert(path.to_ascii_lowercase()) {
                return Err(Error::Collision);
            }
        }
        let mut digest = Sha256::new();
        let mut previous = None;
        for f in &self.files {
            if previous.is_some_and(|p: &str| p >= f.path.as_str()) {
                return Err(Error::Unsafe);
            }
            previous = Some(&f.path);
            total = total
                .checked_add(f.bytes.len() as u64)
                .ok_or(Error::TooLarge)?;
            if total > MAX_BYTES {
                return Err(Error::TooLarge);
            }
            digest.update((f.path.len() as u64).to_be_bytes());
            digest.update(f.path.as_bytes());
            digest.update((f.bytes.len() as u64).to_be_bytes());
            digest.update(&f.bytes);
        }
        if !self.files.iter().any(|f| f.path == "SKILL.md")
            || format!("{:x}", digest.finalize()) != self.sha256
        {
            return Err(Error::Unsafe);
        }
        Ok(())
    }
    /// Only for a journaled, preflight-absent destination. Resume exact prefixes;
    /// unrelated entries or changed bytes are never overwritten.
    pub(crate) fn resume_copy(&self, path: &Path) -> Result<()> {
        self.validate()?;
        let _ancestors = ancestry(path)?;
        if fs::symlink_metadata(path).is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound) {
            platform::create_directory(path).map_err(safety_error)?;
        }
        io_phase("directory")?;
        let mut held = vec![checked(path, ObjectKind::Directory)?];
        for relative in &self.directories {
            let child = path.join(relative);
            if fs::symlink_metadata(&child).is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound)
            {
                platform::create_directory(&child).map_err(safety_error)?;
            }
            held.push(checked(&child, ObjectKind::Directory)?);
        }
        // Enumerate names only; never read an unplanned file's contents.
        for dir in std::iter::once("").chain(self.directories.iter().map(String::as_str)) {
            for child in fs::read_dir(path.join(dir)).map_err(io_error)? {
                let child = child.map_err(io_error)?;
                let relative = child
                    .path()
                    .strip_prefix(path)
                    .map_err(|_| Error::Unsafe)?
                    .to_str()
                    .ok_or(Error::Unsafe)?
                    .replace('\\', "/");
                if !self.files.iter().any(|f| f.path == relative)
                    && !self.directories.contains(&relative)
                {
                    return Err(Error::Drift);
                }
            }
        }
        for entry in &self.files {
            let child = path.join(&entry.path);
            if fs::symlink_metadata(&child).is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound)
            {
                platform::create_file(&child).map_err(safety_error)?;
            }
            io_phase("file_created")?;
            let object = platform::read_skill_object(&child, ObjectKind::File, false)
                .map_err(safety_error)?;
            single_link(&object.file)?;
            let mut bytes = Vec::new();
            (&object.file)
                .take(entry.bytes.len() as u64 + 1)
                .read_to_end(&mut bytes)
                .map_err(io_error)?;
            if !entry.bytes.starts_with(&bytes) {
                return Err(Error::Drift);
            }
            let identity = object.identity;
            drop(object.file);
            platform::append_skill_file(&child, &identity, &entry.bytes[bytes.len()..])
                .map_err(safety_error)?;
            io_phase("file_written")?;
        }
        #[cfg(unix)]
        {
            for object in held.iter().rev() {
                object.file.sync_all().map_err(io_error)?;
            }
        }
        Ok(())
    }
}

fn relative(path: &str) -> Result<()> {
    if path.is_empty() || path.split('/').count() > MAX_DEPTH {
        return Err(Error::Unsafe);
    }
    for part in path.split('/') {
        component(part)?;
    }
    Ok(())
}
impl OwnedCopy {
    pub(crate) fn validate(&self) -> Result<()> {
        if self.files.len() > MAX_FILES || self.directories.len() > MAX_FILES {
            return Err(Error::TooLarge);
        }
        let mut names = BTreeSet::new();
        for path in self
            .files
            .iter()
            .map(|f| &f.0)
            .chain(self.directories.iter().map(|d| &d.0))
        {
            relative(path)?;
            if !names.insert(path.to_ascii_lowercase()) {
                return Err(Error::Unsafe);
            }
        }
        if self
            .files
            .iter()
            .map(|f| f.3)
            .try_fold(0u64, u64::checked_add)
            .is_none_or(|n| n > MAX_BYTES)
        {
            return Err(Error::TooLarge);
        }
        if !self.files.iter().any(|f| f.0 == "SKILL.md")
            || self.files.windows(2).any(|w| w[0].0 >= w[1].0)
            || self.directories.windows(2).any(|w| w[0].0 >= w[1].0)
        {
            return Err(Error::Unsafe);
        }
        for path in self
            .files
            .iter()
            .map(|f| &f.0)
            .chain(self.directories.iter().map(|d| &d.0))
        {
            if let Some(parent) = path.rsplit_once('/').map(|p| p.0)
                && !self.directories.iter().any(|d| d.0 == parent)
            {
                return Err(Error::Unsafe);
            }
        }
        Ok(())
    }
    /// Verify remaining entries against the journaled manifest; missing leaves
    /// represent completed unlinks. No unknown entry is read or removed.
    fn verify_contents(&self, path: &Path, allow_missing: bool) -> Result<()> {
        self.validate()?;
        let _ancestors = ancestry(path)?;
        match fs::symlink_metadata(path) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound && allow_missing => return Ok(()),
            Err(_) => return Err(Error::Drift),
            Ok(_) => (),
        }
        if checked(path, ObjectKind::Directory)?.identity != self.identity {
            return Err(Error::Drift);
        }
        for (relative, id) in &self.directories {
            let exists = fs::symlink_metadata(path.join(relative)).is_ok();
            if (!exists && !allow_missing)
                || (exists && checked(&path.join(relative), ObjectKind::Directory)?.identity != *id)
            {
                return Err(Error::Drift);
            }
        }
        for dir in std::iter::once("").chain(self.directories.iter().map(|d| d.0.as_str())) {
            let directory = path.join(dir);
            if !directory.try_exists().map_err(io_error)? {
                continue;
            }
            for child in fs::read_dir(directory).map_err(io_error)? {
                let child = child.map_err(io_error)?;
                let relative = child
                    .path()
                    .strip_prefix(path)
                    .map_err(|_| Error::Unsafe)?
                    .to_str()
                    .ok_or(Error::Unsafe)?
                    .replace('\\', "/");
                if !self.files.iter().any(|f| f.0 == relative)
                    && !self.directories.iter().any(|d| d.0 == relative)
                {
                    return Err(Error::Drift);
                }
            }
        }
        for (relative, id, digest, len) in &self.files {
            let child = path.join(relative);
            if fs::symlink_metadata(&child).is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound)
            {
                if allow_missing {
                    continue;
                } else {
                    return Err(Error::Drift);
                }
            }
            let object = platform::read_skill_object(&child, ObjectKind::File, false)
                .map_err(safety_error)?;
            single_link(&object.file)?;
            if object.identity != *id {
                return Err(Error::Drift);
            }
            let mut bytes = Vec::new();
            (&object.file)
                .take(*len + 1)
                .read_to_end(&mut bytes)
                .map_err(io_error)?;
            if bytes.len() as u64 != *len || format!("{:x}", Sha256::digest(bytes)) != *digest {
                return Err(Error::Drift);
            }
        }
        Ok(())
    }
    pub(crate) fn resume_remove(&self, path: &Path) -> Result<()> {
        self.verify_contents(path, true)?;
        if fs::symlink_metadata(path).is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound) {
            return Ok(());
        }
        #[cfg(unix)]
        {
            self.remove_unix(path)
        }
        #[cfg(windows)]
        {
            self.remove_windows(path)
        }
    }
    #[cfg(windows)]
    fn remove_windows(&self, path: &Path) -> Result<()> {
        let _ancestors = ancestry(path)?;
        let root = checked(path, ObjectKind::Directory)?;
        if root.identity != self.identity {
            return Err(Error::Drift);
        }
        let mut held = Vec::new();
        for (relative, identity) in &self.directories {
            let child = path.join(relative);
            if fs::symlink_metadata(&child).is_ok() {
                let object = checked(&child, ObjectKind::Directory)?;
                if object.identity != *identity {
                    return Err(Error::Drift);
                }
                held.push((relative, object));
            }
        }
        for (relative, identity, _, _) in &self.files {
            let child = path.join(relative);
            if fs::symlink_metadata(&child).is_ok() {
                platform::remove_skill_leaf(&child, identity, ObjectKind::File)
                    .map_err(safety_error)?;
                io_phase("unlink")?;
            }
        }
        while let Some((relative, object)) = held.pop() {
            let identity = object.identity;
            drop(object.file);
            platform::remove_skill_leaf(&path.join(relative), &identity, ObjectKind::Directory)
                .map_err(safety_error)?;
        }
        drop(root.file);
        platform::remove_skill_leaf(path, &self.identity, ObjectKind::Directory)
            .map_err(|_| Error::Unsafe)
    }
}

#[cfg(unix)]
impl OwnedLink {
    pub(crate) fn validate_internal(&self, root: &Path, name: &ProfileName) -> Result<()> {
        if self.target != store_path(root, name) {
            return Err(Error::Unsafe);
        }
        Ok(())
    }
    pub(crate) fn capture_internal(root: &Path, name: &ProfileName, path: &Path) -> Result<Self> {
        use std::os::unix::fs::MetadataExt;
        let target = store_path(root, name);
        let meta = fs::symlink_metadata(path).map_err(io_error)?;
        if !meta.file_type().is_symlink() || fs::read_link(path).map_err(io_error)? != target {
            return Err(Error::Drift);
        }
        let receipt = Self {
            identity: FileIdentity::Unix {
                dev: meta.dev(),
                ino: meta.ino(),
            },
            target,
        };
        receipt.verify(path)?;
        Ok(receipt)
    }
}

impl Package {
    pub(crate) fn validate_copy_destination(&self, path: &Path) -> Result<()> {
        validate_native_path(path, ObjectKind::Directory)?;
        let ancestors = platform::anchor(path).map_err(safety_error)?;
        let parent = ancestors.ancestors.last().ok_or(Error::Unsafe)?;
        let name_limit = native_name_limit(&parent.file)?;
        for (relative, kind) in self
            .directories
            .iter()
            .map(|dir| (dir.as_str(), ObjectKind::Directory))
            .chain(
                self.files
                    .iter()
                    .map(|entry| (entry.path.as_str(), ObjectKind::File)),
            )
        {
            // Frame and package paths are portable ASCII components.
            if relative.rsplit('/').next().unwrap().len() > name_limit {
                return Err(Error::TooLarge);
            }
            validate_native_path(&path.join(relative), kind)?;
        }
        #[cfg(windows)]
        self.probe_copy_names(path)?;
        Ok(())
    }

    #[cfg(windows)]
    fn probe_copy_names(&self, path: &Path) -> Result<()> {
        let probe = DestinationProbe::new(path)?;
        let mut created = Vec::new();
        let result = (|| {
            // Use exclusive creation in the same order as replay, including
            // directories before files, to detect aliases across object kinds.
            for (relative, kind) in self
                .directories
                .iter()
                .map(|name| (name, ObjectKind::Directory))
                .chain(
                    self.files
                        .iter()
                        .map(|entry| (&entry.path, ObjectKind::File)),
                )
            {
                let path = probe.path.join(relative);
                match fs::symlink_metadata(&path) {
                    Ok(_) => return Err(Error::Collision),
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => (),
                    Err(error) => return Err(io_error(error)),
                }
                let object = match kind {
                    ObjectKind::Directory => platform::create_directory(&path),
                    ObjectKind::File => platform::create_file(&path),
                }
                .map_err(|error| match error {
                    crate::registry::Error::Io { source, .. }
                        if source.kind() == std::io::ErrorKind::AlreadyExists =>
                    {
                        Error::Collision
                    }
                    other => safety_error(other),
                })?;
                created.push((path, object.identity, kind));
            }
            Ok(())
        })();
        let mut cleanup = Ok(());
        for (path, identity, kind) in created.into_iter().rev() {
            if let Err(error) = platform::remove_skill_leaf(&path, &identity, kind) {
                cleanup = Err(safety_error(error));
            }
        }
        let removed = probe.remove();
        removed.and(cleanup).and(result)
    }

    pub(crate) fn manifest_bound(&self) -> Result<usize> {
        let paths = serde_json::to_vec(
            &self
                .files
                .iter()
                .map(|f| &f.path)
                .chain(self.directories.iter())
                .collect::<Vec<_>>(),
        )
        .map_err(|_| Error::Unsafe)?
        .len();
        // Each receipt adds bounded identity, hash and length fields to each path.
        Ok(paths + (self.files.len() + self.directories.len()) * 256 + 1024)
    }
}

// A fresh namespace on the destination filesystem, under the caller's held lock.
struct DestinationProbe {
    path: PathBuf,
    directory: CheckedObject,
    _ancestors: platform::AnchoredPath,
}

impl DestinationProbe {
    fn new(destination: &Path) -> Result<Self> {
        use std::sync::atomic::{AtomicU32, Ordering};
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let mut parent = destination.parent().ok_or(Error::Unsafe)?;
        while platform::inspect(parent, ObjectKind::Directory)
            .map_err(safety_error)?
            .is_none()
        {
            parent = parent.parent().ok_or(Error::Unsafe)?;
        }
        let ancestors = ancestry(&parent.join("probe"))?;
        // The scratch name can be longer than the actual destination name.
        #[cfg(windows)]
        let parent = {
            let held = ancestors.ancestors.last().ok_or(Error::Unsafe)?;
            platform::resolved(&held.file, parent).map_err(safety_error)?
        };
        for _ in 0..32 {
            let suffix = NEXT
                .fetch_add(1, Ordering::Relaxed)
                .wrapping_add(std::process::id());
            let path = parent.join(format!("~p{:06x}", suffix & 0xff_ffff));
            match platform::create_directory(&path) {
                Ok(directory) => {
                    return Ok(Self {
                        path,
                        directory,
                        _ancestors: ancestors,
                    });
                }
                Err(crate::registry::Error::Io { source, .. })
                    if source.kind() == std::io::ErrorKind::AlreadyExists => {}
                Err(error) => return Err(safety_error(error)),
            }
        }
        Err(Error::Collision)
    }

    fn remove(self) -> Result<()> {
        let identity = self.directory.identity;
        drop(self.directory.file);
        #[cfg(windows)]
        {
            platform::remove_skill_leaf(&self.path, &identity, ObjectKind::Directory)
                .map_err(safety_error)
        }
        #[cfg(unix)]
        {
            if checked(&self.path, ObjectKind::Directory)?.identity != identity {
                return Err(Error::Drift);
            }
            fs::remove_dir(&self.path).map_err(io_error)
        }
    }
}

#[cfg(unix)]
pub(crate) fn validate_link_destination(path: &Path, target: &Path) -> Result<()> {
    validate_native_path(path, ObjectKind::File)?;
    let probe = DestinationProbe::new(path)?;
    let link = probe.path.join("link");
    let result = match std::os::unix::fs::symlink(target, &link) {
        Ok(()) => fs::remove_file(&link).map_err(io_error),
        Err(error) if error.raw_os_error() == Some(libc::ENAMETOOLONG) => Err(Error::TooLarge),
        Err(error) => Err(io_error(error)),
    };
    let removed = probe.remove();
    result.and(removed)
}

#[cfg(unix)]
fn validate_native_path(path: &Path, _kind: ObjectKind) -> Result<()> {
    if path.as_os_str().as_encoded_bytes().len() >= libc::PATH_MAX as usize {
        return Err(Error::TooLarge);
    }
    Ok(())
}

#[cfg(unix)]
fn native_name_limit(parent: &File) -> Result<usize> {
    use std::os::fd::AsRawFd;
    // SAFETY: the handle is live and fpathconf reads a filesystem limit.
    let limit = unsafe { libc::fpathconf(parent.as_raw_fd(), libc::_PC_NAME_MAX) };
    usize::try_from(limit).map_err(|_| Error::Unsafe)
}

#[cfg(windows)]
fn validate_native_path(path: &Path, kind: ObjectKind) -> Result<()> {
    use std::{os::windows::ffi::OsStrExt, path::Prefix};

    // The checked Win32 calls receive the original spelling; this binary does
    // not opt into long paths for ordinary drive prefixes.
    let extended = matches!(
        path.components().next(),
        Some(Component::Prefix(prefix)) if matches!(prefix.kind(), Prefix::VerbatimDisk(_))
    );
    let units = path.as_os_str().encode_wide().count();
    let limit = match (extended, kind) {
        // Leave room for the NUL and directory enumeration suffix.
        (true, ObjectKind::Directory) => 32_764,
        (true, ObjectKind::File) => 32_766,
        (false, ObjectKind::Directory) => 248,
        (false, ObjectKind::File) => 259,
    };
    if units > limit {
        return Err(Error::TooLarge);
    }
    Ok(())
}

#[cfg(windows)]
fn native_name_limit(parent: &File) -> Result<usize> {
    use std::{os::windows::io::AsRawHandle, ptr::null_mut};
    use windows_sys::Win32::Storage::FileSystem::GetVolumeInformationByHandleW;

    let mut limit = 0;
    // SAFETY: live directory handle and writable component-length output.
    if unsafe {
        GetVolumeInformationByHandleW(
            parent.as_raw_handle(),
            null_mut(),
            0,
            null_mut(),
            &mut limit,
            null_mut(),
            null_mut(),
            0,
        )
    } == 0
        || limit == 0
    {
        return Err(Error::Unsafe);
    }
    Ok(limit as usize)
}

// Persist the exact native link target, including non-Unicode managed roots.
#[cfg(unix)]
mod native_path {
    use serde::{Deserialize, Deserializer, Serialize, Serializer};
    use std::{os::unix::ffi::OsStringExt, path::PathBuf};
    pub fn serialize<S: Serializer>(
        path: &std::path::Path,
        serializer: S,
    ) -> std::result::Result<S::Ok, S::Error> {
        path.as_os_str().as_encoded_bytes().serialize(serializer)
    }
    pub fn deserialize<'de, D: Deserializer<'de>>(
        deserializer: D,
    ) -> std::result::Result<PathBuf, D::Error> {
        Ok(std::ffi::OsString::from_vec(Vec::<u8>::deserialize(deserializer)?).into())
    }
}

impl OwnedCopy {
    pub(crate) fn digest(&self) -> &str {
        &self.sha256
    }
}

#[cfg(test)]
thread_local! {static IO_FAULT:std::cell::RefCell<Option<&'static str>>=const{std::cell::RefCell::new(None)};}
#[cfg(test)]
pub(crate) fn set_io_fault(phase: Option<&'static str>) {
    IO_FAULT.with(|f| *f.borrow_mut() = phase);
}
fn io_phase(_phase: &str) -> Result<()> {
    #[cfg(test)]
    if IO_FAULT.with(|f| f.borrow().is_some_and(|v| v == _phase)) {
        return Err(Error::Io);
    }
    Ok(())
}
