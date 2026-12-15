//! Stage 24: adopting existing default homes. Synthetic homes only: the fixture
//! points HOME, CLAUDE_CONFIG_DIR and CODEX_HOME at temp dirs. Credential-named
//! sentinels are FIFOs (a blocking open would hang), the homes are sealed 0o000
//! while larp runs, and bytes, size, mode and mtime outside the data root must
//! stay unchanged.
#![cfg(unix)]
mod common;
use common::Fixture;
use serde_json::Value;
use std::{
    collections::BTreeMap,
    ffi::OsStr,
    fs,
    os::unix::fs::{MetadataExt, PermissionsExt},
    path::{Path, PathBuf},
    process::Command,
    time::SystemTime,
};

fn homes(f: &Fixture) -> [PathBuf; 2] {
    [f.temp.path().join("claude"), f.temp.path().join("codex")]
}

fn root_user() -> bool {
    // SAFETY: geteuid takes no arguments and has no memory safety preconditions.
    unsafe { libc::geteuid() == 0 }
}

/// Replace the credential-named sentinels in both homes with FIFOs.
fn fifo_sentinels(f: &Fixture) {
    for home in homes(f) {
        for name in [".credentials.json", "auth.json"] {
            let path = home.join(name);
            fs::remove_file(&path).unwrap();
            let c = std::ffi::CString::new(path.as_os_str().as_encoded_bytes()).unwrap();
            // SAFETY: `c` is a valid NUL-terminated path for the duration of the call.
            assert_eq!(unsafe { libc::mkfifo(c.as_ptr(), 0o600) }, 0);
        }
    }
}

type Snapshot = BTreeMap<PathBuf, (u64, Vec<u8>, u32, SystemTime)>;

/// Everything outside the data root and the installed larp: size, bytes of
/// regular files, mode and mtime. FIFOs are never opened.
fn snapshot(f: &Fixture) -> Snapshot {
    fn walk(path: &Path, skip: &[PathBuf], out: &mut Snapshot) {
        for entry in fs::read_dir(path).unwrap() {
            let path = entry.unwrap().path();
            if skip.contains(&path) {
                continue;
            }
            let meta = fs::symlink_metadata(&path).unwrap();
            let bytes = if meta.is_file() {
                fs::read(&path).unwrap()
            } else {
                vec![]
            };
            out.insert(
                path.clone(),
                (meta.len(), bytes, meta.mode(), meta.modified().unwrap()),
            );
            if meta.is_dir() {
                walk(&path, skip, out);
            }
        }
    }
    let mut out = BTreeMap::new();
    let skip = [f.root.clone(), f.temp.path().join("install")];
    walk(f.temp.path(), &skip, &mut out);
    out
}

fn unchanged(before: &Snapshot, after: &Snapshot) {
    let changed: Vec<_> = before
        .keys()
        .chain(after.keys())
        .filter(|k| before.get(*k) != after.get(*k))
        .collect();
    assert!(
        changed.is_empty(),
        "changed outside the data root: {changed:?}"
    );
}

/// Seals both homes so any listing or open inside them fails; restores on drop.
struct Sealed<'a>(&'a Fixture);
impl<'a> Sealed<'a> {
    fn new(f: &'a Fixture) -> Self {
        for home in homes(f) {
            fs::set_permissions(&home, fs::Permissions::from_mode(0o000)).unwrap();
        }
        Self(f)
    }
}
impl Drop for Sealed<'_> {
    fn drop(&mut self) {
        for home in homes(self.0) {
            let _ = fs::set_permissions(&home, fs::Permissions::from_mode(0o700));
        }
    }
}

/// A prepared fixture: larp installed, FIFO sentinels, and the baseline snapshot.
fn prepared() -> (Fixture, Snapshot) {
    let f = Fixture::new();
    f.install_larp();
    fifo_sentinels(&f);
    let before = snapshot(&f);
    (f, before)
}

/// JSON request with env overrides (`None` removes the variable).
fn request(f: &Fixture, args: &[&str], env: &[(&str, Option<&OsStr>)], code: i32) -> Value {
    let mut command: Command = f.command_for(&f.install_larp(), args);
    for (key, value) in env {
        match value {
            Some(value) => command.env(key, value),
            None => command.env_remove(key),
        };
    }
    let value = common::envelope(&common::exec(command, code));
    assert_eq!(value["ok"], code == 0, "{args:?}: {value}");
    value
}

fn json(f: &Fixture, args: &[&str], code: i32) -> Value {
    let args: Vec<_> = args.iter().copied().chain(["--json"]).collect();
    request(f, &args, &[], code)
}

fn detect(f: &Fixture, env: &[(&str, Option<&OsStr>)]) -> Vec<Value> {
    request(f, &["cc", "provider", "detect", "--json"], env, 0)["data"]["default_homes"]
        .as_array()
        .unwrap()
        .clone()
}

#[test]
fn stage24_detect_and_adopt_are_stat_only() {
    let (f, before) = prepared();
    let sealed = (!root_user()).then(|| Sealed::new(&f));

    let rows = detect(&f, &[]);
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0]["provider"], "claude");
    assert_eq!(rows[0]["source"], "env");
    assert_eq!(rows[0]["present"], true);
    assert_eq!(rows[0]["owner_matches"], true);
    assert_eq!(rows[0]["config_present"], true);
    assert_eq!(rows[0]["account"], "unknown");
    assert_eq!(rows[0]["refusal"], Value::Null);
    assert_eq!(rows[0]["adopted"], false);
    assert_eq!(rows[0]["drifted"], false);
    assert_eq!(rows[1]["provider"], "codex");
    assert_eq!(rows[1]["config_present"], Value::Null);
    assert_eq!(rows[1]["path"], homes(&f)[1].to_str().unwrap());

    let adopted = json(&f, &["cc", "profile", "adopt", "--all-detected"], 0);
    assert_eq!(adopted["command"], "profile.adopt");
    let names: Vec<_> = adopted["data"]["adopted"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| (r["name"].as_str().unwrap(), r["home"].as_str().unwrap()))
        .collect();
    assert_eq!(
        names,
        [
            ("claude-default", "external"),
            ("codex-default", "external")
        ]
    );
    assert_eq!(adopted["data"]["skipped"], serde_json::json!([]));
    let registry: Value =
        serde_json::from_slice(&fs::read(f.root.join("registry.json")).unwrap()).unwrap();
    assert_eq!(registry["version"], 5);
    let claude = fs::metadata(&homes(&f)[0]).unwrap();
    assert_eq!(
        registry["external_profiles"][0]["home"],
        serde_json::json!({"path": homes(&f)[0], "dev": claude.dev(), "ino": claude.ino()})
    );

    let again = json(&f, &["cc", "profile", "adopt", "--all-detected"], 0);
    assert_eq!(again["data"]["adopted"], serde_json::json!([]));
    assert_eq!(again["data"]["skipped"][0]["reason"], "already_adopted");
    let conflict = json(&f, &["cc", "profile", "adopt", "codex"], 1);
    assert_eq!(conflict["error"]["code"], "conflict");

    let rows = detect(&f, &[]);
    assert_eq!(rows[1]["adopted"], true);
    assert_eq!(rows[1]["profile"]["name"], "codex-default");

    // Re-pointing the override at another directory drifts the record.
    let other = f.temp.path().join("app");
    let rows = detect(&f, &[("CLAUDE_CONFIG_DIR", Some(other.as_os_str()))]);
    assert_eq!(rows[0]["adopted"], false);
    assert_eq!(rows[0]["drifted"], true);
    assert_eq!(rows[0]["profile"]["name"], "claude-default");

    drop(sealed);
    unchanged(&before, &snapshot(&f));
}

#[test]
fn stage24_default_branch_without_overrides() {
    let (f, _) = prepared();
    let home = f.temp.path().join("home");
    common::create_directory(&home.join(".claude"));
    common::create_directory(&home.join(".codex"));
    let before = snapshot(&f);
    let unset = [("CLAUDE_CONFIG_DIR", None), ("CODEX_HOME", None)];
    let rows = detect(&f, &unset);
    for (row, leaf) in rows.iter().zip([".claude", ".codex"]) {
        assert_eq!(row["source"], "default");
        assert_eq!(row["present"], true);
        assert_eq!(row["refusal"], Value::Null);
        assert_eq!(row["path"], home.join(leaf).to_str().unwrap());
    }
    let adopted = request(
        &f,
        &["cc", "profile", "adopt", "claude", "--json"],
        &unset,
        0,
    );
    assert_eq!(adopted["data"]["adopted"][0]["name"], "claude-default");
    unchanged(&before, &snapshot(&f));
}

/// Stage 19's scan refuses as a whole (`forbidden_source`) when a provider home
/// is the data root, contains it, or is `$HOME`, because its exclusions would
/// cover the root or the search paths. Adoption still refuses on its own.
const DETECT_REFUSED: [bool; 6] = [false, true, true, true, false, false];

#[test]
fn stage24_overlapping_or_shared_homes_are_refused() {
    let (f, _) = prepared();
    json(
        &f,
        &["cc", "profile", "add", "codex-45", "--provider", "codex"],
        0,
    );
    let before = snapshot(&f);
    let inside = f.root.join("profiles/1/cli");
    let nested_root = homes(&f)[0].join("larp-data");
    let user_home = f.temp.path().join("home");
    let relative = OsStr::new("relative/codex");
    let claude_home = homes(&f)[0].clone();
    struct Case<'a> {
        env: &'a [(&'a str, Option<&'a OsStr>)],
        row: usize,
        refusal: &'a str,
        /// Detection's existing exclusion setup refuses to scan at all
        /// (`forbidden_source`) when a provider home overlaps the data root.
        detect_refused: bool,
        /// `--all-detected` fails outright: the registry would land in a home.
        all_fails: bool,
    }
    let cases = [
        Case {
            env: &[("CLAUDE_CONFIG_DIR", Some(inside.as_os_str()))],
            row: 0,
            refusal: "data_root_overlap",
            detect_refused: DETECT_REFUSED[0],
            all_fails: false,
        },
        Case {
            env: &[("CLAUDE_CONFIG_DIR", Some(f.root.as_os_str()))],
            row: 0,
            refusal: "data_root_overlap",
            detect_refused: DETECT_REFUSED[1],
            all_fails: true,
        },
        Case {
            env: &[("LARPCC_HOME", Some(nested_root.as_os_str()))],
            row: 0,
            refusal: "data_root_overlap",
            detect_refused: DETECT_REFUSED[2],
            all_fails: true,
        },
        Case {
            env: &[("CLAUDE_CONFIG_DIR", Some(user_home.as_os_str()))],
            row: 0,
            refusal: "home_dir",
            detect_refused: DETECT_REFUSED[3],
            all_fails: false,
        },
        Case {
            env: &[("CODEX_HOME", Some(claude_home.as_os_str()))],
            row: 1,
            refusal: "shared_home",
            detect_refused: DETECT_REFUSED[4],
            all_fails: false,
        },
        Case {
            env: &[("CODEX_HOME", Some(relative))],
            row: 1,
            refusal: "relative_env",
            detect_refused: DETECT_REFUSED[5],
            all_fails: false,
        },
    ];
    for Case {
        env,
        row: index,
        refusal,
        detect_refused,
        all_fails,
    } in cases
    {
        let provider = ["claude", "codex"][index];
        let detected = request(
            &f,
            &["cc", "provider", "detect", "--json"],
            env,
            i32::from(detect_refused),
        );
        if detect_refused {
            assert_eq!(detected["error"]["code"], "forbidden_source", "{env:?}");
        } else {
            let row = &detected["data"]["default_homes"][index];
            assert_eq!(row["refusal"], refusal, "{env:?}");
            assert_eq!(row["provider"], provider);
        }
        let error = request(&f, &["cc", "profile", "adopt", provider, "--json"], env, 1);
        assert_eq!(error["error"]["code"], "unsafe_home", "{env:?}");
        let all = request(
            &f,
            &["cc", "profile", "adopt", "--all-detected", "--json"],
            env,
            i32::from(all_fails),
        );
        if all_fails {
            assert_eq!(all["error"]["code"], "unsafe_home", "{env:?}");
            continue;
        }
        let skipped = all["data"]["skipped"].as_array().unwrap();
        assert!(
            skipped
                .iter()
                .any(|s| s["provider"] == provider && s["reason"] == refusal),
            "{env:?}: {all}"
        );
        // Undo any adoption of the other provider so the next case starts clean.
        for row in all["data"]["adopted"].as_array().unwrap() {
            let name = row["name"].as_str().unwrap();
            request(
                &f,
                &["cc", "profile", "forget", name, "--yes", "--json"],
                env,
                0,
            );
        }
    }
    let rows = detect(&f, &[("CODEX_HOME", Some(relative))]);
    assert_eq!(rows[1]["present"], false);
    assert_eq!(rows[1]["source"], "env");
    assert!(!nested_root.exists());
    unchanged(&before, &snapshot(&f));
}

#[test]
fn stage24_external_profiles_are_untouchable() {
    let (f, _) = prepared();
    json(
        &f,
        &["cc", "profile", "add", "codex-45", "--provider", "codex"],
        0,
    );
    json(&f, &["cc", "profile", "adopt", "claude"], 0);
    let before = snapshot(&f);
    let sealed = (!root_user()).then(|| Sealed::new(&f));

    for args in [
        &["cc", "profile", "delete", "claude-default", "--yes"][..],
        &["cc", "profile", "recover", "claude-default", "--yes"],
        &[
            "cc",
            "profile",
            "surface",
            "claude-default",
            "desktop",
            "on",
        ],
        &["cc", "profile", "show", "claude-default"],
        &["cc", "profile", "display-name", "claude-default", "Mine"],
        &["cc", "profile", "launch-args", "claude-default", "--clear"],
        &["cc", "profile", "plan-label", "claude-default", "Max"],
        &["cc", "skills", "enable", "shared", "claude-default"],
        &["cc", "skills", "disable", "shared", "claude-default"],
        &["cc", "mcp", "enable", "files", "claude-default"],
        &["cc", "mcp", "disable", "files", "claude-default"],
        &["cc", "alias", "add", "mine", "claude-default"],
        &["cc", "doctor", "claude-default"],
        &["cc", "status", "claude-default", "--no-account"],
        &["cc", "usage", "claude-default"],
        &[
            "cc",
            "settings",
            "usage",
            "mode",
            "local",
            "--profile",
            "claude-default",
        ],
        &["cc", "login", "claude-default", "--yes"],
        &["cc", "logout", "claude-default", "--yes"],
        &["cc", "app", "open", "claude-default"],
    ] {
        let envelope = json(&f, args, 1);
        assert_eq!(envelope["error"]["code"], "external_profile", "{args:?}");
    }
    let run = f.run(&["cc", "run", "claude-default"], 1);
    assert!(common::stderr(&run).contains("adopted external profile"));

    // Remote receivers refuse the same way.
    for args in [
        &["cc", "profile", "show", "claude-default"][..],
        &["cc", "status", "claude-default"],
        &["cc", "usage", "claude-default"],
    ] {
        let args: Vec<_> = ["--json", "--remote-request"]
            .into_iter()
            .chain(args.iter().copied())
            .collect();
        let envelope = request(&f, &args, &[], 1);
        assert_eq!(envelope["error"]["code"], "external_profile", "{args:?}");
    }

    // Whole-registry operations only walk managed profiles.
    for args in [
        &["cc", "profile", "migrate"][..],
        &["cc", "skills", "sync"],
        &["cc", "mcp", "sync"],
        &["cc", "mcp", "sync-all", "on"],
    ] {
        assert_eq!(json(&f, args, 0)["ok"], true, "{args:?}");
    }
    let list = json(&f, &["cc", "profile", "list"], 0);
    assert_eq!(list["data"]["profiles"].as_array().unwrap().len(), 1);

    // A managed profile may not take an external name.
    let taken = json(
        &f,
        &[
            "cc",
            "profile",
            "add",
            "claude-default",
            "--provider",
            "claude",
        ],
        1,
    );
    assert_eq!(taken["error"]["code"], "conflict");

    // Rename and forget change only the record.
    let renamed = json(
        &f,
        &["cc", "profile", "rename", "claude-default", "my-claude"],
        0,
    );
    assert_eq!(renamed["data"]["name"], "my-claude");
    let forgot = json(&f, &["cc", "profile", "forget", "my-claude", "--yes"], 0);
    assert_eq!(forgot["data"]["name"], "my-claude");
    let rows = detect(&f, &[]);
    assert_eq!(rows[0]["adopted"], false);
    assert_eq!(rows[0]["profile"], Value::Null);

    drop(sealed);
    unchanged(&before, &snapshot(&f));
}

#[test]
fn stage24_missing_default_home_is_not_adopted() {
    let (f, before) = prepared();
    let missing = f.temp.path().join("absent");
    let env = [("CODEX_HOME", Some(missing.as_os_str()))];
    let error = request(&f, &["cc", "profile", "adopt", "codex", "--json"], &env, 1);
    assert_eq!(error["error"]["code"], "not_found");
    let all = request(
        &f,
        &["cc", "profile", "adopt", "--all-detected", "--json"],
        &env,
        0,
    );
    assert_eq!(all["data"]["adopted"][0]["provider"], "claude");
    assert_eq!(all["data"]["skipped"][0]["reason"], "not_present");
    assert!(!missing.exists());
    unchanged(&before, &snapshot(&f));
}
