//! Stage 29 (D67): one marked, idempotent PATH block for `<root>/bin` in zsh's rc
//! file, written only with explicit consent and after a private backup.
use crate::registry::Error;
use serde_json::{Value, json};
use std::path::{Path, PathBuf};

pub(super) const BEGIN: &str = "# >>> larpcc >>>";
pub(super) const END: &str = "# <<< larpcc <<<";
pub(super) const UNSUPPORTED: &str = "Shell setup is available on macOS and Linux only.";

fn unsafe_path(path: &Path, reason: &str) -> Error {
    Error::Unsafe {
        path: path.into(),
        reason: reason.into(),
    }
}

/// The exact block. The bin path must be safe inside double quotes and must not
/// contain `:`, which would split PATH into extra entries.
pub(super) fn block(root: &Path) -> Result<String, Error> {
    let bin = root.join("bin");
    let text = bin
        .to_str()
        .filter(|text| {
            !text
                .bytes()
                .any(|b| matches!(b, b'"' | b'\\' | b'$' | b'`' | b':') || b < 0x20 || b == 0x7f)
        })
        .ok_or_else(|| unsafe_path(&bin, "cannot be added to PATH safely"))?;
    Ok(format!("{BEGIN}\nexport PATH=\"{text}:$PATH\"\n{END}\n"))
}

/// The data folder must exist and be private with trusted ancestry, and `bin`, when
/// present, must be a private directory; otherwise PATH could name a folder others control.
pub(super) fn check_root(root: &Path) -> Result<(), Error> {
    use crate::platform::{ObjectKind, anchor, inspect};
    let refuse = |error: Error| match error {
        Error::Unsafe { .. } => error,
        _ => unsafe_path(root, "is not a private LarpCC data folder"),
    };
    anchor(&root.join("bin")).map_err(refuse)?;
    inspect(root, ObjectKind::Directory)
        .map_err(refuse)?
        .ok_or_else(|| unsafe_path(root, "does not exist"))?;
    inspect(&root.join("bin"), ObjectKind::Directory).map_err(refuse)?;
    Ok(())
}

/// zsh reads `$ZDOTDIR/.zshrc`, or `~/.zshrc` when ZDOTDIR is unset.
pub(super) fn rc_path() -> Result<PathBuf, Error> {
    std::env::var_os("ZDOTDIR")
        .filter(|dir| !dir.is_empty())
        .or_else(|| std::env::var_os("HOME"))
        .map(PathBuf::from)
        .filter(|dir| dir.is_absolute())
        .map(|dir| dir.join(".zshrc"))
        .ok_or_else(|| {
            unsafe_path(
                Path::new(".zshrc"),
                "home directory is not an absolute path",
            )
        })
}

pub(super) fn data(rc: &Path, block: &str, outcome: &str, backup: Option<&Path>) -> Value {
    json!({
        "shell": "zsh",
        "rc_path": rc.to_string_lossy(),
        "block": block,
        "outcome": outcome,
        "backup_path": backup.map(|path| path.to_string_lossy()),
    })
}

pub(super) fn human(data: &Value) -> String {
    let rc = data["rc_path"].as_str().unwrap_or_default();
    match data["outcome"].as_str() {
        Some("printed") => data["block"].as_str().unwrap_or_default().to_owned(),
        Some("unchanged") => format!("LarpCC commands are already set up in {rc}.\n"),
        _ => {
            let mut text = format!("Added LarpCC commands to {rc}.\n");
            if let Some(backup) = data["backup_path"].as_str() {
                text.push_str(&format!("Backup: {backup}\n"));
            }
            text.push_str("Open a new terminal window, then type a profile name.\n");
            text
        }
    }
}

/// Appends the block once. Returns the outcome and the backup path, if one was made.
#[cfg(unix)]
pub(super) fn apply(rc: &Path, block: &str) -> Result<(&'static str, Option<PathBuf>), Error> {
    use std::{
        fs::OpenOptions,
        io::{Read, Write},
        os::unix::fs::{MetadataExt, OpenOptionsExt},
    };
    const LIMIT: u64 = 1024 * 1024;
    let io = |action, path: &Path, source| Error::Io {
        action,
        path: path.into(),
        source,
    };
    // SAFETY: geteuid has no preconditions and cannot fail.
    let uid = unsafe { libc::geteuid() };
    let target = match std::fs::symlink_metadata(rc) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => return Err(io("inspect", rc, e)),
        // A symlinked rc (dotfile managers): the whole chain is resolved, then the final
        // target and its folder are checked like a plain rc file.
        Ok(meta) if meta.file_type().is_symlink() => Some(
            std::fs::canonicalize(rc)
                .map_err(|_| unsafe_path(rc, "is a symlink whose target cannot be resolved"))?,
        ),
        Ok(_) => Some(rc.to_path_buf()),
    };
    let checked_path = target.clone().unwrap_or_else(|| rc.to_path_buf());
    let parent = checked_path
        .parent()
        .ok_or_else(|| unsafe_path(&checked_path, "has no parent directory"))?;
    let dir = std::fs::metadata(parent).map_err(|e| io("inspect", parent, e))?;
    if !dir.is_dir() || (dir.uid() != uid && dir.uid() != 0) || dir.mode() & 0o022 != 0 {
        return Err(unsafe_path(
            parent,
            "is not a private directory owned by the current user",
        ));
    }
    let backup_dir = rc.parent().unwrap_or(parent).to_path_buf();
    let Some(file_path) = target else {
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o644)
            .custom_flags(libc::O_NOFOLLOW)
            .open(rc)
            .map_err(|e| io("create", rc, e))?;
        if let Err(e) = file
            .write_all(block.as_bytes())
            .and_then(|()| file.sync_all())
        {
            // Remove the file this call created, and only if it is still that file.
            let ours = |meta: &std::fs::Metadata| (meta.dev(), meta.ino());
            if let (Ok(held), Ok(now)) = (file.metadata(), std::fs::symlink_metadata(rc))
                && ours(&held) == ours(&now)
            {
                let _ = std::fs::remove_file(rc);
            }
            return Err(io("write", rc, e));
        }
        return Ok(("applied", None));
    };
    let check = |file: &std::fs::File| -> Result<std::fs::Metadata, Error> {
        let meta = file.metadata().map_err(|e| io("inspect", &file_path, e))?;
        if !meta.is_file() || meta.uid() != uid {
            return Err(unsafe_path(
                &file_path,
                "is not a regular file owned by the current user",
            ));
        }
        if meta.mode() & 0o022 != 0 || meta.nlink() != 1 {
            return Err(unsafe_path(
                &file_path,
                "is writable by other users or has several links",
            ));
        }
        if meta.len() > LIMIT {
            return Err(unsafe_path(&file_path, "exceeds 1 MiB"));
        }
        Ok(meta)
    };
    let mut reader = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW)
        .open(&file_path)
        .map_err(|e| io("open", &file_path, e))?;
    let before = check(&reader)?;
    let mut content = Vec::new();
    (&mut reader)
        .take(LIMIT + 1)
        .read_to_end(&mut content)
        .map_err(|e| io("read", &file_path, e))?;
    if content.len() as u64 != before.len() {
        return Err(Error::Conflict);
    }
    let text = String::from_utf8_lossy(&content);
    if text.contains(block) {
        return Ok(("unchanged", None));
    }
    if text.contains(BEGIN) || text.contains(END) {
        // A different LarpCC block (another data folder) is left for the user to edit.
        return Err(Error::Conflict);
    }
    let seconds = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_secs());
    let backup = backup_dir.join(format!(".zshrc.larpcc-backup-{seconds}"));
    let mut copy = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW)
        .open(&backup)
        .map_err(|e| io("create", &backup, e))?;
    copy.write_all(&content)
        .and_then(|()| copy.sync_all())
        .map_err(|e| io("write", &backup, e))?;
    let mut writer = OpenOptions::new()
        .append(true)
        .custom_flags(libc::O_NOFOLLOW)
        .open(&file_path)
        .map_err(|e| io("open", &file_path, e))?;
    let now = check(&writer)?;
    if (now.dev(), now.ino(), now.len()) != (before.dev(), before.ino(), before.len()) {
        return Err(Error::Conflict);
    }
    let separator = if content.is_empty() || content.ends_with(b"\n") {
        ""
    } else {
        "\n"
    };
    let appended = format!("{separator}{block}");
    if let Err(e) = writer
        .write_all(appended.as_bytes())
        .and_then(|()| writer.sync_all())
    {
        // Undo a partial append only if the file holds nothing beyond our own bytes;
        // if someone else appended meanwhile, leave it. The backup holds the original.
        let limit = before.len() + appended.len() as u64;
        if writer
            .metadata()
            .is_ok_and(|now| (before.len()..=limit).contains(&now.len()))
        {
            let _ = writer
                .set_len(before.len())
                .and_then(|()| writer.sync_all());
        }
        return Err(io("write", &file_path, e));
    }
    Ok(("applied", Some(backup)))
}
