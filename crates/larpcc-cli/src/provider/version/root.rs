use crate::registry::Error;
use std::{fs::File, path::Path};

#[cfg(target_os = "linux")]
use crate::platform::{CheckedObject, detection::strict_directory_identity, removal};
#[cfg(target_os = "linux")]
use std::{
    ffi::CString,
    io,
    os::unix::ffi::OsStrExt,
    path::{Component, PathBuf},
};

pub(crate) struct ProbeRoot {
    #[cfg(target_os = "linux")]
    chain: Vec<Directory>,
}

#[cfg(target_os = "linux")]
struct Directory {
    name: CString,
    path: PathBuf,
    object: CheckedObject,
}

impl ProbeRoot {
    #[cfg(not(target_os = "linux"))]
    pub(crate) fn open(
        _: &Path,
        _: impl Fn(&Path, Option<&File>) -> bool,
    ) -> Result<Option<Self>, Error> {
        Ok(None)
    }

    /// Pin each edge of the physical path without following links or looking
    /// up a component before discovery's exclusion guard has approved it.
    #[cfg(target_os = "linux")]
    pub(crate) fn open(
        path: &Path,
        allow: impl Fn(&Path, Option<&File>) -> bool,
    ) -> Result<Option<Self>, Error> {
        let base = Path::new("/");
        if !path.is_absolute()
            || path == base
            || path.as_os_str().len() > 4096
            || !allow(path, None)
            || !allow(base, None)
        {
            return Ok(None);
        }
        let file = Self::io(base, File::open(base))?;
        let identity = strict_directory_identity(base, &file, false)?;
        let mut chain = vec![Directory {
            name: c"/".to_owned(),
            path: base.into(),
            object: CheckedObject { file, identity },
        }];
        let mut parts = path.components();
        parts.next(); // absolute root
        for part in parts {
            if chain.len() >= 64 {
                return Ok(None);
            }
            let Component::Normal(name) = part else {
                return Ok(None);
            };
            let parent = chain.last().expect("filesystem root is pinned");
            let path = parent.path.join(name);
            if !allow(&path, Some(&parent.object.file)) {
                return Ok(None);
            }
            let name = CString::new(name.as_bytes()).map_err(|_| Error::Drift)?;
            let file = match removal::open_dir(&parent.object.file, &name) {
                Ok(file) => file,
                Err(error)
                    if matches!(
                        error.kind(),
                        io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
                    ) =>
                {
                    return Ok(None);
                }
                Err(error) => return Self::io(&path, Err(error)),
            };
            let identity = strict_directory_identity(&path, &file, false)?;
            chain.push(Directory {
                name,
                path,
                object: CheckedObject { file, identity },
            });
        }
        let root = Self { chain };
        root.recheck()?;
        Ok(Some(root))
    }

    #[cfg(target_os = "linux")]
    fn io<T>(path: &Path, result: io::Result<T>) -> Result<T, Error> {
        result.map_err(|source| Error::Io {
            action: "check probe root",
            path: path.into(),
            source,
        })
    }

    #[cfg(target_os = "linux")]
    pub(super) fn path(&self) -> &Path {
        &self.chain.last().expect("probe data root is pinned").path
    }

    #[cfg(target_os = "linux")]
    pub(crate) fn file(&self) -> &File {
        &self
            .chain
            .last()
            .expect("probe data root is pinned")
            .object
            .file
    }

    #[cfg(target_os = "linux")]
    pub(super) fn recheck(&self) -> Result<(), Error> {
        for (parent, child) in self.chain.iter().zip(self.chain.iter().skip(1)) {
            if !Self::io(
                &child.path,
                removal::link_matches(&parent.object.file, &child.name, &child.object.identity),
            )? {
                return Err(Error::Drift);
            }
        }
        for dir in &self.chain {
            let private = dir.path == self.path();
            if strict_directory_identity(&dir.path, &dir.object.file, private)?
                != dir.object.identity
            {
                return Err(Error::Drift);
            }
        }
        Ok(())
    }
}
