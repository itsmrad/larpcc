//! Stage 26: import existing skills and MCP definitions into the catalog.
//!
//! Only the fixed directories, files and keys of
//! `docs/stages/26-import-skills-mcp.md` are read. Everything else in a
//! configuration file is dropped while parsing and never stored or printed.
//! Skills are copied through the `skills add` package reader; MCP keeps only
//! the command path, allowlisted arguments and reference names.
use super::{Error, Registry};
use serde_json::Value;
use std::{collections::BTreeMap, path::PathBuf};

pub(crate) const SUPPORTED: bool = cfg!(unix);
pub(crate) const UNSUPPORTED_MESSAGE: &str = "Importing is supported on macOS and Linux.";
pub(crate) const MAX_IDS: usize = 256;
pub(crate) const MAX_PROJECTS: usize = 16;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Kind {
    Skills,
    Mcp,
}

pub(crate) struct Request {
    pub kind: Kind,
    pub scan: bool,
    pub ids: Vec<String>,
    pub projects: Vec<PathBuf>,
}

fn hex12(value: &[u8]) -> bool {
    value.len() == 12 && value.iter().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

fn name_grammar(value: &str) -> bool {
    let b = value.as_bytes();
    !b.is_empty()
        && b.len() <= 32
        && b[0].is_ascii_lowercase()
        && b.iter()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || b"_-".contains(c))
}

impl Request {
    pub(crate) fn command(&self) -> &'static str {
        match (self.kind, self.scan) {
            (Kind::Skills, true) => "skills.import.scan",
            (Kind::Skills, false) => "skills.import",
            (Kind::Mcp, true) => "mcp.import.scan",
            (Kind::Mcp, false) => "mcp.import",
        }
    }

    fn valid_id(&self, id: &str) -> bool {
        let Some((source, tail)) = id.split_once(':') else {
            return false;
        };
        let source_ok = match source {
            "claude" | "codex" => true,
            "agents" => self.kind == Kind::Skills,
            other => {
                self.kind == Kind::Mcp
                    && other
                        .strip_prefix("project-")
                        .is_some_and(|h| hex12(h.as_bytes()))
            }
        };
        source_ok
            && match tail.strip_prefix('~') {
                Some(opaque) => hex12(opaque.as_bytes()),
                None => name_grammar(tail),
            }
    }

    /// Pure argument checks. Messages are fixed and never echo a value.
    pub(crate) fn usage(&self) -> Option<&'static str> {
        if self.scan && !self.ids.is_empty() {
            return Some("Use either --scan or IDs, not both.");
        }
        if !self.scan && self.ids.is_empty() {
            return Some("Give --scan, or one or more IDs from a scan.");
        }
        if self.ids.len() > MAX_IDS {
            return Some("At most 256 IDs can be imported at once.");
        }
        let unique: std::collections::BTreeSet<_> = self.ids.iter().collect();
        if unique.len() != self.ids.len() {
            return Some("Each ID may be given once.");
        }
        if self.ids.iter().any(|id| !self.valid_id(id)) {
            return Some("An ID is invalid; use the IDs that --scan lists.");
        }
        let projects: std::collections::BTreeSet<PathBuf> = self
            .projects
            .iter()
            .map(|p| p.components().collect())
            .collect();
        if self.projects.len() > MAX_PROJECTS
            || projects.len() != self.projects.len()
            || self.projects.iter().any(|p| !p.is_absolute())
        {
            return Some("--project takes up to 16 distinct absolute directories.");
        }
        None
    }
}

/// What a scan or import returns.
#[derive(Debug)]
pub(crate) struct Outcome {
    /// The JSON `data`.
    pub(crate) data: Value,
    /// Each skill item's folder for human hints, by item ID: the source path
    /// plus the raw folder name when that is printable ASCII, else the source
    /// path. Never part of the JSON.
    pub(crate) paths: BTreeMap<String, String>,
}

/// Scan or import. Unsupported platforms refuse before any read.
pub(crate) fn run(registry: &Registry, request: &Request) -> Result<Outcome, Error> {
    #[cfg(unix)]
    {
        unix::run(registry, request)
    }
    #[cfg(not(unix))]
    {
        let _ = (registry, request);
        Err(Error::ImportPlatform)
    }
}

/// Single-quotes a path for a shell command (`'` becomes `'\''`).
fn quote(path: &str) -> String {
    format!("'{}'", path.replace('\'', "'\\''"))
}

/// Shown instead of a path that is not entirely printable ASCII.
const UNPRINTABLE: &str = "<path with unprintable characters>";

/// The path if every byte is printable ASCII (0x20-0x7e), so terminal
/// control characters in a home or project path are never printed.
fn printable(path: &str) -> Option<&str> {
    path.bytes()
        .all(|b| (0x20..=0x7e).contains(&b))
        .then_some(path)
}

/// Every path the import's human output prints goes through here.
fn shown(path: &str) -> &str {
    printable(path).unwrap_or(UNPRINTABLE)
}

/// The fix shown under a refused source or skill, for reasons the user can
/// fix. The command is left out when the path is not printable.
fn reason_hint(reason: &str, path: &str) -> Option<String> {
    let (advice, command, tail) = match reason {
        "writable_by_others" => (
            "Other users can write to it. Fix the permissions, then scan again",
            "chmod -R go-w",
            " (and any group-writable parent folder)",
        ),
        "not_owned" => (
            "It, or something in it, belongs to another user. Make it yours, then scan again",
            "sudo chown -R \"$(id -un)\"",
            "",
        ),
        "symlink" => {
            return Some("It, or something in it, is a symbolic link, which Larp CC never follows. If it points into another folder listed here, import it from there.".to_owned());
        }
        "acl" => (
            "It, or something in it, has an access control list Larp CC cannot check. Remove it, then scan again",
            "chmod -R -N",
            "",
        ),
        _ => return None,
    };
    Some(match printable(path) {
        Some(path) => format!("{advice}: {command} {}{tail}", quote(path)),
        None => format!("{advice}. Path: {UNPRINTABLE}"),
    })
}

/// Human rendering of the same metadata as JSON, with fix hints that use
/// `paths` (see [`Outcome`]).
pub(crate) fn human(data: &Value, paths: &BTreeMap<String, String>) -> String {
    use std::fmt::Write;
    let mut out = String::new();
    let text = |v: &Value| v.as_str().unwrap_or("-").to_owned();
    if let Some(sources) = data["sources"].as_array() {
        for s in sources {
            let state = match s["reason"].as_str() {
                Some(reason) => format!("{} ({reason})", text(&s["state"])),
                None => text(&s["state"]),
            };
            let _ = writeln!(
                out,
                "Source {}: {} [{}]",
                text(&s["id"]),
                shown(&text(&s["path"])),
                state
            );
            if s["reason"] == "writable_by_others" {
                let hint = reason_hint("writable_by_others", &text(&s["path"]));
                let _ = writeln!(out, "  {}", hint.unwrap_or_default());
            }
        }
        let path_of = |item: &Value| {
            let source = || {
                sources
                    .iter()
                    .find(|s| s["id"] == item["source"])
                    .map_or_else(|| "-".to_owned(), |s| text(&s["path"]))
            };
            item["id"]
                .as_str()
                .and_then(|id| paths.get(id).cloned())
                .unwrap_or_else(source)
        };
        let items = data["items"].as_array().cloned().unwrap_or_default();
        if items.is_empty() {
            out.push_str("Nothing found to import.\n");
        }
        for i in items {
            let mut line = format!("{}  {}", text(&i["id"]), text(&i["state"]));
            if let Some(reason) = i["reason"].as_str() {
                let _ = write!(line, " ({reason})");
            }
            if let Some(setup) = i["setup"].as_array().filter(|s| !s.is_empty()) {
                let names: Vec<_> = setup.iter().filter_map(Value::as_str).collect();
                let _ = write!(line, "  needs setup: {}", names.join(", "));
            }
            let _ = writeln!(out, "{line}");
            if i.get("files").is_some() {
                let path = path_of(&i);
                let hint = match (i["reason"].as_str(), i["hidden_entry"].as_str()) {
                    (Some("hidden_entry"), Some(name)) => Some(format!(
                        "It contains a hidden file or folder ({name}), which Larp CC doesn't import. Remove it, or import the skill by hand."
                    )),
                    (Some(reason), _) => reason_hint(reason, &path),
                    _ => None,
                };
                if let Some(hint) = hint {
                    let _ = writeln!(out, "  {hint}");
                }
            }
        }
    } else {
        for (key, label) in [("imported", "Imported"), ("unchanged", "Already imported")] {
            for i in data[key].as_array().into_iter().flatten() {
                let _ = writeln!(out, "{label}: {} as {}", text(&i["id"]), text(&i["name"]));
                if let Some(setup) = i["setup"].as_array().filter(|s| !s.is_empty()) {
                    let names: Vec<_> = setup.iter().filter_map(Value::as_str).collect();
                    let _ = writeln!(
                        out,
                        "  Set these environment variables yourself: {}",
                        names.join(", ")
                    );
                }
            }
        }
    }
    out
}

#[cfg(unix)]
mod unix {
    use super::{Kind, Outcome, Request};
    use crate::provider::default_home::unix::locate_all;
    use crate::registry::{Error, ProfileName, Provider, Registry, mcp, skills, store};
    use crate::share::{
        mcp::{self as model, Transport},
        skills::{self as pkg, Package},
    };
    use serde::Deserialize;
    use serde_json::{Value, json};
    use sha2::{Digest, Sha256};
    use std::{
        collections::{BTreeMap, BTreeSet},
        fs,
        io::Read,
        os::unix::{
            ffi::OsStrExt,
            fs::{MetadataExt, OpenOptionsExt},
        },
        path::{Path, PathBuf},
    };

    const MAX_ENTRIES: usize = 256;
    const MAX_CONFIG_BYTES: u64 = 16 * 1024 * 1024;
    /// Packages held in memory by one scan, across all sources.
    const MAX_SCAN_BYTES: u64 = 256 * 1024 * 1024;

    enum Home {
        Ok(PathBuf),
        Absent(PathBuf),
        Refused(PathBuf, &'static str),
    }
    impl Home {
        fn join(&self, leaf: &str) -> Home {
            match self {
                Self::Ok(p) => Self::Ok(p.join(leaf)),
                Self::Absent(p) => Self::Absent(p.join(leaf)),
                Self::Refused(p, r) => Self::Refused(p.join(leaf), r),
            }
        }
        fn path(&self) -> &Path {
            match self {
                Self::Ok(p) | Self::Absent(p) | Self::Refused(p, _) => p,
            }
        }
    }

    struct Source {
        id: String,
        provider: Option<Provider>,
        kind: Option<&'static str>,
        path: PathBuf,
        state: &'static str,
        reason: Option<&'static str>,
    }

    enum Payload {
        None,
        Skill(Package),
        /// A skill refused as `hidden_entry`, with the entry's relative path.
        Hidden(String),
        Mcp {
            class: Option<&'static str>,
            transport: Option<Transport>,
            env_refs: Vec<String>,
            header_refs: Vec<String>,
            setup: Vec<String>,
        },
    }

    struct Item {
        id: String,
        source: String,
        order: (usize, String),
        name: Option<ProfileName>,
        state: &'static str,
        reason: Option<&'static str>,
        payload: Payload,
        /// Skill folder for human hints (see `Outcome::paths`).
        display: Option<String>,
    }

    struct Scan {
        revision: u64,
        sources: Vec<Source>,
        items: Vec<Item>,
    }

    fn digest_hex(parts: &[&[u8]]) -> String {
        let mut digest = Sha256::new();
        for part in parts {
            digest.update((part.len() as u64).to_be_bytes());
            digest.update(part);
        }
        format!("{:x}", digest.finalize())
    }

    fn opaque(source: &str, raw: &[u8]) -> String {
        format!("{source}:~{}", &digest_hex(&[source.as_bytes(), raw])[..12])
    }

    /// The provider homes: an adopted record when present, else the default.
    /// Each provider's home and whether its override variable set it.
    type Env<'a> = &'a dyn Fn(&str) -> Option<std::ffi::OsString>;

    fn homes(root: &Path, data: &store::Data, env: Env) -> Vec<(Provider, Home, bool)> {
        let rows = locate_all(root, &env);
        Provider::ALL
            .into_iter()
            .map(|provider| {
                let row = rows.iter().find(|r| r.provider == provider);
                let external = data
                    .external_profiles
                    .iter()
                    .find(|e| e.provider == provider);
                let home = match (row, external) {
                    (row, Some(e)) => {
                        let matches = row.is_some_and(|r| {
                            r.present && r.identity == Some((e.home.dev, e.home.ino))
                        });
                        match row.and_then(|r| r.refusal) {
                            _ if !matches => Home::Refused(e.home.path.clone(), "drifted"),
                            Some(refusal) => Home::Refused(e.home.path.clone(), refusal.as_str()),
                            None => Home::Ok(e.home.path.clone()),
                        }
                    }
                    (None, None) => Home::Refused(PathBuf::new(), "unsafe_path"),
                    (Some(r), None) => match r.refusal {
                        Some(refusal) => Home::Refused(r.path.clone(), refusal.as_str()),
                        None if !r.present => Home::Absent(r.path.clone()),
                        None => Home::Ok(r.path.clone()),
                    },
                };
                (provider, home, row.is_some_and(|r| r.from_env))
            })
            .collect()
    }

    fn user_home(env: Env) -> Option<PathBuf> {
        env("HOME")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
    }

    /// The path with its deepest existing ancestor resolved.
    fn resolved(path: &Path) -> Option<PathBuf> {
        path.ancestors().find_map(|ancestor| {
            let canonical = fs::canonicalize(ancestor).ok()?;
            Some(canonical.join(path.strip_prefix(ancestor).ok()?))
        })
    }

    fn overlaps_root(path: &Path, root: &Path) -> bool {
        match (resolved(path), resolved(root)) {
            (Some(a), Some(b)) => a.starts_with(&b) || b.starts_with(&a),
            _ => true,
        }
    }

    /// The item reason for a package the reader refused, and the hidden
    /// entry's relative path for `hidden_entry`.
    fn package_reason(error: pkg::Error, dir: &Path) -> (&'static str, Option<String>) {
        match error {
            pkg::Error::TooLarge | pkg::Error::FileLimit => ("too_large", None),
            pkg::Error::Io | pkg::Error::Drift => ("unreadable", None),
            pkg::Error::Unsafe => package_cause(dir),
            pkg::Error::Collision => ("unsafe_path", None),
        }
    }

    /// Names why the package reader refused `dir`, so the user can fix it:
    /// `symlink`, then `not_owned`, then `writable_by_others`, then
    /// `hidden_entry` (with the first such path in byte order), then `acl`;
    /// `unsafe_path` when none applies. Listings and no-follow metadata only;
    /// dot and credential-shaped entries are never opened or entered, and the
    /// import's skipped `.DS_Store` and `.git` entries are ignored.
    fn package_cause(dir: &Path) -> (&'static str, Option<String>) {
        package_cause_within(dir, 2 * pkg::MAX_FILES + 2)
    }

    /// `package_cause` with `left` listed entries in all; once they are spent
    /// the walk stops (`truncated`), and `acl` is not tried.
    fn package_cause_within(dir: &Path, mut left: usize) -> (&'static str, Option<String>) {
        let mut truncated = false;
        // SAFETY: geteuid takes no arguments and has no memory safety preconditions.
        let me = unsafe { libc::geteuid() };
        let mut paths = Vec::new();
        let mut stack = vec![(dir.to_path_buf(), 0)];
        let mut cause = None;
        let mut hidden: Option<String> = None;
        while let Some((path, depth)) = stack.pop() {
            if left == 0 {
                truncated = true;
                break;
            }
            let Ok(meta) = fs::symlink_metadata(&path) else {
                continue;
            };
            let found = if meta.file_type().is_symlink() {
                Some(0)
            } else if meta.uid() != 0 && meta.uid() != me {
                Some(1)
            } else if meta.mode() & 0o022 != 0 {
                Some(2)
            } else {
                None
            };
            if let Some(found) = found {
                cause = Some(cause.map_or(found, |c: u8| c.min(found)));
            }
            if meta.is_dir() && !meta.file_type().is_symlink() && depth < pkg::MAX_DEPTH {
                for entry in fs::read_dir(&path).into_iter().flatten().flatten() {
                    if left == 0 {
                        truncated = true;
                        break;
                    }
                    left -= 1;
                    let raw = entry.file_name().to_string_lossy().into_owned();
                    let lower = raw.to_ascii_lowercase();
                    if pkg::import_noise(&raw, || entry.metadata()) || credential_name(&lower) {
                        continue;
                    }
                    if !raw.starts_with('.') {
                        stack.push((entry.path(), depth + 1));
                        continue;
                    }
                    // Shown to the user, so only plain printable names.
                    let relative = entry.path();
                    let relative = relative.strip_prefix(dir).ok().and_then(Path::to_str);
                    if let Some(relative) = relative.filter(|r| {
                        r.len() <= 1024 && r.bytes().all(|b| b.is_ascii_graphic() || b == b' ')
                    }) && hidden.as_deref().is_none_or(|h| relative < h)
                    {
                        hidden = Some(relative.to_owned());
                    }
                }
            }
            paths.push(path);
        }
        match (cause, hidden) {
            (Some(0), _) => ("symlink", None),
            (Some(1), _) => ("not_owned", None),
            (Some(_), _) => ("writable_by_others", None),
            (None, Some(name)) => ("hidden_entry", Some(name)),
            (None, None) if !truncated && paths.iter().any(|p| crate::platform::acl_refused(p)) => {
                ("acl", None)
            }
            (None, None) => ("unsafe_path", None),
        }
    }

    /// The directory or one of its ancestors is group- or world-writable
    /// (sticky root-owned directories such as `/tmp` included).
    fn writable_by_others(dir: &Path) -> bool {
        dir.ancestors()
            .any(|p| fs::metadata(p).is_ok_and(|m| m.mode() & 0o022 != 0))
    }

    fn credential_name(lower: &str) -> bool {
        lower == "auth.json" || lower.ends_with(".pem") || lower.starts_with("id_")
    }

    /// Lists one skills directory. Dot and credential-shaped entries are
    /// skipped unopened; symlinks are reported, never followed.
    #[allow(clippy::too_many_arguments)]
    fn scan_skills(
        id: &str,
        index: usize,
        location: Home,
        root: &Path,
        provider: Option<Provider>,
        items: &mut Vec<Item>,
        budget: &mut u64,
        want: Option<&BTreeSet<String>>,
    ) -> Source {
        let source = |path: PathBuf, state, reason| Source {
            id: id.into(),
            provider,
            kind: None,
            path,
            state,
            reason,
        };
        let dir = match location {
            Home::Refused(path, reason) => return source(path, "refused", Some(reason)),
            Home::Absent(path) => return source(path, "absent", None),
            Home::Ok(path) => path,
        };
        if overlaps_root(&dir, root) {
            return source(dir, "refused", Some("data_root_overlap"));
        }
        match fs::symlink_metadata(&dir) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                return source(dir, "absent", None);
            }
            Ok(m) if m.is_dir() && !m.file_type().is_symlink() => {}
            _ => return source(dir, "refused", Some("unsafe_path")),
        }
        // The package reader refuses foreign-writable ancestry; say why up front.
        if writable_by_others(&dir) {
            return source(dir, "refused", Some("writable_by_others"));
        }
        let mut names = Vec::new();
        let Ok(entries) = fs::read_dir(&dir) else {
            return source(dir, "refused", Some("unsafe_path"));
        };
        for entry in entries {
            let Ok(entry) = entry else {
                return source(dir, "refused", Some("unsafe_path"));
            };
            let raw = entry.file_name();
            let lower = raw.as_bytes().to_ascii_lowercase();
            if lower.starts_with(b".") || credential_name(&String::from_utf8_lossy(&lower)) {
                continue;
            }
            if names.len() >= MAX_ENTRIES {
                return source(dir, "refused", Some("too_many"));
            }
            names.push(raw);
        }
        // Name order makes the scan budget deterministic.
        names.sort();
        let mut found = Vec::new();
        for raw in names {
            let path = dir.join(&raw);
            let lower = raw.to_str().map(str::to_ascii_lowercase);
            let name = lower
                .as_deref()
                .filter(|n| !model::token_like(n))
                .and_then(|n| ProfileName::parse_new(n).ok());
            let meta = fs::symlink_metadata(&path);
            let (reason, payload) = match (&name, meta) {
                (None, _) => (Some("name"), Payload::None),
                (_, Ok(m)) if m.file_type().is_symlink() => (Some("symlink"), Payload::None),
                (_, Ok(m)) if !m.is_dir() => (Some("not_directory"), Payload::None),
                (_, Err(_)) => (Some("unreadable"), Payload::None),
                (Some(_), Ok(_)) if fs::symlink_metadata(path.join("SKILL.md")).is_err() => {
                    (Some("missing_skill_md"), Payload::None)
                }
                // During `import ID...` only the selected packages are read.
                (Some(n), Ok(_)) if want.is_some_and(|w| !w.contains(&format!("{id}:{n}"))) => {
                    (None, Payload::None)
                }
                (Some(_), Ok(_)) if *budget == 0 => (Some("too_large"), Payload::None),
                (Some(_), Ok(_)) => {
                    match pkg::source_directory(&path).and_then(|(object, _held)| {
                        Package::source_within(&path, &object.identity, *budget)
                    }) {
                        Ok(package) => {
                            *budget = budget.saturating_sub(package.stats().1);
                            (None, Payload::Skill(package))
                        }
                        Err(error) => match package_reason(error, &path) {
                            (reason, Some(name)) => (Some(reason), Payload::Hidden(name)),
                            (reason, None) => (Some(reason), Payload::None),
                        },
                    }
                }
            };
            found.push((raw, name, reason, payload));
        }
        collect(id, index, found, Some(&dir), items);
        source(dir, "ok", None)
    }

    /// Adds scanned entries, turning lowercase name collisions into opaque
    /// `collision` items. `base` is the skills folder, for hint paths.
    fn collect(
        id: &str,
        index: usize,
        found: Vec<(
            std::ffi::OsString,
            Option<ProfileName>,
            Option<&'static str>,
            Payload,
        )>,
        base: Option<&Path>,
        items: &mut Vec<Item>,
    ) {
        let mut counts = BTreeMap::new();
        for (_, name, ..) in &found {
            if let Some(name) = name {
                *counts.entry(name.clone()).or_insert(0) += 1;
            }
        }
        for (raw, name, reason, payload) in found {
            let display = base.map(|base| {
                let shown = raw
                    .to_str()
                    .filter(|r| r.bytes().all(|b| b.is_ascii_graphic() || b == b' '));
                match shown {
                    Some(raw) => base.join(raw),
                    None => base.to_path_buf(),
                }
                .to_string_lossy()
                .into_owned()
            });
            let collides = name.as_ref().is_some_and(|n| counts[n] > 1);
            let (item_id, name, reason, payload) = match name {
                Some(name) if !collides => (format!("{id}:{name}"), Some(name), reason, payload),
                Some(_) => (
                    opaque(id, raw.as_bytes()),
                    None,
                    Some("collision"),
                    Payload::None,
                ),
                None => (
                    opaque(id, raw.as_bytes()),
                    None,
                    Some("name"),
                    Payload::None,
                ),
            };
            let tail = item_id
                .split_once(':')
                .map(|(_, t)| t.to_owned())
                .unwrap_or_default();
            items.push(Item {
                id: item_id,
                source: id.into(),
                order: (index, tail),
                name,
                state: if reason.is_some() {
                    "unsupported"
                } else {
                    "new"
                },
                reason,
                payload,
                display,
            });
        }
    }

    /// Opens one configuration file no-follow and non-blocking; it must be a
    /// regular file owned by the user, not writable by others, at most 16 MiB.
    fn read_config(path: &Path) -> Result<Option<Vec<u8>>, &'static str> {
        let file = match fs::OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC)
            .open(path)
        {
            Ok(file) => file,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(_) => return Err("unsafe_path"),
        };
        let meta = file.metadata().map_err(|_| "unsafe_path")?;
        if !meta.is_file() {
            return Err("unsafe_path");
        }
        if meta.mode() & 0o022 != 0 {
            return Err("writable_by_others");
        }
        // SAFETY: geteuid takes no arguments and has no memory safety preconditions.
        if meta.uid() != unsafe { libc::geteuid() } {
            return Err("not_owned");
        }
        if meta.len() > MAX_CONFIG_BYTES {
            return Err("too_large");
        }
        let mut bytes = Vec::new();
        file.take(MAX_CONFIG_BYTES + 1)
            .read_to_end(&mut bytes)
            .map_err(|_| "unsafe_path")?;
        if bytes.len() as u64 > MAX_CONFIG_BYTES {
            bytes.fill(0);
            return Err("too_large");
        }
        Ok(Some(bytes))
    }

    /// Only the top-level `mcpServers` value is kept; serde skips the rest.
    #[derive(Deserialize)]
    struct ClaudeFile {
        #[serde(rename = "mcpServers", default)]
        servers: Option<Value>,
    }
    /// Only `[mcp_servers]` is kept; serde skips every other table.
    #[derive(Deserialize)]
    struct CodexFile {
        #[serde(default)]
        mcp_servers: Option<toml::Table>,
    }

    fn parse(kind: &'static str, mut bytes: Vec<u8>) -> Result<Vec<(String, Value)>, &'static str> {
        let parsed = if kind == "codex_config" {
            std::str::from_utf8(&bytes)
                .ok()
                .and_then(|text| toml::from_str::<CodexFile>(text).ok())
                .map(|file| {
                    file.mcp_servers
                        .unwrap_or_default()
                        .into_iter()
                        .map(|(k, v)| (k, serde_json::to_value(v).unwrap_or(Value::Null)))
                        .collect::<Vec<_>>()
                })
        } else {
            serde_json::from_slice::<ClaudeFile>(&bytes)
                .ok()
                .and_then(|file| match file.servers {
                    None | Some(Value::Null) => Some(Vec::new()),
                    Some(Value::Object(map)) => Some(map.into_iter().collect()),
                    Some(_) => None,
                })
        };
        // Drop the account and other unrelated content right away.
        bytes.fill(0);
        drop(bytes);
        let servers = parsed.ok_or("invalid")?;
        if servers.len() > MAX_ENTRIES {
            return Err("too_many");
        }
        Ok(servers)
    }

    #[derive(Default)]
    struct Draft {
        stdio: bool,
        command: Option<String>,
        args: Vec<String>,
        env: BTreeSet<String>,
        setup: BTreeSet<String>,
        url: Option<String>,
        headers: Vec<(String, String)>,
    }

    fn strings(value: Option<&Value>) -> Result<Vec<String>, &'static str> {
        match value {
            None => Ok(Vec::new()),
            Some(Value::Array(a)) => a
                .iter()
                .map(|v| v.as_str().map(str::to_owned).ok_or("invalid"))
                .collect(),
            Some(_) => Err("invalid"),
        }
    }
    fn string_map(value: Option<&Value>) -> Result<Vec<(String, String)>, &'static str> {
        match value {
            None => Ok(Vec::new()),
            Some(Value::Object(m)) => m
                .iter()
                .map(|(k, v)| {
                    v.as_str()
                        .map(|v| (k.clone(), v.to_owned()))
                        .ok_or("invalid")
                })
                .collect(),
            Some(_) => Err("invalid"),
        }
    }
    fn reference(value: &str) -> Option<&str> {
        value
            .strip_prefix("${")
            .and_then(|r| r.strip_suffix('}'))
            .filter(|name| model::env_name(name))
    }

    /// Claude Code `.claude.json` / `.mcp.json` entry.
    fn claude_draft(value: &Value) -> (Option<&'static str>, Result<Draft, &'static str>) {
        let Some(o) = value.as_object() else {
            return (None, Err("invalid"));
        };
        let stdio = match o.get("type") {
            None if o.contains_key("url") => return (None, Err("invalid")),
            None => true,
            Some(Value::String(t)) => match t.as_str() {
                "stdio" => true,
                "http" | "streamable-http" | "sse" => false,
                _ => return (None, Err("transport")),
            },
            Some(_) => return (None, Err("invalid")),
        };
        let class = Some(if stdio { "stdio" } else { "http" });
        let draft = (|| {
            if o.keys().any(|k| {
                !["type", "command", "args", "env", "url", "headers"].contains(&k.as_str())
            }) {
                return Err("option");
            }
            let mut d = Draft {
                stdio,
                ..Draft::default()
            };
            if stdio {
                if o.contains_key("url") || o.contains_key("headers") {
                    return Err("invalid");
                }
                d.command = Some(
                    o.get("command")
                        .and_then(Value::as_str)
                        .ok_or("invalid")?
                        .into(),
                );
                d.args = strings(o.get("args"))?;
                for (key, value) in string_map(o.get("env"))? {
                    if !model::env_name(&key) {
                        return Err("env_name");
                    }
                    if reference(&value) != Some(key.as_str()) {
                        d.setup.insert(key.clone());
                    }
                    d.env.insert(key);
                }
            } else {
                if ["command", "args", "env"]
                    .iter()
                    .any(|k| o.contains_key(*k))
                {
                    return Err("invalid");
                }
                d.url = Some(
                    o.get("url")
                        .and_then(Value::as_str)
                        .ok_or("invalid")?
                        .into(),
                );
                for (header, value) in string_map(o.get("headers"))? {
                    let var = reference(&value).ok_or("literal_header")?;
                    d.headers.push((header, var.into()));
                }
            }
            Ok(d)
        })();
        (class, draft)
    }

    /// Codex `[mcp_servers.<name>]` table.
    fn codex_draft(value: &Value) -> (Option<&'static str>, Result<Draft, &'static str>) {
        let Some(o) = value.as_object() else {
            return (None, Err("invalid"));
        };
        let stdio = match (o.contains_key("command"), o.contains_key("url")) {
            (true, false) => true,
            (false, true) => false,
            _ => return (None, Err("invalid")),
        };
        let class = Some(if stdio { "stdio" } else { "http" });
        let draft = (|| {
            let (mut option, mut bearer, mut literal) = (false, false, false);
            for (key, value) in o {
                match key.as_str() {
                    "startup_timeout_sec"
                    | "startup_timeout_ms"
                    | "tool_timeout_sec"
                    | "enabled"
                    | "required"
                    | "name" => {}
                    "command" | "args" | "env" | "env_vars" if stdio => {}
                    "url" | "env_http_headers" if !stdio => {}
                    "bearer_token" | "bearer_token_env_var" => bearer = true,
                    "http_headers" => {
                        literal |= value.as_object().is_none_or(|m| !m.is_empty());
                    }
                    _ => option = true,
                }
            }
            if option {
                return Err("option");
            }
            if bearer {
                return Err("bearer_token");
            }
            if literal {
                return Err("literal_header");
            }
            let mut d = Draft {
                stdio,
                ..Draft::default()
            };
            if stdio {
                d.command = Some(
                    o.get("command")
                        .and_then(Value::as_str)
                        .ok_or("invalid")?
                        .into(),
                );
                d.args = strings(o.get("args"))?;
                for (key, _) in string_map(o.get("env"))? {
                    if !model::env_name(&key) {
                        return Err("env_name");
                    }
                    d.setup.insert(key.clone());
                    d.env.insert(key);
                }
                for key in strings(o.get("env_vars"))? {
                    if !model::env_name(&key) {
                        return Err("env_name");
                    }
                    d.env.insert(key);
                }
            } else {
                d.url = Some(
                    o.get("url")
                        .and_then(Value::as_str)
                        .ok_or("invalid")?
                        .into(),
                );
                for (header, var) in string_map(o.get("env_http_headers"))? {
                    if !model::env_name(&var) {
                        return Err("env_name");
                    }
                    d.headers.push((header, var));
                }
            }
            Ok(d)
        })();
        (class, draft)
    }

    /// The stage 07 URL shape: https, an authority, and path exactly `/mcp` or
    /// `/sse` once any query or fragment is removed. A mismatch is `url`.
    /// URLs that carry `@` or `%` pass here, so the stage 07 check reports
    /// them, and any query or fragment, as `secret_literal`.
    fn url_shape(url: &str) -> bool {
        let Some(rest) = url.strip_prefix("https://") else {
            return false;
        };
        if rest.contains(['@', '%']) {
            return true;
        }
        let rest = rest.split(['?', '#']).next().unwrap_or_default();
        let Some(slash) = rest.find('/') else {
            return false;
        };
        let (authority, path) = rest.split_at(slash);
        !authority.is_empty() && (path == "/mcp" || path == "/sse")
    }

    /// Validates a draft with the stage 07 rules.
    fn finish(d: &Draft) -> Result<Transport, &'static str> {
        if d.env.len() > model::MAX_REFS || d.headers.len() > model::MAX_REFS {
            return Err("too_many_refs");
        }
        if d.stdio {
            let command = d.command.as_deref().ok_or("invalid")?;
            if !Path::new(command).is_absolute() {
                return Err("command_path");
            }
            let unique: BTreeSet<_> = d.args.iter().collect();
            if unique.len() != d.args.len()
                || d.args
                    .iter()
                    .any(|a| !model::ALLOWED_ARGS.contains(&a.as_str()))
            {
                return Err("args");
            }
            let env: Vec<_> = d.env.iter().cloned().collect();
            let transport =
                model::transport(Some(command), &d.args, &env, None, &[]).map_err(|e| match e {
                    model::InputError::SecretLiteral => "secret_literal",
                    model::InputError::TooLarge => "too_many_refs",
                    model::InputError::SecretReference => "env_name",
                    _ => "command_path",
                })?;
            model::command_exists(command).map_err(|_| "command_path")?;
            Ok(transport)
        } else {
            let mut seen = BTreeSet::new();
            for (header, _) in &d.headers {
                if !model::header_name(header) || !seen.insert(header.to_ascii_lowercase()) {
                    return Err("invalid");
                }
            }
            let refs: Vec<_> = d.headers.iter().map(|(h, v)| format!("{h}={v}")).collect();
            let url = d.url.as_deref().ok_or("invalid")?;
            if !url_shape(url) {
                return Err("url");
            }
            model::transport(None, &[], &[], Some(url), &refs).map_err(|e| match e {
                model::InputError::SecretLiteral => "secret_literal",
                model::InputError::TooLarge => "too_many_refs",
                model::InputError::SecretReference => "literal_header",
                _ => "url",
            })
        }
    }

    fn scan_mcp(
        id: &str,
        index: usize,
        provider: Provider,
        kind: &'static str,
        location: Home,
        items: &mut Vec<Item>,
    ) -> Source {
        let source = |path: PathBuf, state, reason| Source {
            id: id.into(),
            provider: Some(provider),
            kind: Some(kind),
            path,
            state,
            reason,
        };
        let path = match location {
            Home::Refused(path, reason) => return source(path, "refused", Some(reason)),
            Home::Absent(path) | Home::Ok(path) => path,
        };
        let servers = match read_config(&path).and_then(|b| b.map(|b| parse(kind, b)).transpose()) {
            Ok(None) => return source(path, "absent", None),
            Ok(Some(servers)) => servers,
            Err(reason) => return source(path, "refused", Some(reason)),
        };
        let mut found = Vec::new();
        for (key, value) in servers {
            let name = model::server_name(&key.to_ascii_lowercase()).ok();
            let (class, draft) = if kind == "codex_config" {
                codex_draft(&value)
            } else {
                claude_draft(&value)
            };
            drop(value);
            let (reason, payload) = match draft.and_then(|d| finish(&d).map(|t| (d, t))) {
                Ok((d, transport)) => (
                    None,
                    Payload::Mcp {
                        class,
                        header_refs: d.headers.iter().map(|(h, _)| h.clone()).collect(),
                        env_refs: d.env.into_iter().collect(),
                        setup: d.setup.into_iter().collect(),
                        transport: Some(transport),
                    },
                ),
                Err(reason) => (
                    Some(reason),
                    Payload::Mcp {
                        class,
                        transport: None,
                        env_refs: vec![],
                        header_refs: vec![],
                        setup: vec![],
                    },
                ),
            };
            found.push((std::ffi::OsString::from(key), name, reason, payload));
        }
        let start = items.len();
        collect(id, index, found, None, items);
        // Opaque (unusable-name or colliding) items report no transport or references.
        for item in &mut items[start..] {
            if item.name.is_none() {
                item.payload = Payload::Mcp {
                    class: None,
                    transport: None,
                    env_refs: vec![],
                    header_refs: vec![],
                    setup: vec![],
                };
            }
        }
        source(path, "ok", None)
    }

    fn scan(registry: &Registry, request: &Request, env: Env) -> Result<Scan, Error> {
        let root = registry.root();
        let (data, guard) = store::snapshot(root, registry.expected)?;
        let homes = homes(root, &data, env);
        let user = user_home(env);
        let mut items = Vec::new();
        let mut sources = Vec::new();
        let home = |p: Provider| match homes
            .iter()
            .find(|(q, ..)| *q == p)
            .map(|(_, h, _)| h)
            .unwrap_or(&Home::Refused(PathBuf::new(), "unsafe_path"))
        {
            Home::Ok(path) => Home::Ok(path.clone()),
            Home::Absent(path) => Home::Absent(path.clone()),
            Home::Refused(path, reason) => Home::Refused(path.clone(), reason),
        };
        match request.kind {
            Kind::Skills => {
                let mut budget = MAX_SCAN_BYTES;
                let want: Option<BTreeSet<String>> =
                    (!request.scan).then(|| request.ids.iter().cloned().collect());
                sources.push(scan_skills(
                    "claude",
                    0,
                    home(Provider::Claude).join("skills"),
                    root,
                    Some(Provider::Claude),
                    &mut items,
                    &mut budget,
                    want.as_ref(),
                ));
                sources.push(scan_skills(
                    "codex",
                    1,
                    home(Provider::Codex).join("skills"),
                    root,
                    Some(Provider::Codex),
                    &mut items,
                    &mut budget,
                    want.as_ref(),
                ));
                let agents = match &user {
                    Some(h) => Home::Ok(h.join(".agents").join("skills")),
                    None => Home::Refused(PathBuf::new(), "unsafe_path"),
                };
                sources.push(scan_skills(
                    "agents",
                    2,
                    agents,
                    root,
                    None,
                    &mut items,
                    &mut budget,
                    want.as_ref(),
                ));
                let (_, catalog) = skills::catalog_entries(root, &data)?;
                for item in &mut items {
                    if let (Some(name), Payload::Skill(package)) = (&item.name, &item.payload) {
                        item.state = match catalog.iter().find(|(n, _)| n == name) {
                            None => "new",
                            Some((_, Some(d))) if *d == package.sha256 => "imported",
                            Some(_) => "changed",
                        };
                    }
                }
            }
            Kind::Mcp => {
                let claude = home(Provider::Claude);
                let from_env = homes
                    .iter()
                    .any(|(p, _, env)| *p == Provider::Claude && *env);
                // `CLAUDE_CONFIG_DIR` moves `.claude.json` into that directory.
                let file = match (&claude, &user) {
                    (Home::Refused(p, r), _) => Home::Refused(p.join(".claude.json"), r),
                    _ if from_env => Home::Ok(claude.path().join(".claude.json")),
                    (_, Some(h)) => Home::Ok(h.join(".claude.json")),
                    (_, None) => Home::Refused(PathBuf::new(), "unsafe_path"),
                };
                sources.push(scan_mcp(
                    "claude",
                    0,
                    Provider::Claude,
                    "claude_user",
                    file,
                    &mut items,
                ));
                let codex = match home(Provider::Codex) {
                    Home::Absent(p) => Home::Absent(p.join("config.toml")),
                    other => other.join("config.toml"),
                };
                sources.push(scan_mcp(
                    "codex",
                    1,
                    Provider::Codex,
                    "codex_config",
                    codex,
                    &mut items,
                ));
                for (n, dir) in request.projects.iter().enumerate() {
                    // `/w/app/` and `/w/app` are one project.
                    let dir: PathBuf = dir.components().collect();
                    let id = format!(
                        "project-{}",
                        &digest_hex(&[dir.as_os_str().as_bytes()])[..12]
                    );
                    sources.push(scan_mcp(
                        &id,
                        2 + n,
                        Provider::Claude,
                        "claude_project",
                        Home::Ok(dir.join(".mcp.json")),
                        &mut items,
                    ));
                }
                let (_, catalog) = mcp::catalog_entries(root, &data)?;
                for item in &mut items {
                    if let (
                        Some(name),
                        Payload::Mcp {
                            transport: Some(t), ..
                        },
                    ) = (&item.name, &item.payload)
                    {
                        item.state = match catalog.iter().find(|s| &s.name == name) {
                            None => "new",
                            Some(s) if &s.transport == t => "imported",
                            Some(_) => "changed",
                        };
                    }
                }
            }
        }
        drop(guard);
        items.sort_by(|a, b| a.order.cmp(&b.order));
        Ok(Scan {
            revision: data.revision,
            sources,
            items,
        })
    }

    fn scan_json(kind: Kind, scan: &Scan) -> Value {
        let sources: Vec<_> = scan
            .sources
            .iter()
            .map(|s| {
                let mut v = json!({"id":s.id,"provider":s.provider,"path":s.path.to_string_lossy(),"state":s.state,"reason":s.reason});
                if kind == Kind::Mcp {
                    v["kind"] = json!(s.kind);
                }
                v
            })
            .collect();
        let items: Vec<_> = scan
            .items
            .iter()
            .map(|i| {
                let base = json!({"id":i.id,"source":i.source,"name":i.name,"state":i.state,"reason":i.reason});
                let mut v = base;
                match &i.payload {
                    Payload::Skill(p) => {
                        let (files, bytes, skipped) = p.stats();
                        v["sha256"] = json!(p.sha256);
                        v["files"] = json!(files);
                        v["bytes"] = json!(bytes);
                        v["skipped_entries"] = json!(skipped);
                        v["hidden_entry"] = Value::Null;
                    }
                    Payload::None | Payload::Hidden(_) => {
                        v["sha256"] = Value::Null;
                        v["files"] = Value::Null;
                        v["bytes"] = Value::Null;
                        v["skipped_entries"] = Value::Null;
                        v["hidden_entry"] = match &i.payload {
                            Payload::Hidden(name) => json!(name),
                            _ => Value::Null,
                        };
                    }
                    Payload::Mcp { class, env_refs, header_refs, setup, .. } => {
                        v["transport"] = json!(class);
                        v["needs_setup"] = json!(!setup.is_empty());
                        v["env_refs"] = json!(env_refs);
                        v["header_refs"] = json!(header_refs);
                        v["setup"] = json!(setup);
                    }
                }
                v
            })
            .collect();
        json!({"sources":sources,"items":items})
    }

    fn same(a: &Payload, b: &Payload) -> bool {
        match (a, b) {
            (Payload::Skill(x), Payload::Skill(y)) => x.sha256 == y.sha256,
            (Payload::Mcp { transport: x, .. }, Payload::Mcp { transport: y, .. }) => x == y,
            _ => false,
        }
    }

    pub(super) fn run(registry: &Registry, request: &Request) -> Result<Outcome, Error> {
        run_with(registry, request, &crate::provider::default_home::unix::env)
    }

    fn run_with(registry: &Registry, request: &Request, env: Env) -> Result<Outcome, Error> {
        let scan = scan(registry, request, env)?;
        registry.observed.set(Some(scan.revision));
        if request.scan {
            let paths = scan
                .items
                .iter()
                .filter_map(|i| Some((i.id.clone(), i.display.clone()?)))
                .collect();
            return Ok(Outcome {
                data: scan_json(request.kind, &scan),
                paths,
            });
        }
        // Check every selected ID before the first write.
        let mut chosen: Vec<&Item> = Vec::new();
        for id in &request.ids {
            let Some(item) = scan.items.iter().find(|i| &i.id == id) else {
                let source = id.split_once(':').map(|(s, _)| s).unwrap_or_default();
                if scan
                    .sources
                    .iter()
                    .any(|s| s.id == source && s.state == "refused")
                {
                    return Err(Error::ImportUnsupported);
                }
                return Err(Error::ImportNotFound);
            };
            match item.state {
                "unsupported" => return Err(Error::ImportUnsupported),
                "changed" => return Err(Error::ImportChanged),
                _ => {}
            }
            if chosen
                .iter()
                .any(|c| c.name == item.name && !same(&c.payload, &item.payload))
            {
                return Err(Error::ImportDuplicate);
            }
            chosen.push(item);
        }
        let mut revision = scan.revision;
        let mut imported = Vec::new();
        let mut unchanged = Vec::new();
        let mut done = BTreeSet::new();
        for item in chosen {
            let name = item.name.as_ref().ok_or(Error::ImportUnsupported)?;
            let entry = |extra: Value| {
                let mut v = json!({"id":item.id,"name":name});
                if let Value::Object(extra) = extra {
                    v.as_object_mut().unwrap().extend(extra);
                }
                v
            };
            if item.state == "imported" || done.contains(name) {
                unchanged.push(json!({"id":item.id,"name":name}));
                continue;
            }
            let step = Registry::at(registry.root().to_path_buf())?.expecting(Some(revision));
            let (changed, extra) = match &item.payload {
                Payload::Skill(package) => {
                    let (changed, next) = recovery(
                        registry.root(),
                        skills::catalog_import(&step, name, package.clone(), None),
                    )?;
                    revision = next;
                    (changed, json!({"sha256":package.sha256}))
                }
                Payload::Mcp {
                    transport: Some(transport),
                    setup,
                    ..
                } => {
                    let (changed, next) = recovery(
                        registry.root(),
                        mcp::catalog_apply(&step, name, transport.clone(), None),
                    )?;
                    revision = next;
                    (
                        changed,
                        json!({"needs_setup":!setup.is_empty(),"setup":setup}),
                    )
                }
                _ => return Err(Error::ImportUnsupported),
            };
            registry.observed.set(Some(revision));
            #[cfg(test)]
            tests::between_items(registry.root());
            done.insert(name.clone());
            if changed {
                imported.push(entry(extra));
            } else {
                unchanged.push(json!({"id":item.id,"name":name}));
            }
        }
        Ok(Outcome {
            data: json!({"imported":imported,"unchanged":unchanged}),
            paths: BTreeMap::new(),
        })
    }

    /// An I/O failure after a journal was published needs explicit recovery.
    fn recovery<T>(root: &Path, result: Result<T, Error>) -> Result<T, Error> {
        result.map_err(|error| {
            if matches!(error, Error::Io { .. }) && crate::share::pending(root) {
                Error::RecoveryRequired
            } else {
                error
            }
        })
    }

    #[cfg(test)]
    pub(super) mod tests {
        use super::*;
        use std::{cell::RefCell, fs::DirBuilder, os::unix::fs::DirBuilderExt};

        type Hook = Box<dyn FnMut(&Path)>;
        thread_local! {
            static BETWEEN: RefCell<Option<Hook>> = RefCell::new(None);
        }
        /// Runs after each committed import item.
        pub(in crate::registry) fn between_items(root: &Path) {
            BETWEEN.with(|hook| {
                if let Some(hook) = hook.borrow_mut().as_mut() {
                    hook(root);
                }
            });
        }

        fn temp() -> tempfile::TempDir {
            use std::os::unix::fs::PermissionsExt;
            let parent = std::env::var_os("LARPCC_TEST_PARENT")
                .map(PathBuf::from)
                .unwrap_or_else(|| PathBuf::from(env!("CARGO_MANIFEST_DIR")));
            tempfile::Builder::new()
                .prefix("stage26-")
                .permissions(fs::Permissions::from_mode(0o700))
                .tempdir_in(parent)
                .unwrap()
        }
        fn dir(path: &Path) {
            DirBuilder::new().mode(0o700).create(path).unwrap();
        }
        fn file(path: &Path, bytes: &[u8]) {
            use std::io::Write;
            fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(path)
                .unwrap()
                .write_all(bytes)
                .unwrap();
        }
        fn fake_env(base: &Path) -> impl Fn(&str) -> Option<std::ffi::OsString> + '_ {
            claude_env(base, Some(base.join("claude")))
        }
        fn claude_env(
            base: &Path,
            claude: Option<PathBuf>,
        ) -> impl Fn(&str) -> Option<std::ffi::OsString> + '_ {
            move |key| match key {
                "HOME" => Some(base.join("home").into()),
                "CLAUDE_CONFIG_DIR" => claude.clone().map(Into::into),
                "CODEX_HOME" => Some(base.join("codex").into()),
                _ => None,
            }
        }

        #[test]
        fn stage26_package_cause_budget_counts_every_entry() {
            use std::os::unix::fs::PermissionsExt;
            let t = temp();
            let skill = t.path().join("skill");
            dir(&skill);
            dir(&skill.join("a"));
            file(&skill.join("a/loose.md"), b"x");
            fs::set_permissions(skill.join("a/loose.md"), fs::Permissions::from_mode(0o664))
                .unwrap();
            // Listing the skill spends the only entry; `a` is never examined.
            assert_eq!(package_cause_within(&skill, 1), ("unsafe_path", None));
            assert_eq!(package_cause_within(&skill, 2).0, "unsafe_path");
            assert_eq!(package_cause_within(&skill, 3).0, "writable_by_others");
            assert_eq!(package_cause(&skill).0, "writable_by_others");
        }

        #[test]
        fn stage26_unprintable_paths_are_never_printed() {
            use super::super::{UNPRINTABLE, human, reason_hint};
            for bad in ["/h\x1b]0;x\x07/a", "/h\nb", "/h\u{e9}"] {
                for reason in ["writable_by_others", "not_owned", "acl"] {
                    let hint = reason_hint(reason, bad).unwrap();
                    assert!(hint.ends_with(&format!(". Path: {UNPRINTABLE}")), "{hint}");
                    assert!(!hint.contains("chmod") && !hint.contains("chown"), "{hint}");
                }
                let data = serde_json::json!({
                    "sources": [{"id": "agents", "path": bad, "state": "refused", "reason": "writable_by_others"}],
                    "items": [{"id": "agents:x", "source": "agents", "name": "x", "state": "unsupported",
                               "reason": "writable_by_others", "files": null, "hidden_entry": null}],
                });
                let paths = [("agents:x".to_owned(), format!("{bad}/x"))].into();
                let out = human(&data, &paths);
                assert!(
                    out.bytes()
                        .all(|b| b == b'\n' || (0x20..=0x7e).contains(&b)),
                    "{out:?}"
                );
                assert_eq!(out.matches(UNPRINTABLE).count(), 3, "{out}");
                assert_eq!(out.lines().count(), 4, "{out}");
            }
        }

        #[test]
        fn stage26_fix_commands_quote_paths() {
            assert_eq!(super::super::quote("/a b/it's"), r"'/a b/it'\''s'");
            let hint = super::super::reason_hint("not_owned", "/Users/a b/it's").unwrap();
            assert!(
                hint.ends_with(r#"sudo chown -R "$(id -un)" '/Users/a b/it'\''s'"#),
                "{hint}"
            );
            for reason in ["writable_by_others", "acl"] {
                let hint = super::super::reason_hint(reason, "/x y").unwrap();
                assert!(hint.contains(" '/x y'"), "{hint}");
            }
        }

        #[test]
        fn stage26_url_shape() {
            for (url, shaped) in [
                ("https://h.example/mcp", true),
                ("https://h.example:8443/sse", true),
                ("https://h.example/mcp?token=x", true),
                ("https://h.example/mcp#x", true),
                ("https://u:p@h.example/mcp", true),
                ("https://h.example/m%63p", true),
                ("https://h.example/v1/mcp", false),
                ("https://h.example/v1/mcp?x=1", false),
                ("https://h.example", false),
                ("https:///mcp", false),
                ("http://h.example/mcp", false),
            ] {
                assert_eq!(url_shape(url), shaped, "{url}");
            }
        }

        #[test]
        fn stage26_claude_json_follows_claude_config_dir() {
            let t = temp();
            let home = t.path().join("home");
            dir(&home);
            dir(&home.join(".claude"));
            let server = |name: &str| {
                serde_json::json!({"mcpServers": {name: {"type": "http", "url": "https://x.example.invalid/mcp"}}})
                    .to_string()
            };
            file(&home.join(".claude.json"), server("in-home").as_bytes());
            file(
                &home.join(".claude/.claude.json"),
                server("in-config-dir").as_bytes(),
            );
            let request = Request {
                kind: Kind::Mcp,
                scan: true,
                ids: vec![],
                projects: vec![],
            };
            for (claude, path, name) in [
                (None, home.join(".claude.json"), "claude:in-home"),
                (
                    Some(home.join(".claude")),
                    home.join(".claude/.claude.json"),
                    "claude:in-config-dir",
                ),
            ] {
                let env = claude_env(t.path(), claude);
                let registry = Registry::at(t.path().join("root")).unwrap();
                let scan = run_with(&registry, &request, &env).unwrap().data;
                assert_eq!(scan["sources"][0]["path"], path.to_str().unwrap());
                assert_eq!(scan["sources"][0]["state"], "ok");
                let ids: Vec<_> = scan["items"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .filter(|i| i["source"] == "claude")
                    .map(|i| i["id"].clone())
                    .collect();
                assert_eq!(ids, [name]);
            }
        }

        #[test]
        fn stage26_scan_budget_stops_reading_packages() {
            let t = temp();
            let skills = t.path().join("skills");
            dir(&skills);
            for name in ["a", "b", "c"] {
                dir(&skills.join(name));
                file(&skills.join(name).join("SKILL.md"), &[b'x'; 10]);
            }
            let mut items = Vec::new();
            let mut budget = 15;
            let source = scan_skills(
                "agents",
                2,
                Home::Ok(skills.clone()),
                &t.path().join("root"),
                None,
                &mut items,
                &mut budget,
                None,
            );
            assert_eq!(source.state, "ok");
            let reasons: Vec<_> = items.iter().map(|i| (i.id.as_str(), i.reason)).collect();
            assert_eq!(
                reasons,
                [
                    ("agents:a", None),
                    ("agents:b", Some("too_large")),
                    ("agents:c", Some("too_large"))
                ]
            );
            // Only the selected IDs are read during an import.
            let mut items = Vec::new();
            let mut budget = MAX_SCAN_BYTES;
            let want: BTreeSet<String> = ["agents:b".to_owned()].into();
            scan_skills(
                "agents",
                2,
                Home::Ok(skills),
                &t.path().join("root"),
                None,
                &mut items,
                &mut budget,
                Some(&want),
            );
            let read: Vec<_> = items
                .iter()
                .filter(|i| matches!(i.payload, Payload::Skill(_)))
                .map(|i| i.id.as_str())
                .collect();
            assert_eq!(read, ["agents:b"]);
            assert_eq!(budget, MAX_SCAN_BYTES - 10);
        }

        #[test]
        fn stage26_concurrent_write_between_items_stops_with_conflict() {
            let t = temp();
            for d in ["home", "claude", "codex"] {
                dir(&t.path().join(d));
            }
            let servers = serde_json::json!({"mcpServers": {
                "alpha": {"type": "http", "url": "https://alpha.example.invalid/mcp"},
                "beta": {"type": "http", "url": "https://beta.example.invalid/mcp"},
            }});
            file(
                &t.path().join("claude/.claude.json"),
                servers.to_string().as_bytes(),
            );
            let registry = Registry::at(t.path().join("root")).unwrap();
            let request = Request {
                kind: Kind::Mcp,
                scan: false,
                ids: vec!["claude:alpha".into(), "claude:beta".into()],
                projects: vec![],
            };
            BETWEEN.with(|hook| {
                *hook.borrow_mut() = Some(Box::new(|root: &Path| {
                    Registry::at(root.to_path_buf())
                        .unwrap()
                        .mcp(crate::share::mcp::cli::McpAction::Add {
                            name: "other".into(),
                            command: None,
                            args: vec![],
                            env_refs: vec![],
                            url: Some("https://other.example.invalid/mcp".into()),
                            header_refs: vec![],
                        })
                        .unwrap();
                }));
            });
            let env = fake_env(t.path());
            let result = run_with(&registry, &request, &env);
            BETWEEN.with(|hook| *hook.borrow_mut() = None);
            assert!(matches!(result, Err(Error::Conflict)), "{result:?}");
            // The first item stays imported; a re-scan shows it.
            let rescan = Request {
                kind: Kind::Mcp,
                scan: true,
                ids: vec![],
                projects: vec![],
            };
            let scan = run_with(&Registry::at(t.path().join("root")).unwrap(), &rescan, &env)
                .unwrap()
                .data;
            let state = |id: &str| {
                scan["items"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .find(|i| i["id"] == id)
                    .unwrap()["state"]
                    .clone()
            };
            assert_eq!(state("claude:alpha"), "imported");
            assert_eq!(state("claude:beta"), "new");
        }
    }
}
