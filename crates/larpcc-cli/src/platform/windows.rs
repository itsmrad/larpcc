use super::*;
use std::{
    ffi::{OsString, c_void},
    io,
    mem::{size_of, zeroed},
    os::windows::{
        ffi::{OsStrExt, OsStringExt},
        io::{AsRawHandle, FromRawHandle, OwnedHandle},
    },
    path::{Component, Prefix},
    ptr::{null, null_mut},
};
use windows_sys::Win32::{
    Foundation::*,
    Security::{Authorization::*, *},
    Storage::FileSystem::*,
    System::{
        SystemServices::FILE_PERSISTENT_ACLS,
        Threading::{GetCurrentProcess, OpenProcessToken},
    },
};

fn unsafe_path(path: &Path, reason: &str) -> Error {
    Error::Unsafe {
        path: path.into(),
        reason: reason.into(),
    }
}
fn io_path(path: &Path, action: &'static str) -> Error {
    Error::Io {
        path: path.into(),
        action,
        source: io::Error::last_os_error(),
    }
}
fn wide(path: &Path) -> Result<Vec<u16>, Error> {
    let mut text: Vec<_> = path.as_os_str().encode_wide().collect();
    if text.contains(&0) {
        return Err(unsafe_path(path, "contains a NUL character"));
    }
    text.push(0);
    Ok(text)
}

pub(crate) fn journal_rename(
    from: &Path,
    to: &Path,
) -> Result<impl FnMut() -> io::Result<()>, Error> {
    let encode = |path: &Path| {
        drive_root(path)?;
        let mut name = wide(path)?;
        if matches!(path.components().next(), Some(Component::Prefix(p)) if matches!(p.kind(), Prefix::Disk(_)))
        {
            for unit in &mut name {
                if *unit == b'/' as u16 {
                    *unit = b'\\' as u16;
                }
            }
            name.splice(..0, r"\\?\".encode_utf16());
        }
        Ok::<_, Error>(name)
    };
    let from = encode(from)?;
    let to = encode(to)?;
    Ok(move || {
        // One native call per gate check, without the fallback inside std::fs::rename.
        // SAFETY: both buffers remain live and NUL-terminated through the call.
        if unsafe { MoveFileExW(from.as_ptr(), to.as_ptr(), MOVEFILE_REPLACE_EXISTING) } == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    })
}

// Only local drive namespaces are admitted, including canonical verbatim disk paths.
fn drive_root(path: &Path) -> Result<PathBuf, Error> {
    match path.components().next() {
        Some(Component::Prefix(p)) => match p.kind() {
            Prefix::Disk(_) | Prefix::VerbatimDisk(_) if path.is_absolute() => {
                let mut root = PathBuf::from(p.as_os_str());
                root.push(r"\");
                Ok(root)
            }
            _ => Err(unsafe_path(
                path,
                "access control cannot be verified on this volume",
            )),
        },
        _ => Err(unsafe_path(
            path,
            "access control cannot be verified on this volume",
        )),
    }
}

struct Local(*mut c_void);
impl Drop for Local {
    fn drop(&mut self) {
        // SAFETY: allocations are returned by the LocalAlloc-family security APIs.
        unsafe {
            LocalFree(self.0);
        }
    }
}
fn descriptor(sddl: &str, path: &Path) -> Result<Local, Error> {
    let text: Vec<u16> = sddl.encode_utf16().chain(Some(0)).collect();
    let mut ptr = null_mut();
    // SAFETY: terminated input and valid output; allocation is owned by Local.
    if unsafe {
        ConvertStringSecurityDescriptorToSecurityDescriptorW(text.as_ptr(), 1, &mut ptr, null_mut())
    } == 0
    {
        return Err(io_path(path, "create security descriptor"));
    }
    Ok(Local(ptr))
}
fn sid_bytes(bytes: &[u8]) -> Option<&[u8]> {
    if bytes.len() < 8 || bytes[0] != 1 || bytes[1] > 15 {
        return None;
    }
    bytes.get(..8 + usize::from(bytes[1]) * 4)
}
fn user_sid(path: &Path) -> Result<Vec<u8>, Error> {
    let mut token = null_mut();
    // SAFETY: current process pseudo-handle and valid token output.
    if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) } == 0 {
        return Err(io_path(path, "query current user"));
    }
    // SAFETY: successful API transferred a real token handle.
    let token = unsafe { OwnedHandle::from_raw_handle(token) };
    let mut needed = 0;
    // SAFETY: first call only queries buffer length.
    unsafe {
        GetTokenInformation(token.as_raw_handle(), TokenUser, null_mut(), 0, &mut needed);
    }
    if needed < size_of::<TOKEN_USER>() as u32 || needed > 65536 {
        return Err(unsafe_path(path, "access control cannot be verified"));
    }
    let mut buf = vec![0usize; (needed as usize).div_ceil(size_of::<usize>())];
    // SAFETY: aligned buffer of at least needed bytes, held until SID copied.
    if unsafe {
        GetTokenInformation(
            token.as_raw_handle(),
            TokenUser,
            buf.as_mut_ptr().cast(),
            needed,
            &mut needed,
        )
    } == 0
    {
        return Err(io_path(path, "query current user"));
    }
    // SAFETY: TOKEN_USER is initialized and correctly aligned by the successful API.
    let sid = unsafe { (*(buf.as_ptr().cast::<TOKEN_USER>())).User.Sid };
    let start = buf.as_ptr() as usize;
    let offset = (sid as usize)
        .checked_sub(start)
        .ok_or_else(|| unsafe_path(path, "access control cannot be verified"))?;
    // SAFETY: buffer allocation is initialized and its complete byte range is valid.
    let bytes = unsafe {
        std::slice::from_raw_parts(buf.as_ptr().cast::<u8>(), buf.len() * size_of::<usize>())
    };
    sid_bytes(bytes.get(offset..).unwrap_or_default())
        .map(<[u8]>::to_vec)
        .ok_or_else(|| unsafe_path(path, "access control cannot be verified"))
}
fn sid_string(sid: &[u8]) -> String {
    let authority = sid[2..8].iter().fold(0u64, |v, b| (v << 8) | u64::from(*b));
    let mut text = format!("S-1-{authority}");
    for part in sid[8..].as_chunks::<4>().0 {
        text.push_str(&format!("-{}", u32::from_le_bytes(*part)));
    }
    text
}
fn trusted(sid: &[u8], user: &[u8], installer: bool) -> bool {
    sid == user
        || matches!(sid_string(sid).as_str(), "S-1-5-18" | "S-1-5-32-544")
        || (installer
            && sid_string(sid) == "S-1-5-80-956008885-3418522649-1831038044-1853292631-2271478464")
}
#[derive(Clone, Copy, PartialEq)]
enum Policy {
    Managed,
    Ancestor,
    Executable,
}

// Parse ordinary ACEs as bounded bytes; never cast unchecked ACE or SID layouts.
fn check_acl(acl: &[u8], user: &[u8], policy: Policy) -> Result<(), &'static str> {
    let bad = "contains an unsupported access control entry";
    if acl.len() < 8 || !matches!(acl[0], 2 | 4) {
        return Err(bad);
    }
    let length = u16::from_le_bytes([acl[2], acl[3]]) as usize;
    if length < 8 || length > acl.len() {
        return Err(bad);
    }
    let count = u16::from_le_bytes([acl[4], acl[5]]);
    if count == 0 {
        return Err("has an empty access control list");
    }
    let mut pos = 8;
    for _ in 0..count {
        let header = acl.get(pos..pos + 4).ok_or(bad)?;
        if header[0] > 1 || header[1] & !0x1f != 0 {
            return Err(bad);
        }
        let n = u16::from_le_bytes([header[2], header[3]]) as usize;
        if n < 16 || !n.is_multiple_of(4) {
            return Err(bad);
        }
        let ace = acl
            .get(pos..pos + n)
            .filter(|_| pos + n <= length)
            .ok_or(bad)?;
        let mask = u32::from_le_bytes(ace[4..8].try_into().map_err(|_| bad)?);
        // File-specific rights, standard rights and generic rights only.
        if mask & !0xf01f01ff != 0 {
            return Err(bad);
        }
        let sid = sid_bytes(&ace[8..])
            .filter(|s| s.len() + 8 == n)
            .ok_or(bad)?;
        if header[0] == 0 && mask != 0 {
            match policy {
                Policy::Managed if !trusted(sid, user, false) => {
                    return Err("grants access to other users");
                }
                Policy::Ancestor if header[1] & 8 != 0 => (),
                Policy::Ancestor if !trusted(sid, user, true) && mask & !0xa01200af != 0 => {
                    return Err("has a foreign-writable ancestor");
                }
                Policy::Executable if !trusted(sid, user, true) && mask & 0x500d0156 != 0 => {
                    return Err("grants write access to other users");
                }
                _ => (),
            }
        }
        pos += n;
    }
    Ok(())
}
fn security(file: &File, path: &Path, policy: Policy) -> Result<(), Error> {
    let user = user_sid(path)?;
    let mut owner = null_mut();
    let mut raw = null_mut();
    // SAFETY: handle is live; only owner/DACL requested, no writes or contents.
    let code = unsafe {
        GetSecurityInfo(
            file.as_raw_handle(),
            SE_FILE_OBJECT,
            OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION,
            &mut owner,
            null_mut(),
            null_mut(),
            null_mut(),
            &mut raw,
        )
    };
    if code != 0 {
        return Err(unsafe_path(path, "access control cannot be verified"));
    }
    let sd = Local(raw);
    // SAFETY: GetSecurityInfo returned a self-relative security descriptor allocation.
    if sd.0.is_null() || unsafe { IsValidSecurityDescriptor(sd.0) } == 0 {
        return Err(unsafe_path(path, "access control cannot be verified"));
    }
    // SAFETY: descriptor has been validated; size describes this allocation.
    let len = unsafe { GetSecurityDescriptorLength(sd.0) } as usize;
    // SAFETY: descriptor is valid for its reported byte size until sd drops.
    let bytes = unsafe { std::slice::from_raw_parts(sd.0.cast::<u8>(), len) };
    let at = |ptr: *mut c_void| -> Option<&[u8]> {
        bytes.get((ptr as usize).checked_sub(sd.0 as usize)?..)
    };
    let owner = at(owner)
        .and_then(sid_bytes)
        .ok_or_else(|| unsafe_path(path, "access control cannot be verified"))?;
    let owner_ok = if policy == Policy::Managed {
        owner == user || sid_string(owner) == "S-1-5-32-544"
    } else {
        trusted(owner, &user, true)
    };
    if !owner_ok {
        return Err(unsafe_path(
            path,
            if policy == Policy::Managed {
                "owner is not a trusted managed-path owner"
            } else {
                "is owned by an untrusted principal"
            },
        ));
    }
    let (mut control, mut revision, mut present, mut defaulted) = (0, 0, 0, 0);
    let mut dacl = null_mut();
    // SAFETY: validated descriptor; all output pointers are live and correctly typed.
    if unsafe { GetSecurityDescriptorControl(sd.0, &mut control, &mut revision) } == 0
        || unsafe { GetSecurityDescriptorDacl(sd.0, &mut present, &mut dacl, &mut defaulted) } == 0
    {
        return Err(unsafe_path(path, "access control cannot be verified"));
    }
    if present == 0 || dacl.is_null() {
        return Err(unsafe_path(path, "has no access control list"));
    }
    if policy == Policy::Managed && control & SE_DACL_PROTECTED == 0 {
        return Err(unsafe_path(path, "has an unprotected access control list"));
    }
    let acl =
        at(dacl.cast()).ok_or_else(|| unsafe_path(path, "access control cannot be verified"))?;
    check_acl(acl, &user, policy).map_err(|r| unsafe_path(path, r))
}
fn local_acl_volume(drive_type: u32, flags: u32) -> bool {
    matches!(drive_type, 2 | 3 | 5 | 6) && flags & FILE_PERSISTENT_ACLS != 0
}
fn verify(
    file: File,
    path: &Path,
    kind: ObjectKind,
    policy: Policy,
) -> Result<CheckedObject, Error> {
    // SAFETY: zero is valid initialization for these plain output structures.
    let (mut tag, mut id): (FILE_ATTRIBUTE_TAG_INFO, FILE_ID_INFO) =
        unsafe { (zeroed(), zeroed()) };
    // SAFETY: live handle and correctly sized writable output structures.
    if unsafe {
        GetFileInformationByHandleEx(
            file.as_raw_handle(),
            FileAttributeTagInfo,
            (&mut tag as *mut FILE_ATTRIBUTE_TAG_INFO).cast(),
            size_of::<FILE_ATTRIBUTE_TAG_INFO>() as u32,
        )
    } == 0
    {
        return Err(io_path(path, "inspect opened object"));
    }
    if tag.FileAttributes & FILE_ATTRIBUTE_REPARSE_POINT != 0 || tag.ReparseTag != 0 {
        return Err(unsafe_path(path, "is a symbolic link or reparse point"));
    }
    // SAFETY: live file handle; query has no borrowed outputs.
    if unsafe { GetFileType(file.as_raw_handle()) } != FILE_TYPE_DISK {
        return Err(unsafe_path(path, "is not a regular file"));
    }
    if (tag.FileAttributes & FILE_ATTRIBUTE_DIRECTORY != 0) != (kind == ObjectKind::Directory) {
        return Err(unsafe_path(
            path,
            if kind == ObjectKind::Directory {
                "is not a directory"
            } else {
                "is not a regular file"
            },
        ));
    }
    let root = wide(&drive_root(path)?)?;
    let mut flags = 0;
    // SAFETY: terminated local root; live handle and valid optional query outputs.
    let drive_type = unsafe { GetDriveTypeW(root.as_ptr()) };
    if unsafe {
        GetVolumeInformationByHandleW(
            file.as_raw_handle(),
            null_mut(),
            0,
            null_mut(),
            null_mut(),
            &mut flags,
            null_mut(),
            0,
        )
    } == 0
        || !local_acl_volume(drive_type, flags)
    {
        return Err(unsafe_path(
            path,
            "access control cannot be verified on this volume",
        ));
    }
    security(&file, path, policy)?;
    // SAFETY: live handle and correctly sized output buffer, no borrowed pointers.
    if unsafe {
        GetFileInformationByHandleEx(
            file.as_raw_handle(),
            FileIdInfo,
            (&mut id as *mut FILE_ID_INFO).cast(),
            size_of::<FILE_ID_INFO>() as u32,
        )
    } == 0
    {
        return Err(unsafe_path(path, "filesystem identity cannot be verified"));
    }
    Ok(CheckedObject {
        file,
        identity: FileIdentity::Windows {
            volume: id.VolumeSerialNumber,
            id: id.FileId.Identifier,
        },
    })
}
fn open(path: &Path, access: u32, sharing: u32) -> Result<Option<File>, Error> {
    let name = wide(path)?;
    // SAFETY: terminated path; null security attributes ensure noninheritance.
    let h = unsafe {
        CreateFileW(
            name.as_ptr(),
            access,
            sharing,
            null(),
            OPEN_EXISTING,
            FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT,
            null_mut(),
        )
    };
    if h == INVALID_HANDLE_VALUE {
        let err = io::Error::last_os_error();
        if matches!(err.raw_os_error(), Some(2 | 3)) {
            return Ok(None);
        }
        return Err(Error::Io {
            action: "open for verification",
            path: path.into(),
            source: err,
        });
    }
    // SAFETY: successful CreateFileW transfers exclusive ownership of handle.
    Ok(Some(unsafe { File::from_raw_handle(h) }))
}
fn anchor_existing(path: &Path) -> Result<(AnchoredPath, bool), Error> {
    drive_root(path)?;
    let mut current = PathBuf::new();
    let mut ancestors = Vec::new();
    let parent = path
        .parent()
        .ok_or_else(|| unsafe_path(path, "cannot resolve a trusted executable path"))?;
    for component in parent.components() {
        match component {
            Component::Prefix(_) => {
                current.push(component);
                continue;
            }
            Component::RootDir | Component::Normal(_) => current.push(component),
            _ => return Err(unsafe_path(path, "must be normalized")),
        }
        // Directory read-category access enforces sharing; this handle is never enumerated.
        let file = match open(
            &current,
            READ_CONTROL | FILE_READ_ATTRIBUTES | FILE_LIST_DIRECTORY,
            FILE_SHARE_READ | FILE_SHARE_WRITE,
        )? {
            Some(file) => file,
            None => return Ok((AnchoredPath { ancestors }, false)),
        };
        ancestors.push(verify(
            file,
            &current,
            ObjectKind::Directory,
            Policy::Ancestor,
        )?);
    }
    Ok((AnchoredPath { ancestors }, true))
}
pub fn anchor(path: &Path) -> Result<AnchoredPath, Error> {
    anchor_existing(path).map(|(a, _)| a)
}
pub fn inspect(path: &Path, kind: ObjectKind) -> Result<Option<CheckedObject>, Error> {
    let (_parents, complete) = anchor_existing(path)?;
    if !complete {
        return Ok(None);
    }
    // Metadata-only, including directory security. Core reopens data with identity comparison.
    open(
        path,
        READ_CONTROL | FILE_READ_ATTRIBUTES,
        FILE_SHARE_READ
            | FILE_SHARE_WRITE
            | if kind == ObjectKind::File {
                FILE_SHARE_DELETE
            } else {
                0
            },
    )?
    .map(|f| verify(f, path, kind, Policy::Managed))
    .transpose()
}
// Caller pins verified parents and compares the returned identity before data access.
pub fn verify_opened(file: File, path: &Path, kind: ObjectKind) -> Result<CheckedObject, Error> {
    verify(file, path, kind, Policy::Managed)
}
pub fn inspect_home(path: &Path) -> Result<DirStatus, Error> {
    Ok(match inspect(path, ObjectKind::Directory) {
        Ok(Some(_)) => DirStatus::Ok,
        Ok(None) => DirStatus::Missing,
        Err(Error::Unsafe { reason, .. }) => DirStatus::Unsafe(reason),
        Err(_) => DirStatus::Unsafe("access control cannot be verified".into()),
    })
}
fn create(path: &Path, kind: ObjectKind) -> Result<CheckedObject, Error> {
    let (_parents, complete) = anchor_existing(path)?;
    if !complete {
        return Err(Error::Io {
            action: "create directory",
            path: path.into(),
            source: io::Error::from(io::ErrorKind::NotFound),
        });
    }
    let user = sid_string(&user_sid(path)?);
    let flags = if kind == ObjectKind::Directory {
        "OICI"
    } else {
        ""
    };
    let sd = descriptor(
        &format!("D:P(A;{flags};FA;;;{user})(A;{flags};FA;;;SY)(A;{flags};FA;;;BA)"),
        path,
    )?;
    let sa = SECURITY_ATTRIBUTES {
        nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
        lpSecurityDescriptor: sd.0,
        bInheritHandle: 0,
    };
    let name = wide(path)?;
    if kind == ObjectKind::Directory {
        // SAFETY: descriptor stays alive through exclusive nonrecursive creation.
        if unsafe { CreateDirectoryW(name.as_ptr(), &sa) } == 0 {
            return Err(io_path(path, "create directory"));
        }
        return inspect(path, kind)?
            .ok_or_else(|| unsafe_path(path, "filesystem identity cannot be verified"));
    }
    // SAFETY: CREATE_NEW never adopts/truncates a collision; descriptor valid through call.
    let h = unsafe {
        CreateFileW(
            name.as_ptr(),
            READ_CONTROL | FILE_READ_ATTRIBUTES | FILE_GENERIC_READ | FILE_GENERIC_WRITE,
            FILE_SHARE_READ | FILE_SHARE_WRITE,
            &sa,
            CREATE_NEW,
            FILE_FLAG_OPEN_REPARSE_POINT,
            null_mut(),
        )
    };
    if h == INVALID_HANDLE_VALUE {
        return Err(io_path(path, "create file"));
    }
    // SAFETY: successful creation transfers ownership of a noninheritable handle.
    verify(
        unsafe { File::from_raw_handle(h) },
        path,
        kind,
        Policy::Managed,
    )
}
pub fn create_file(path: &Path) -> Result<CheckedObject, Error> {
    create(path, ObjectKind::File)
}
pub fn create_directory(path: &Path) -> Result<CheckedObject, Error> {
    create(path, ObjectKind::Directory)
}

pub(crate) fn resolved(file: &File, path: &Path) -> Result<PathBuf, Error> {
    let mut buf = vec![0u16; 32768];
    // SAFETY: live handle, bounded writable UTF-16 buffer.
    let n = unsafe {
        GetFinalPathNameByHandleW(file.as_raw_handle(), buf.as_mut_ptr(), buf.len() as u32, 0)
    } as usize;
    if n == 0 || n >= buf.len() {
        return Err(unsafe_path(
            path,
            "cannot resolve a trusted executable path",
        ));
    }
    let result = PathBuf::from(OsString::from_wide(&buf[..n]));
    drive_root(&result)?;
    Ok(result)
}
pub fn contains_path(path: &Path, root: &Path) -> Result<bool, Error> {
    drive_root(path)?;
    drive_root(root)?;
    let units = |component: Component<'_>| -> Vec<u16> {
        match component {
            Component::Prefix(p) => match p.kind() {
                Prefix::Disk(d) | Prefix::VerbatimDisk(d) => vec![u16::from(d), u16::from(b':')],
                _ => p.as_os_str().encode_wide().collect(),
            },
            c => c.as_os_str().encode_wide().collect(),
        }
    };
    let mut parts = path.components();
    for r in root.components() {
        let Some(p) = parts.next() else {
            return Ok(false);
        };
        if !ordinal_units(&units(p), &units(r)).map_err(|source| Error::Io {
            action: "compare native path",
            path: path.into(),
            source,
        })? {
            return Ok(false);
        }
    }
    Ok(true)
}
fn ordinal_units(a: &[u16], b: &[u16]) -> io::Result<bool> {
    use windows_sys::Win32::Globalization::CompareStringOrdinal;
    let an = i32::try_from(a.len()).map_err(|_| io::Error::other("native path is too long"))?;
    let bn = i32::try_from(b.len()).map_err(|_| io::Error::other("native path is too long"))?;
    // SAFETY: exact counted native UTF-16 buffers, checked i32 lengths, no normalization/loss.
    match unsafe { CompareStringOrdinal(a.as_ptr(), an, b.as_ptr(), bn, 1) } {
        1 | 3 => Ok(false),
        2 => Ok(true),
        _ => Err(io::Error::last_os_error()),
    }
}
// Windows extension matching is ordinal case-insensitive; exact UTF-16 avoids lossy conversion.
fn ordinal_equal(a: &std::ffi::OsStr, b: &std::ffi::OsStr) -> io::Result<bool> {
    ordinal_units(
        &a.encode_wide().collect::<Vec<_>>(),
        &b.encode_wide().collect::<Vec<_>>(),
    )
}

// Capture the module path's file at startup and keep it pinned for provider rejection.
static STARTUP_IMAGE: std::sync::OnceLock<Result<CheckedObject, Error>> =
    std::sync::OnceLock::new();

pub(crate) fn pin_startup_image() {
    let _ = STARTUP_IMAGE.get_or_init(|| {
        let path = std::env::current_exe().map_err(|_| Error::NamespaceUnverified)?;
        let file = open(
            &path,
            FILE_READ_ATTRIBUTES | FILE_READ_DATA,
            FILE_SHARE_READ | FILE_SHARE_WRITE,
        )?
        .ok_or(Error::NamespaceUnverified)?;
        let mut id: FILE_ID_INFO = unsafe { zeroed() };
        // SAFETY: live file and writable FILE_ID_INFO output.
        if unsafe {
            GetFileInformationByHandleEx(
                file.as_raw_handle(),
                FileIdInfo,
                (&mut id as *mut FILE_ID_INFO).cast(),
                size_of::<FILE_ID_INFO>() as u32,
            )
        } == 0
        {
            return Err(Error::NamespaceUnverified);
        }
        Ok(CheckedObject {
            file,
            identity: FileIdentity::Windows {
                volume: id.VolumeSerialNumber,
                id: id.FileId.Identifier,
            },
        })
    });
}

pub(crate) fn running_identity(_path: &Path) -> Result<FileIdentity, Error> {
    pin_startup_image();
    match STARTUP_IMAGE.get() {
        Some(Ok(object)) => Ok(object.identity.clone()),
        _ => Err(Error::NamespaceUnverified),
    }
}

pub(crate) fn alias_open_at(
    _parent: &CheckedObject,
    path: &Path,
    kind: ObjectKind,
    create: bool,
) -> Result<Option<CheckedObject>, Error> {
    // The retained ancestors deny delete sharing, including the checked parent.
    if create {
        return create_file(path).map(Some).map_err(|error| match error {
            Error::Io { source, .. } if source.kind() == io::ErrorKind::AlreadyExists => {
                Error::Conflict
            }
            error => error,
        });
    }
    if kind == ObjectKind::Directory {
        return inspect(path, kind);
    }
    let Some(file) = open(
        path,
        READ_CONTROL | FILE_READ_ATTRIBUTES | FILE_READ_DATA,
        FILE_SHARE_READ | FILE_SHARE_WRITE,
    )?
    else {
        return Ok(None);
    };
    verify(file, path, kind, Policy::Managed).map(Some)
}

pub(crate) fn alias_unlink_at(
    _bin: &CheckedObject,
    path: &Path,
    expected: &FileIdentity,
) -> Result<(), Error> {
    remove_skill_leaf(path, expected, ObjectKind::File)
}

pub(crate) fn alias_publish_at(_bin: &CheckedObject, from: &Path, to: &Path) -> Result<(), Error> {
    let from = wide(from)?;
    let to = wide(to)?;
    // SAFETY: both paths are NUL-terminated and their common parent stays pinned.
    if unsafe { MoveFileExW(from.as_ptr(), to.as_ptr(), MOVEFILE_WRITE_THROUGH) } == 0 {
        return Err(
            if io::Error::last_os_error().kind() == io::ErrorKind::AlreadyExists {
                Error::Conflict
            } else {
                Error::AliasInvalid
            },
        );
    }
    Ok(())
}
pub fn executable(path: &Path, root: &Path) -> Result<(PathBuf, FileIdentity), Error> {
    let (target, checked) = executable_checked(path, root)?;
    Ok((target, checked.identity))
}

fn executable_checked(path: &Path, root: &Path) -> Result<(PathBuf, CheckedObject), Error> {
    use std::io::Read;
    let (parents, complete) = anchor_existing(path)?;
    if !complete {
        return Err(unsafe_path(path, "does not exist"));
    }
    let file = open(
        path,
        READ_CONTROL | FILE_READ_ATTRIBUTES | FILE_READ_DATA,
        FILE_SHARE_READ | FILE_SHARE_WRITE,
    )?
    .ok_or_else(|| unsafe_path(path, "does not exist"))?;
    let mut checked = verify(file, path, ObjectKind::File, Policy::Executable)?;
    let target = resolved(&checked.file, path)?;
    let (resolved_parents, complete) = anchor_existing(&target)?;
    if !complete {
        return Err(unsafe_path(
            path,
            "cannot resolve a trusted executable path",
        ));
    }
    if root.components().any(|c| c == Component::ParentDir) {
        return Err(unsafe_path(root, "must be normalized"));
    }
    wide(root)?;
    let (root_parents, complete) = anchor_existing(root)?;
    if root_parents.ancestors.is_empty() {
        return Err(unsafe_path(root, "filesystem identity cannot be verified"));
    }
    // A missing component below a verified directory proves absence at lookup.
    if complete
        && let Some(file) = open(
            root,
            READ_CONTROL | FILE_READ_ATTRIBUTES,
            FILE_SHARE_READ | FILE_SHARE_WRITE,
        )?
    {
        let managed = verify(file, root, ObjectKind::Directory, Policy::Managed)?;
        if parents
            .ancestors
            .iter()
            .chain(&resolved_parents.ancestors)
            .any(|ancestor| ancestor.identity == managed.identity)
        {
            return Err(unsafe_path(path, "is inside the Larp CC data directory"));
        }
    }
    for p in [path, target.as_path()] {
        if !p
            .extension()
            .is_some_and(|x| ordinal_equal(x, std::ffi::OsStr::new("exe")).unwrap_or(false))
        {
            return Err(unsafe_path(path, "must end in .exe"));
        }
    }
    let mut magic = [0; 4];
    let n = checked.file.read(&mut magic).map_err(|source| Error::Io {
        action: "read executable header",
        path: path.into(),
        source,
    })?;
    if n < 2 || magic[..2] != *b"MZ" {
        return Err(unsafe_path(path, "is not a supported native executable"));
    }
    if checked.identity == running_identity(path)? {
        return Err(unsafe_path(path, "is Larp CC itself"));
    }
    Ok((target, checked))
}

// Ancestor pins protect the validation walk and drop before this File is returned.
// The returned file denies delete sharing; path-based dispatch still has a final reopen race.
pub(crate) fn open_artifact_checked(
    path: &Path,
    root: &Path,
) -> Result<(File, FileIdentity), Error> {
    use std::io::{Seek, SeekFrom};
    let (_, mut checked) = executable_checked(path, root)?;
    single_link_info(&checked.file, path)?;
    checked
        .file
        .seek(SeekFrom::Start(0))
        .map_err(|source| Error::Io {
            action: "rewind executable",
            path: path.into(),
            source,
        })?;
    Ok((checked.file, checked.identity))
}

fn single_link_info(file: &File, path: &Path) -> Result<FILE_STANDARD_INFO, Error> {
    // SAFETY: plain output structure, initialized before use by the successful query.
    let mut info: FILE_STANDARD_INFO = unsafe { zeroed() };
    // SAFETY: live handle and exact writable output size; metadata query only.
    if unsafe {
        GetFileInformationByHandleEx(
            file.as_raw_handle(),
            FileStandardInfo,
            (&mut info as *mut FILE_STANDARD_INFO).cast(),
            size_of::<FILE_STANDARD_INFO>() as u32,
        )
    } == 0
    {
        return Err(io_path(path, "inspect opened object"));
    }
    if info.NumberOfLinks != 1 || info.DeletePending {
        return Err(unsafe_path(path, "filesystem identity cannot be verified"));
    }
    Ok(info)
}

// Existing locks are verify-only: OPEN_EXISTING, no delete sharing, no contents IO.
// Core must retain the actual directory anchors throughout the guard lifetime.
pub(crate) fn open_auth_lock_checked(path: &Path) -> Result<CheckedObject, Error> {
    let (_parents, complete) = anchor_existing(path)?;
    if !complete {
        return Err(unsafe_path(path, "does not exist"));
    }
    let file = open(
        path,
        READ_CONTROL | FILE_READ_ATTRIBUTES | FILE_GENERIC_READ | FILE_GENERIC_WRITE,
        FILE_SHARE_READ | FILE_SHARE_WRITE,
    )?
    .ok_or_else(|| unsafe_path(path, "does not exist"))?;
    let checked = verify(file, path, ObjectKind::File, Policy::Managed)?;
    if single_link_info(&checked.file, path)?.EndOfFile != 0 {
        // Nonempty coordination files are invalid; retain the frozen safety diagnostic.
        return Err(unsafe_path(path, "filesystem identity cannot be verified"));
    }
    Ok(checked)
}

#[cfg(test)]
use super::fixture_private;

pub(crate) fn single_link(file: &File) -> Result<(), Error> {
    single_link_info(file, Path::new("skills")).map(|_| ())
}
// Exclusion metadata only: no ACL policy, content reads, or reparse traversal.
pub(crate) fn skill_directory_identity(path: &Path) -> Result<CheckedObject, Error> {
    drive_root(path)?;
    let file = open(
        path,
        FILE_READ_ATTRIBUTES,
        FILE_SHARE_READ | FILE_SHARE_WRITE,
    )?
    .ok_or_else(|| unsafe_path(path, "is missing"))?;
    // SAFETY: initialized, plain output structures with the exact query sizes.
    let (mut tag, mut id): (FILE_ATTRIBUTE_TAG_INFO, FILE_ID_INFO) =
        unsafe { (zeroed(), zeroed()) };
    // SAFETY: live metadata handle and exact writable output buffers.
    if unsafe {
        GetFileInformationByHandleEx(
            file.as_raw_handle(),
            FileAttributeTagInfo,
            (&mut tag as *mut FILE_ATTRIBUTE_TAG_INFO).cast(),
            size_of::<FILE_ATTRIBUTE_TAG_INFO>() as u32,
        )
    } == 0
        || unsafe {
            GetFileInformationByHandleEx(
                file.as_raw_handle(),
                FileIdInfo,
                (&mut id as *mut FILE_ID_INFO).cast(),
                size_of::<FILE_ID_INFO>() as u32,
            )
        } == 0
    {
        return Err(io_path(path, "inspect directory identity"));
    }
    if tag.FileAttributes & FILE_ATTRIBUTE_DIRECTORY == 0
        || tag.FileAttributes & FILE_ATTRIBUTE_REPARSE_POINT != 0
    {
        return Err(unsafe_path(path, "is not a plain directory"));
    }
    Ok(CheckedObject {
        file,
        identity: FileIdentity::Windows {
            volume: id.VolumeSerialNumber,
            id: id.FileId.Identifier,
        },
    })
}

/// Reuse the executable trusted-read ACL policy without executable qualification.
pub(crate) fn read_skill_object(
    path: &Path,
    kind: ObjectKind,
    source: bool,
) -> Result<CheckedObject, Error> {
    let (_parents, complete) = anchor_existing(path)?;
    if !complete {
        return Err(unsafe_path(path, "is missing"));
    }
    let file = open(
        path,
        READ_CONTROL | FILE_READ_ATTRIBUTES | FILE_READ_DATA,
        FILE_SHARE_READ | FILE_SHARE_WRITE,
    )?
    .ok_or_else(|| unsafe_path(path, "is missing"))?;
    verify(
        file,
        path,
        kind,
        if source {
            Policy::Executable
        } else {
            Policy::Managed
        },
    )
}

/// Parents remain pinned without delete sharing through the delete-by-handle call.
pub(crate) fn remove_skill_leaf(
    path: &Path,
    expected: &FileIdentity,
    kind: ObjectKind,
) -> Result<(), Error> {
    let (_parents, complete) = anchor_existing(path)?;
    if !complete {
        return Err(unsafe_path(path, "is missing"));
    }
    let file = open(
        path,
        READ_CONTROL | FILE_READ_ATTRIBUTES | DELETE,
        FILE_SHARE_READ | FILE_SHARE_WRITE,
    )?
    .ok_or_else(|| unsafe_path(path, "is missing"))?;
    let checked = verify(file, path, kind, Policy::Managed)?;
    if &checked.identity != expected {
        return Err(unsafe_path(path, "filesystem identity changed"));
    }
    if kind == ObjectKind::File {
        single_link(&checked.file)?;
    }
    let info = FILE_DISPOSITION_INFO { DeleteFile: true };
    // SAFETY: live checked handle, exact initialized input structure and size.
    if unsafe {
        SetFileInformationByHandle(
            checked.file.as_raw_handle(),
            FileDispositionInfo,
            (&info as *const FILE_DISPOSITION_INFO).cast(),
            size_of::<FILE_DISPOSITION_INFO>() as u32,
        )
    } == 0
    {
        return Err(io_path(path, "remove owned skill object"));
    }
    Ok(())
}

pub(crate) fn append_skill_file(
    path: &Path,
    expected: &FileIdentity,
    bytes: &[u8],
) -> Result<(), Error> {
    use std::io::{Seek, SeekFrom, Write};
    let (_parents, complete) = anchor_existing(path)?;
    if !complete {
        return Err(unsafe_path(path, "is missing"));
    }
    let file = open(
        path,
        READ_CONTROL | FILE_READ_ATTRIBUTES | FILE_WRITE_DATA,
        FILE_SHARE_READ,
    )?
    .ok_or_else(|| unsafe_path(path, "is missing"))?;
    let mut checked = verify(file, path, ObjectKind::File, Policy::Managed)?;
    if &checked.identity != expected {
        return Err(unsafe_path(path, "filesystem identity changed"));
    }
    single_link(&checked.file)?;
    checked
        .file
        .seek(SeekFrom::End(0))
        .and_then(|_| checked.file.write_all(bytes))
        .and_then(|_| checked.file.sync_all())
        .map_err(|source| Error::Io {
            action: "write skill file",
            path: path.into(),
            source,
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};

    fn assert_noninheriting(file: &File) {
        let mut flags = 0;
        // SAFETY: live checked handle and valid flags output.
        assert_ne!(
            unsafe { GetHandleInformation(file.as_raw_handle(), &mut flags) },
            0
        );
        assert_eq!(flags & HANDLE_FLAG_INHERIT, 0);
    }
    #[test]
    fn stage3_artifact_returns_readable_rewound_handle_and_checked_identity() {
        use sha2::{Digest, Sha256};
        let temp = fixture();
        let path = temp.path().join("fake.exe");
        let bytes = b"MZxxcontrolled fake artifact; never executed";
        fixture_private::create_file(&path, bytes).unwrap();
        let expected = inspect(&path, ObjectKind::File).unwrap().unwrap().identity;
        let (mut file, id) = open_artifact_checked(&path, &temp.path().join("managed")).unwrap();
        assert_eq!(id, expected);
        assert_noninheriting(&file);
        assert_eq!(
            verify_opened(file.try_clone().unwrap(), &path, ObjectKind::File)
                .unwrap()
                .identity,
            id
        );
        let mut hash = Sha256::new();
        io::copy(&mut file, &mut hash).unwrap();
        assert_eq!(hash.finalize(), Sha256::digest(bytes));
        assert!(std::fs::rename(&path, temp.path().join("moved.exe")).is_err());
        assert!(open_artifact_checked(&path, temp.path()).is_err());
        drop(file);
        let alias = temp.path().join("alias.exe");
        std::fs::hard_link(&path, &alias).unwrap();
        assert!(open_artifact_checked(&path, &temp.path().join("managed")).is_err());
        assert_eq!(std::fs::read(&path).unwrap(), bytes);
    }
    #[test]
    fn stage3_auth_lock_reopen_identity_noninheritance_and_lock_lifetime() {
        let temp = fixture();
        let dir = temp.path().join("auth-locks");
        drop(create_directory(&dir).unwrap());
        let path = dir.join("1.lock");
        let expected = create_file(&path).unwrap().identity;
        let pins = anchor(&path).unwrap();
        let first = open_auth_lock_checked(&path).unwrap();
        assert_eq!(first.identity, expected);
        assert_noninheriting(&first.file);
        first.file.try_lock().unwrap();
        let second = open_auth_lock_checked(&path).unwrap();
        assert_eq!(second.identity, expected);
        assert!(matches!(
            second.file.try_lock(),
            Err(std::fs::TryLockError::WouldBlock)
        ));
        assert!(std::fs::rename(&dir, temp.path().join("moved")).is_err());
        assert!(std::fs::remove_file(&path).is_err());
        drop(first);
        second.file.try_lock().unwrap();
        drop(second);
        assert_eq!(open_auth_lock_checked(&path).unwrap().identity, expected);
        assert_eq!(std::fs::metadata(&path).unwrap().len(), 0);
        drop(pins);
        std::fs::rename(&dir, temp.path().join("moved")).unwrap();
    }
    #[test]
    fn stage3_auth_lock_rejects_contents_hardlink_kind_missing_and_reparse_without_repair() {
        let temp = fixture();
        let path = temp.path().join("nonempty.lock");
        let bytes = b"invented lock contents must remain unchanged";
        fixture_private::create_file(&path, bytes).unwrap();
        let before = snapshot_named_security(&path);
        assert!(open_auth_lock_checked(&path).is_err());
        assert_eq!(std::fs::read(&path).unwrap(), bytes);
        assert_eq!(snapshot_named_security(&path), before);
        let empty = temp.path().join("empty.lock");
        drop(create_file(&empty).unwrap());
        let alias = temp.path().join("alias.lock");
        std::fs::hard_link(&empty, &alias).unwrap();
        assert!(open_auth_lock_checked(&empty).is_err());
        assert!(open_auth_lock_checked(&alias).is_err());
        assert!(open_auth_lock_checked(temp.path()).is_err());
        let missing = temp.path().join("missing.lock");
        assert!(open_auth_lock_checked(&missing).is_err());
        assert!(!missing.exists());
        let link = temp.path().join("link.lock");
        std::os::windows::fs::symlink_file(&empty, &link)
            .expect("native reparse fixture required; no skipped acceptance");
        assert!(open_auth_lock_checked(&link).is_err());
        let dir_link = temp.path().join("directory-link");
        let target = temp.path().join("target");
        drop(create_directory(&target).unwrap());
        drop(create_file(&target.join("1.lock")).unwrap());
        std::os::windows::fs::symlink_dir(&target, &dir_link)
            .expect("native directory reparse fixture required; no skipped acceptance");
        assert!(open_auth_lock_checked(&dir_link.join("1.lock")).is_err());
    }
    #[test]
    fn stage3_helpers_refuse_unsafe_ancestry_and_preserve_acl() {
        let temp = fixture();
        let user = sid_string(&user_sid(temp.path()).unwrap());
        let hostile = temp.path().join("hostile");
        directory_with(&hostile, &format!("D:P(A;;FA;;;{user})(A;;WD;;;WD)"));
        fixture_private::create_file(&hostile.join("fake.exe"), b"MZxx").unwrap();
        fixture_private::create_file(&hostile.join("1.lock"), b"").unwrap();
        let before = snapshot_named_security(&hostile);
        assert!(
            open_artifact_checked(&hostile.join("fake.exe"), &temp.path().join("managed")).is_err()
        );
        assert!(open_auth_lock_checked(&hostile.join("1.lock")).is_err());
        assert_eq!(snapshot_named_security(&hostile), before);
    }
    #[test]
    fn stage3_helpers_reject_private_read_denial_and_foreign_acl_without_repair() {
        let temp = fixture();
        let user = sid_string(&user_sid(temp.path()).unwrap());
        for (name, sddl) in [
            (
                "denied.exe",
                format!("D:P(D;;{FILE_READ_DATA:#x};;;{user})(A;;FA;;;{user})"),
            ),
            ("foreign.exe", format!("D:P(A;;FA;;;{user})(A;;FW;;;WD)")),
        ] {
            let path = temp.path().join(name);
            let sd = descriptor(&sddl, &path).unwrap();
            let sa = SECURITY_ATTRIBUTES {
                nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
                lpSecurityDescriptor: sd.0,
                bInheritHandle: 0,
            };
            let native_name = wide(&path).unwrap();
            // SAFETY: new synthetic file only; descriptor valid through exclusive creation.
            let handle = unsafe {
                CreateFileW(
                    native_name.as_ptr(),
                    FILE_WRITE_DATA,
                    FILE_SHARE_READ | FILE_SHARE_WRITE,
                    &sa,
                    CREATE_NEW,
                    FILE_FLAG_OPEN_REPARSE_POINT,
                    null_mut(),
                )
            };
            assert_ne!(handle, INVALID_HANDLE_VALUE);
            // SAFETY: successful creation transferred ownership of this new handle.
            let mut file = unsafe { File::from_raw_handle(handle) };
            file.write_all(b"MZxx").unwrap();
            drop(file);
            let before = snapshot_named_security(&path);
            if name == "denied.exe" {
                // Metadata remains verifiable while this token cannot read file data.
                assert!(inspect(&path, ObjectKind::File).unwrap().is_some());
                // Prove the tested token really cannot read, even on an elevated runner.
                assert!(open(&path, FILE_READ_DATA, FILE_SHARE_READ | FILE_SHARE_WRITE).is_err());
            }
            assert!(open_artifact_checked(&path, &temp.path().join("managed")).is_err());
            assert!(open_auth_lock_checked(&path).is_err());
            assert_eq!(snapshot_named_security(&path), before);
        }
    }
    #[test]
    fn stage3_artifact_rejects_wrong_format_kind_extension_and_reparse() {
        let temp = fixture();
        let root = temp.path().join("managed");
        for (name, bytes) in [
            ("empty.exe", &b""[..]),
            ("text.exe", &b"#!fake"[..]),
            ("fake.cmd", &b"MZxx"[..]),
        ] {
            let path = temp.path().join(name);
            fixture_private::create_file(&path, bytes).unwrap();
            assert!(open_artifact_checked(&path, &root).is_err());
            assert_eq!(std::fs::read(&path).unwrap(), bytes);
        }
        let directory = temp.path().join("directory.exe");
        drop(create_directory(&directory).unwrap());
        assert!(open_artifact_checked(&directory, &root).is_err());
        let target = temp.path().join("target.exe");
        fixture_private::create_file(&target, b"MZxx").unwrap();
        let alias = temp.path().join("link.exe");
        std::os::windows::fs::symlink_file(&target, &alias)
            .expect("native reparse fixture required; no skipped acceptance");
        assert!(open_artifact_checked(&alias, &root).is_err());
    }
    fn acl(aces: &[(u8, u8, u32, &str)]) -> Vec<u8> {
        let path = Path::new(r"C:\synthetic");
        let entries: String = aces
            .iter()
            .map(|(kind, flags, mask, sid)| {
                let kind = if *kind == 0 { "A" } else { "D" };
                let flags = if *flags == 8 { "IO" } else { "" };
                format!("({kind};{flags};{mask:#x};;;{sid})")
            })
            .collect();
        let sd = descriptor(&format!("D:P{entries}"), path).unwrap();
        let (mut present, mut defaulted) = (0, 0);
        let mut ptr = null_mut();
        // SAFETY: descriptor from SDDL API is live, output pointers valid.
        assert_ne!(
            unsafe { GetSecurityDescriptorDacl(sd.0, &mut present, &mut ptr, &mut defaulted) },
            0
        );
        // SAFETY: valid ACL returned by API; copy before descriptor is freed.
        unsafe { std::slice::from_raw_parts(ptr.cast::<u8>(), (*ptr).AclSize as usize).to_vec() }
    }
    #[test]
    fn w01_w08_acl_policy_distinguishes_managed_files_and_existing_ancestors() {
        let user = user_sid(Path::new(r"C:\synthetic")).unwrap();
        for mask in [
            FILE_ADD_FILE,
            FILE_ADD_SUBDIRECTORY,
            FILE_LIST_DIRECTORY,
            READ_CONTROL,
            SYNCHRONIZE,
            0x80000000,
            0x20000000,
        ] {
            let a = acl(&[(0, 0, mask, "WD")]);
            assert_eq!(check_acl(&a, &user, Policy::Ancestor), Ok(()));
            assert!(check_acl(&a, &user, Policy::Managed).is_err());
        }
        for mask in [
            FILE_DELETE_CHILD,
            FILE_WRITE_EA,
            FILE_WRITE_ATTRIBUTES,
            DELETE,
            WRITE_DAC,
            WRITE_OWNER,
            0x40000000,
            0x10000000,
        ] {
            let effective = acl(&[(0, 0, mask, "WD")]);
            assert_eq!(
                check_acl(&effective, &user, Policy::Ancestor),
                Err("has a foreign-writable ancestor")
            );
            let inherit_only = acl(&[(0, 8, mask, "WD")]);
            assert_eq!(check_acl(&inherit_only, &user, Policy::Ancestor), Ok(()));
            assert!(check_acl(&inherit_only, &user, Policy::Managed).is_err());
        }
        for sid in ["WD", "BU", "AU", "CO", "S-1-5-21-1-2-3-1001"] {
            assert!(check_acl(&acl(&[(0, 0, READ_CONTROL, sid)]), &user, Policy::Managed).is_err());
        }
        assert!(
            check_acl(
                &acl(&[(1, 0, FILE_ALL_ACCESS, "WD"), (0, 0, WRITE_DAC, "WD")]),
                &user,
                Policy::Ancestor
            )
            .is_err()
        );
        for mask in [
            FILE_WRITE_DATA,
            FILE_APPEND_DATA,
            FILE_WRITE_EA,
            FILE_WRITE_ATTRIBUTES,
            DELETE,
            WRITE_DAC,
            WRITE_OWNER,
            0x40000000,
            0x10000000,
        ] {
            assert!(check_acl(&acl(&[(0, 0, mask, "WD")]), &user, Policy::Executable).is_err());
        }
    }
    #[test]
    fn w01_local_volume_acl_capability_refuses_remote_unknown_and_unsupported() {
        for drive_type in 0..=6 {
            assert!(!local_acl_volume(drive_type, 0));
            assert_eq!(
                local_acl_volume(drive_type, FILE_PERSISTENT_ACLS),
                matches!(drive_type, 2 | 3 | 5 | 6)
            );
        }
    }
    #[test]
    fn w01_unknown_truncated_and_empty_acls_fail_closed() {
        let user = user_sid(Path::new(r"C:\synthetic")).unwrap();
        let good = acl(&[(0, 0, FILE_ALL_ACCESS, "SY")]);
        for end in 0..good.len() {
            assert!(check_acl(&good[..end], &user, Policy::Managed).is_err());
        }
        for kind in 2..=u8::MAX {
            let mut a = good.clone();
            a[8] = kind;
            assert!(check_acl(&a, &user, Policy::Managed).is_err());
        }
        for flags in [0x20, 0x40, 0x80] {
            let mut a = good.clone();
            a[9] = flags;
            assert!(check_acl(&a, &user, Policy::Managed).is_err());
        }
        assert!(check_acl(&acl(&[(0, 0, 0x02000000, "SY")]), &user, Policy::Managed).is_err());
        assert_eq!(
            check_acl(&[2, 0, 8, 0, 0, 0, 0, 0], &user, Policy::Managed),
            Err("has an empty access control list")
        );
    }
    fn fixture() -> fixture_private::PrivateTempDir {
        let parent = std::env::var_os("LARPCC_TEST_PARENT")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from(env!("CARGO_MANIFEST_DIR")));
        fixture_private::tempdir(&parent).unwrap()
    }
    // Fixtures receive descriptors only at creation; no ACL writes, even in tests.
    fn directory_with(path: &Path, sddl: &str) {
        let sd = descriptor(sddl, path).unwrap();
        if sddl == "D:NO_ACCESS_CONTROL" {
            // SAFETY: modify only the new in-memory descriptor before object creation.
            assert_ne!(
                unsafe { SetSecurityDescriptorControl(sd.0, SE_DACL_PROTECTED, SE_DACL_PROTECTED) },
                0
            );
        }
        let sa = SECURITY_ATTRIBUTES {
            nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: sd.0,
            bInheritHandle: 0,
        };
        let name = wide(path).unwrap();
        // SAFETY: live descriptor, terminated path, nonrecursive new directory.
        assert_ne!(
            unsafe { CreateDirectoryW(name.as_ptr(), &sa) },
            0,
            "{}",
            io::Error::last_os_error()
        );
    }
    #[test]
    fn w01_actual_token_elevation_is_recorded() {
        let mut raw = null_mut();
        // SAFETY: current process query and valid output pointer.
        assert_ne!(
            unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut raw) },
            0
        );
        // SAFETY: API transferred token ownership.
        let token = unsafe { OwnedHandle::from_raw_handle(raw) };
        let mut elevation = TOKEN_ELEVATION { TokenIsElevated: 0 };
        let mut len = 0;
        // SAFETY: live token and sized output buffer.
        assert_ne!(
            unsafe {
                GetTokenInformation(
                    token.as_raw_handle(),
                    TokenElevation,
                    (&mut elevation as *mut TOKEN_ELEVATION).cast(),
                    size_of::<TOKEN_ELEVATION>() as u32,
                    &mut len,
                )
            },
            0
        );
        eprintln!(
            "W01 actual TokenIsElevated={}; non-elevated acceptance requires false",
            elevation.TokenIsElevated != 0
        );
    }
    #[test]
    fn w02_new_objects_private_collision_safe_and_handles_noninheritable() {
        let temp = fixture();
        let root = temp.path().join("private");
        let object = create_directory(&root).unwrap();
        let mut flags = 0;
        // SAFETY: live handle and valid output.
        assert_ne!(
            unsafe { GetHandleInformation(object.file.as_raw_handle(), &mut flags) },
            0
        );
        assert_eq!(flags & HANDLE_FLAG_INHERIT, 0);
        drop(object);
        fixture_private::create_file(&root.join("helper-sentinel"), b"synthetic private").unwrap();
        let path = root.join("metadata");
        let mut file = create_file(&path).unwrap();
        file.file.write_all(b"synthetic unchanged").unwrap();
        let identity = file.identity.clone();
        drop(file);
        assert!(create_file(&path).is_err());
        assert!(create_directory(&root).is_err());
        let inspected = inspect(&path, ObjectKind::File).unwrap().unwrap();
        assert_eq!(identity, inspected.identity);
        assert!(
            inspected
                .file
                .try_clone()
                .unwrap()
                .read(&mut [0; 1])
                .is_err(),
            "inspection must not require data-read access"
        );
        assert_eq!(std::fs::read(&path).unwrap(), b"synthetic unchanged");
    }
    #[test]
    fn w01_w03_existing_security_refuses_without_changing_contents_or_acl() {
        let temp = fixture();
        let user = sid_string(&user_sid(temp.path()).unwrap());
        let mut specimens = Vec::new();
        for (i, sddl) in [
            format!("D:AI(A;;FA;;;{user})"),
            format!("D:P(A;;FA;;;{user})(A;;FR;;;WD)"),
            "D:P".into(),
            "D:NO_ACCESS_CONTROL".into(),
        ]
        .iter()
        .enumerate()
        {
            let path = temp.path().join(format!("unsafe-{i}"));
            if i == 0 {
                // No explicit descriptor: obtain the native unprotected inherited ACL fixture.
                std::fs::create_dir(&path).unwrap();
            } else {
                directory_with(&path, sddl);
            }
            let before = snapshot_named_security(&path);
            assert!(
                inspect(&path, ObjectKind::Directory).is_err(),
                "fixture class {i}"
            );
            assert_eq!(snapshot_named_security(&path), before);
            if i >= 2 {
                let (mut present, mut defaulted) = (0, 0);
                let mut dacl = null_mut();
                // SAFETY: complete copied native descriptor and valid output pointers.
                assert_ne!(
                    unsafe {
                        GetSecurityDescriptorDacl(
                            before.as_ptr().cast_mut().cast(),
                            &mut present,
                            &mut dacl,
                            &mut defaulted,
                        )
                    },
                    0
                );
                assert_ne!(present, 0);
                if i == 2 {
                    assert!(!dacl.is_null());
                    // SAFETY: nonnull ACL within the live complete descriptor.
                    assert_eq!(unsafe { (*dacl).AceCount }, 0);
                } else {
                    assert!(dacl.is_null(), "NULL-DACL specimen must have a NULL DACL");
                }
            }
            specimens.push((i, path));
        }
        // Finish every refusal and descriptor assertion, including NULL DACL, before cleanup.
        for (i, path) in specimens {
            let name = wide(&path).unwrap();
            // SAFETY: remove this known empty synthetic directory through its trusted parent.
            if unsafe { RemoveDirectoryW(name.as_ptr()) } == 0 {
                let error = io::Error::last_os_error();
                // shortcut: retain only this empty-DACL specimen on ephemeral hosted CI;
                // cleanup remains unqualified until native deletion is independently supported.
                if i == 2
                    && error.raw_os_error() == Some(ERROR_ACCESS_DENIED as i32)
                    && std::env::var("GITHUB_ACTIONS").as_deref() == Ok("true")
                    && std::env::var("RUNNER_ENVIRONMENT").as_deref() == Ok("github-hosted")
                    && std::env::var("RUNNER_OS").as_deref() == Ok("Windows")
                {
                    eprintln!("empty-DACL specimen cleanup unsupported");
                } else {
                    panic!("fixture cleanup class {i}: {error}");
                }
            }
        }
    }
    fn snapshot_named_security(path: &Path) -> Vec<u8> {
        let name = wide(path).unwrap();
        let mut raw = null_mut();
        // SAFETY: known newly-created synthetic path; security query only, no content or ACL writes.
        assert_eq!(
            unsafe {
                GetNamedSecurityInfoW(
                    name.as_ptr(),
                    SE_FILE_OBJECT,
                    OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION,
                    null_mut(),
                    null_mut(),
                    null_mut(),
                    null_mut(),
                    &mut raw,
                )
            },
            0
        );
        let sd = Local(raw);
        // SAFETY: API returned a complete descriptor allocation; copy before owner drops.
        unsafe {
            std::slice::from_raw_parts(
                sd.0.cast::<u8>(),
                GetSecurityDescriptorLength(sd.0) as usize,
            )
            .to_vec()
        }
    }
    #[cfg(feature = "synthetic-launch")]
    fn snapshot_security(file: &File) -> Vec<u8> {
        let mut raw = null_mut();
        // SAFETY: live handle, valid outputs, copy before Local owner drops.
        assert_eq!(
            unsafe {
                GetSecurityInfo(
                    file.as_raw_handle(),
                    SE_FILE_OBJECT,
                    OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION,
                    null_mut(),
                    null_mut(),
                    null_mut(),
                    null_mut(),
                    &mut raw,
                )
            },
            0
        );
        let sd = Local(raw);
        // SAFETY: successful API returns complete descriptor allocation.
        unsafe {
            std::slice::from_raw_parts(
                sd.0.cast::<u8>(),
                GetSecurityDescriptorLength(sd.0) as usize,
            )
            .to_vec()
        }
    }
    #[test]
    fn w07_parent_pins_block_rename_but_metadata_inspection_allows_replace() {
        let temp = fixture();
        let root = temp.path().join("private");
        drop(create_directory(&root).unwrap());
        let path = root.join("registry.json");
        drop(create_file(&path).unwrap());
        let pins = anchor(&path).unwrap();
        assert!(std::fs::rename(&root, temp.path().join("moved")).is_err());
        let old = inspect(&path, ObjectKind::File).unwrap().unwrap();
        let next = root.join("next");
        drop(create_file(&next).unwrap());
        std::fs::rename(next, &path).unwrap();
        assert_ne!(
            old.identity,
            inspect(&path, ObjectKind::File).unwrap().unwrap().identity
        );
        drop((pins, old));
        std::fs::rename(&root, temp.path().join("moved")).unwrap();
    }
    #[test]
    fn w08_native_sibling_only_ancestor_and_effective_next_component() {
        let temp = fixture();
        let user = sid_string(&user_sid(temp.path()).unwrap());
        let parent = temp.path().join("siblings");
        directory_with(
            &parent,
            &format!("D:P(A;;FA;;;{user})(A;;0x6;;;WD)(A;OICIIO;0x40000;;;WD)"),
        );
        let safe = parent.join("selected");
        directory_with(&safe, &format!("D:P(A;;FA;;;{user})"));
        assert!(anchor(&safe.join("leaf")).is_ok());
        drop(create_file(&safe.join("new")).unwrap());
        let executable_path = safe.join("native.exe");
        let mut native = create_file(&executable_path).unwrap();
        native.file.write_all(b"MZxx").unwrap();
        drop(native);
        assert!(executable(&executable_path, &safe.join("data")).is_ok());
        let hostile = parent.join("hostile");
        directory_with(&hostile, &format!("D:P(A;;FA;;;{user})(A;;WD;;;WD)"));
        assert!(anchor(&hostile.join("leaf")).is_err());
        assert!(create_directory(&hostile).is_err());
        assert!(inspect(&hostile, ObjectKind::Directory).is_err());
    }
    #[cfg(feature = "synthetic-launch")]
    #[test]
    fn w01_w03_managed_set_refuses_before_launch_and_preserves_synthetic_contents() {
        use crate::registry::{ProfileName, Provider, Registry};
        for class in [
            "root",
            "profiles",
            "registry.json",
            "registry.lock",
            "registry.json.tmp",
            "selected",
            "other",
        ] {
            let temp = fixture();
            let root = temp.path().join("managed");
            let registry = Registry::at(root.clone()).unwrap();
            let selected = ProfileName::parse("selected").unwrap();
            let other = ProfileName::parse("other").unwrap();
            let a = registry.add(selected.clone(), Provider::Claude).unwrap();
            let b = registry.add(other, Provider::Codex).unwrap();
            let sentinel = b.state_dir.join("synthetic-sentinel");
            std::fs::write(&sentinel, b"invented provider contents; never consumed").unwrap();
            let (path, directory) = match class {
                "root" => (root.clone(), true),
                "profiles" => (root.join("profiles"), true),
                "selected" => (a.state_dir, true),
                "other" => (b.state_dir, true),
                name => (root.join(name), false),
            };
            let saved = temp.path().join("saved");
            let existed = path.exists();
            if existed {
                std::fs::rename(&path, &saved).unwrap();
            }
            let user = sid_string(&user_sid(&path).unwrap());
            let sddl = format!("D:P(A;;FA;;;{user})(A;;FR;;;WD)");
            if directory {
                directory_with(&path, &sddl);
            } else {
                let sd = descriptor(&sddl, &path).unwrap();
                let sa = SECURITY_ATTRIBUTES {
                    nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
                    lpSecurityDescriptor: sd.0,
                    bInheritHandle: 0,
                };
                let name = wide(&path).unwrap();
                // SAFETY: exclusive creation of synthetic unsafe metadata fixture only.
                let h = unsafe {
                    CreateFileW(
                        name.as_ptr(),
                        FILE_GENERIC_WRITE,
                        FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
                        &sa,
                        CREATE_NEW,
                        FILE_FLAG_OPEN_REPARSE_POINT,
                        null_mut(),
                    )
                };
                assert_ne!(h, INVALID_HANDLE_VALUE);
                // SAFETY: successful creation transfers ownership, no existing contents changed.
                drop(unsafe { File::from_raw_handle(h) });
            }
            let bad = open(
                &path,
                READ_CONTROL,
                FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            )
            .unwrap()
            .unwrap();
            let before_acl = snapshot_security(&bad);
            assert!(
                matches!(registry.launch_target(&selected), Err(Error::Unsafe { .. })),
                "class={class}"
            );
            assert_eq!(snapshot_security(&bad), before_acl, "class={class}");
            let actual_sentinel = if existed && sentinel.starts_with(&path) {
                saved.join(sentinel.strip_prefix(&path).unwrap())
            } else {
                sentinel
            };
            assert_eq!(
                std::fs::read(actual_sentinel).unwrap(),
                b"invented provider contents; never consumed"
            );
        }
    }
    #[test]
    fn w01_read_control_verification_needs_no_dacl_write_or_directory_enumeration() {
        let temp = fixture();
        let user = sid_string(&user_sid(temp.path()).unwrap());
        let read_only = temp.path().join("read-control");
        directory_with(&read_only, &format!("D:P(A;;0x120080;;;{user})"));
        assert!(
            inspect(&read_only, ObjectKind::Directory)
                .unwrap()
                .is_some()
        );
        assert!(create_file(&read_only.join("denied")).is_err());
        std::fs::remove_dir(&read_only).unwrap();
        let home = temp.path().join("home");
        drop(create_directory(&home).unwrap());
        let sentinel = home.join("synthetic-content");
        drop(create_file(&sentinel).unwrap());
        let name = wide(&sentinel).unwrap();
        // SAFETY: exclusive synthetic-content handle makes any content open incompatible.
        let h = unsafe {
            CreateFileW(
                name.as_ptr(),
                FILE_GENERIC_READ | FILE_GENERIC_WRITE,
                0,
                null(),
                OPEN_EXISTING,
                FILE_FLAG_OPEN_REPARSE_POINT,
                null_mut(),
            )
        };
        assert_ne!(h, INVALID_HANDLE_VALUE);
        // SAFETY: successful open transfers ownership.
        let held = unsafe { File::from_raw_handle(h) };
        assert_eq!(inspect_home(&home).unwrap(), DirStatus::Ok);
        drop(held);
    }
    #[test]
    fn w01_opened_verifier_checks_actual_handle_without_reopening_name() {
        let temp = fixture();
        let root = temp.path().join("private");
        drop(create_directory(&root).unwrap());
        let path = root.join("data");
        let old = create_file(&path).unwrap();
        let expected = old.identity.clone();
        drop(old);
        let old = open(
            &path,
            READ_CONTROL | FILE_READ_ATTRIBUTES,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
        )
        .unwrap()
        .unwrap();
        let _parents = anchor(&path).unwrap();
        std::fs::remove_file(&path).unwrap();
        let newer = create_file(&path).unwrap();
        assert_ne!(newer.identity, expected);
        assert_eq!(
            verify_opened(old, &path, ObjectKind::File)
                .unwrap()
                .identity,
            expected
        );
        drop(newer);
        let name = wide(&root).unwrap();
        drop(_parents);
        // SAFETY: own synthetic directory, data-category directory open with exclusive sharing.
        let h = unsafe {
            CreateFileW(
                name.as_ptr(),
                READ_CONTROL | FILE_READ_ATTRIBUTES | FILE_LIST_DIRECTORY,
                0,
                null(),
                OPEN_EXISTING,
                FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT,
                null_mut(),
            )
        };
        assert_ne!(h, INVALID_HANDLE_VALUE);
        // SAFETY: successful exclusive open transfers handle ownership.
        let exclusive = unsafe { File::from_raw_handle(h) };
        assert!(anchor(&path).is_err());
        drop(exclusive);
        assert!(inspect(&path, ObjectKind::File).unwrap().is_some());
    }
    #[test]
    fn w06_executable_magic_identity_hardlink_self_and_ancestry() {
        let temp = fixture();
        let selected = temp.path().join("native");
        drop(create_directory(&selected).unwrap());
        let data = selected.join("data");
        drop(create_directory(&data).unwrap());
        let path = selected.join("native.exe");
        let mut created = create_file(&path).unwrap();
        created
            .file
            .write_all(b"MZxxsynthetic header only; never executed")
            .unwrap();
        let expected = created.identity.clone();
        drop(created);
        let (resolved, id) = executable(&path, &data).unwrap();
        assert_eq!(expected, id);
        assert!(resolved.is_absolute());
        assert!(executable(&path, &selected).is_err());
        let alias = selected.join("self.exe");
        std::fs::hard_link(std::env::current_exe().unwrap(), &alias).unwrap();
        assert!(
            matches!(executable(&alias, &data), Err(Error::Unsafe { reason, .. }) if reason == "is Larp CC itself")
        );
        let before = std::fs::read(&path).unwrap();
        let old = inspect(&path, ObjectKind::File).unwrap().unwrap();
        let newer = selected.join("new.exe");
        drop(create_file(&newer).unwrap());
        std::fs::rename(&newer, &path).unwrap();
        assert_ne!(
            old.identity,
            inspect(&path, ObjectKind::File).unwrap().unwrap().identity
        );
        assert!(executable(&path, &data).is_err());
        assert!(before.starts_with(b"MZ"));
    }
    #[test]
    fn w06_executable_containment_uses_verified_directory_identity() {
        let temp = fixture();
        let managed = temp.path().join("Managed");
        let inside = managed.join("bin").join("native.exe");
        let outside = temp.path().join("ManagedX").join("native.exe");
        fixture_private::create_directory(&managed).unwrap();
        for path in [&inside, &outside] {
            fixture_private::create_directory(path.parent().unwrap()).unwrap();
            fixture_private::create_file(path, b"MZxx").unwrap();
        }

        let alternate = std::fs::canonicalize(&managed).unwrap();
        assert!(matches!(
            alternate.components().next(),
            Some(Component::Prefix(p)) if matches!(p.kind(), Prefix::VerbatimDisk(_))
        ));
        for root in [&managed, &alternate] {
            assert!(matches!(
                executable(&inside, root),
                Err(Error::Unsafe { path, reason }) if path == inside
                    && reason == "is inside the Larp CC data directory"
            ));
            executable(&outside, root).unwrap();
        }

        let missing = temp.path().join("missing");
        executable(&outside, &missing).unwrap();
        executable(&outside, &missing.join("nested")).unwrap();
        for root in [&inside, &inside.join("nested")] {
            assert!(matches!(
                executable(&outside, root),
                Err(Error::Unsafe { path, reason }) if path == inside && reason == "is not a directory"
            ));
        }
        let unprotected = temp.path().join("unprotected");
        std::fs::create_dir(&unprotected).unwrap();
        assert!(matches!(
            executable(&outside, &unprotected),
            Err(Error::Unsafe { path, reason }) if path == unprotected
                && reason == "has an unprotected access control list"
        ));
    }
    #[test]
    fn w06_native_file_and_directory_reparse_paths_refuse() {
        let temp = fixture();
        let root = temp.path().join("private");
        drop(create_directory(&root).unwrap());
        let target = root.join("target.exe");
        fixture_private::create_file(&target, b"MZxx").unwrap();
        let link = root.join("link.exe");
        std::os::windows::fs::symlink_file(&target, &link)
            .expect("native file-reparse fixture unavailable; W06 cannot qualify on this runner");
        assert!(
            matches!(inspect(&link, ObjectKind::File), Err(Error::Unsafe { reason, .. }) if reason == "is a symbolic link or reparse point")
        );
        assert!(
            matches!(executable(&link, &root.join("data")), Err(Error::Unsafe { reason, .. }) if reason == "is a symbolic link or reparse point")
        );
        let selected = root.join("selected");
        drop(create_directory(&selected).unwrap());
        let alias = root.join("directory-link");
        std::os::windows::fs::symlink_dir(&selected, &alias).expect(
            "native directory-reparse fixture unavailable; W06 cannot qualify on this runner",
        );
        assert!(
            matches!(anchor(&alias.join("leaf")), Err(Error::Unsafe { reason, .. }) if reason == "is a symbolic link or reparse point")
        );
        for managed in [&alias, &alias.join("missing")] {
            assert!(matches!(
                executable(&target, managed),
                Err(Error::Unsafe { path, reason }) if path == alias
                    && reason == "is a symbolic link or reparse point"
            ));
        }
        assert!(create_file(&alias.join("collision")).is_err());
        assert!(!selected.join("collision").exists());
    }
    #[test]
    fn w06_ordinal_component_boundaries_and_native_surrogates() {
        assert!(contains_path(Path::new(r"C:\DATA\child"), Path::new(r"c:\data")).unwrap());
        assert!(!contains_path(Path::new(r"C:\database"), Path::new(r"C:\data")).unwrap());
        assert!(contains_path(Path::new(r"\\?\C:\DATA\child"), Path::new(r"c:\data")).unwrap());
        let a = OsString::from_wide(&[0xd800]);
        let b = OsString::from_wide(&[0xd801]);
        assert!(!ordinal_equal(&a, &b).unwrap());
        assert!(wide(Path::new(&OsString::from_wide(&[0x43, 0, 0x44]))).is_err());
    }
}
