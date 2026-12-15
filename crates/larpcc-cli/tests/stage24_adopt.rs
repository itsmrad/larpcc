//! Stage 24: adopting existing default homes. Synthetic homes only: the fixture
//! points HOME, CLAUDE_CONFIG_DIR and CODEX_HOME at temp dirs holding sentinel
//! credential-named files, and every test proves those stay byte-identical.
#![cfg(unix)]
mod common;
use common::Fixture;
use serde_json::Value;
use std::{fs, os::unix::fs::PermissionsExt, path::PathBuf};

fn json(f: &Fixture, args: &[&str], code: i32) -> Value {
    let mut args = args.to_vec();
    args.push("--json");
    f.larp_json(&args, code)
}

fn homes(f: &Fixture) -> [PathBuf; 2] {
    [f.temp.path().join("claude"), f.temp.path().join("codex")]
}

/// Lock the synthetic homes so that any listing or read inside them would fail.
fn seal(f: &Fixture, mode: u32) {
    for home in homes(f) {
        fs::set_permissions(&home, fs::Permissions::from_mode(mode)).unwrap();
    }
}

/// Restores the homes on panic so the temp fixture can still be removed.
struct Sealed<'a>(&'a Fixture);
impl Drop for Sealed<'_> {
    fn drop(&mut self) {
        for home in homes(self.0) {
            let _ = fs::set_permissions(&home, fs::Permissions::from_mode(0o700));
        }
    }
}

type Snapshot = std::collections::BTreeMap<PathBuf, (u64, Vec<u8>, u32)>;

/// Byte, size and mode equality of everything outside the data root, reporting paths only.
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

#[test]
fn stage24_detect_and_adopt_are_stat_only() {
    let f = Fixture::new();
    f.install_larp();
    let before = f.outside_snapshot();
    seal(&f, 0o000);
    let _sealed = Sealed(&f);

    let detect = json(&f, &["cc", "provider", "detect"], 0);
    let rows = detect["data"]["default_homes"].as_array().unwrap();
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0]["provider"], "claude");
    assert_eq!(rows[0]["source"], "env");
    assert_eq!(rows[0]["present"], true);
    assert_eq!(rows[0]["config_present"], true);
    assert_eq!(rows[0]["account"], "unknown");
    assert_eq!(rows[0]["adopted"], false);
    assert_eq!(rows[1]["provider"], "codex");
    assert_eq!(rows[1]["config_present"], Value::Null);
    assert_eq!(
        rows[1]["path"],
        f.temp.path().join("codex").to_str().unwrap()
    );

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

    let again = json(&f, &["cc", "profile", "adopt", "--all-detected"], 0);
    assert_eq!(again["data"]["adopted"], serde_json::json!([]));
    assert_eq!(again["data"]["skipped"][0]["reason"], "already_adopted");
    let conflict = json(&f, &["cc", "profile", "adopt", "codex"], 1);
    assert_eq!(conflict["error"]["code"], "conflict");

    let detect = json(&f, &["cc", "provider", "detect", "--provider", "codex"], 0);
    let rows = detect["data"]["default_homes"].as_array().unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0]["adopted"], true);
    assert_eq!(rows[0]["profile"]["name"], "codex-default");

    seal(&f, 0o700);
    unchanged(&before, &f.outside_snapshot());
}

#[test]
fn stage24_external_profiles_are_untouchable() {
    let f = Fixture::new();
    json(
        &f,
        &["cc", "profile", "add", "codex-45", "--provider", "codex"],
        0,
    );
    json(&f, &["cc", "profile", "adopt", "claude"], 0);
    let before = f.outside_snapshot();
    seal(&f, 0o000);
    let _sealed = Sealed(&f);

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
        &["cc", "profile", "plan-label", "claude-default", "Max"],
        &["cc", "skills", "enable", "shared", "claude-default"],
        &["cc", "mcp", "enable", "files", "claude-default"],
        &["cc", "alias", "add", "mine", "claude-default"],
        &["cc", "doctor", "claude-default"],
        &["cc", "status", "claude-default", "--no-account"],
    ] {
        let envelope = json(&f, args, 1);
        assert_eq!(envelope["error"]["code"], "external_profile", "{args:?}");
    }
    let run = f.run(&["cc", "run", "claude-default"], 1);
    assert!(common::stderr(&run).contains("adopted external profile"));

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
    let detect = json(&f, &["cc", "provider", "detect", "--provider", "claude"], 0);
    assert_eq!(detect["data"]["default_homes"][0]["adopted"], false);

    seal(&f, 0o700);
    unchanged(&before, &f.outside_snapshot());
}

#[test]
fn stage24_missing_default_home_is_not_adopted() {
    let f = Fixture::new();
    let missing = f.temp.path().join("absent");
    let output = common::exec(
        {
            let mut cmd = f.command_for(
                &f.install_larp(),
                &["cc", "profile", "adopt", "codex", "--json"],
            );
            cmd.env("CODEX_HOME", &missing);
            cmd
        },
        1,
    );
    assert_eq!(common::envelope(&output)["error"]["code"], "not_found");
    let output = common::exec(
        {
            let mut cmd = f.command_for(
                &f.install_larp(),
                &["cc", "profile", "adopt", "--all-detected", "--json"],
            );
            cmd.env("CODEX_HOME", &missing);
            cmd
        },
        0,
    );
    let data = &common::envelope(&output)["data"];
    assert_eq!(data["adopted"][0]["provider"], "claude");
    assert_eq!(data["skipped"][0]["reason"], "not_present");
    assert!(!missing.exists());
}
