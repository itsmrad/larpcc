mod common;

use common::*;
use serde_json::{Value, json};
use std::{fs, process::Stdio};

fn setup() -> Fixture {
    let f = Fixture::new();
    f.profile(&["add", "work", "--provider", "codex"], 0);
    f
}

fn extras(f: &Fixture, args: &[&str], code: i32) -> Value {
    f.larp_json(&[&["cc", "profile", "--json"][..], args].concat(), code)
}

fn inspect(f: &Fixture, name: &str) -> Value {
    extras(f, &["show", name, "--extras"], 0)
}

fn registry(f: &Fixture) -> Vec<u8> {
    fs::read(f.root.join("registry.json")).unwrap()
}

#[test]
fn upgrade_and_clear_keep_wire_projections_and_layout() {
    let f = setup();
    let projections = [
        &["cc", "profile", "list", "--json"][..],
        &["cc", "profile", "show", "work", "--json"],
        &["cc", "status", "work", "--no-account", "--json"],
        &["cc", "status", "work", "--json"],
        &["cc", "doctor", "work", "--json"],
    ];
    let before: Vec<_> = projections
        .iter()
        .map(|args| f.larp_json(args, 0))
        .collect();
    let initial = registry(&f);
    assert_eq!(
        inspect(&f, "work")["data"],
        json!({"profile_id":"1", "name":"work", "display_name":null, "launch_args":[]})
    );
    for cmd in ["display-name", "launch-args"] {
        assert_eq!(extras(&f, &[cmd, "work", "--clear"], 0)["revision"], "1");
    }
    assert_eq!(registry(&f), initial);
    let receipt = extras(&f, &["display-name", "work", "--", "--clear"], 0);
    assert_eq!(receipt["revision"], "2");
    assert_eq!(
        receipt["data"],
        json!({"profile_id":"1","name":"work","changed":true,"warnings":[]})
    );
    assert_eq!(inspect(&f, "work")["data"]["display_name"], "--clear");
    assert!(stdout(&f.run(&["cc", "status", "work"], 0)).starts_with("--clear (codex "));
    assert!(
        stdout(&f.profile(&["show", "work"], 0))
            .contains("Display name: --clear\nLaunch arguments: []")
    );
    for (args, mut old) in projections.into_iter().zip(before) {
        let new = f.larp_json(args, 0);
        old["revision"] = new["revision"].clone();
        assert_eq!(new, old);
    }
    assert_eq!(
        extras(&f, &["display-name", "work", "--", "--clear"], 0)["data"]["changed"],
        false
    );
    assert_eq!(extras(&f, &["migrate"], 0)["data"]["changed"], false);
    f.profile(&["rename", "work", "renamed"], 0);
    f.profile(&["add", "work", "--provider", "codex"], 0);
    assert_eq!(inspect(&f, "renamed")["data"]["display_name"], "--clear");
    assert_eq!(inspect(&f, "work")["data"]["profile_id"], "2");
    assert_eq!(
        extras(
            &f,
            &["display-name", "work", "OTHER", "--expected-revision", "2"],
            1
        )["error"]["code"],
        "conflict"
    );
    assert_eq!(inspect(&f, "work")["data"]["display_name"], Value::Null);
    let cleared = extras(&f, &["display-name", "renamed", "--clear"], 0);
    assert_eq!(cleared["revision"], "5");
    assert_eq!(
        extras(&f, &["display-name", "renamed", "--clear"], 0)["revision"],
        "5"
    );
    let data: Value = serde_json::from_slice(&registry(&f)).unwrap();
    assert_eq!(data["version"], 4);
    assert_eq!(data["next_id"], 3);
    assert!(data["profiles"][0].get("display_name").is_none());
    assert!(f.root.join("profiles/1/cli").is_dir());
}

#[test]
fn validation_is_redacted_and_side_effect_free() {
    let f = setup();
    let before = registry(&f);
    for (cmd, args) in [
        ("display-name", vec!["SENTINEL@invalid"]),
        ("display-name", vec!["SENTINEL\tinvalid"]),
        ("display-name", vec![" SENTINEL"]),
        ("display-name", vec!["--", "SENTINEL", "extra"]),
        ("display-name", vec!["--clear", "--", "SENTINEL"]),
        ("display-name", vec![]),
        ("launch-args", vec!["--"]),
        ("launch-args", vec!["--", "--", "SENTINEL"]),
        ("launch-args", vec!["--", "SENTINEL\u{0085}"]),
        ("launch-args", vec!["--clear", "--"]),
    ] {
        let mut request = vec!["cc", "profile", cmd, "work"];
        request.extend(&args);
        let human = f.run(&request, 2);
        assert!(!stderr(&human).contains("SENTINEL"));
        request.insert(0, "--json");
        let wire = f.larp_json(&request, 2);
        assert_eq!(wire["error"]["code"], "usage");
        assert!(!wire.to_string().contains("SENTINEL"));
    }
    assert_eq!(
        extras(&f, &["launch-args", "work", "--", "x"], 1)["error"]["code"],
        "qualification_pending"
    );
    assert_eq!(
        f.larp_json(&["cc", "run", "work", "--json", "--"], 2)["error"]["code"],
        "json_native_io"
    );
    assert_eq!(
        f.larp_json(
            &[
                "cc",
                "--remote-request",
                "profile",
                "show",
                "work",
                "--extras",
                "--json"
            ],
            2
        )["error"]["code"],
        "unsupported"
    );
    f.profile(&["show", "work", "--extras"], 2);
    assert_eq!(registry(&f), before);
}

#[cfg(unix)]
#[test]
fn installed_helper_gate_checks_the_entire_root() {
    let f = setup();
    f.profile(&["add", "other", "--provider", "claude"], 0);
    f.larp_json(&["cc", "alias", "add", "other-alias", "other", "--json"], 0);
    let launcher = f.launcher("other-alias");
    let receipt = f.alias_receipt("other-alias");
    let hook = f.root.join("bin/.larp-usage-hook");
    // An unverified executable left behind with capture off, without a receipt.
    create_file(&hook, b"synthetic old hook image");
    let before = registry(&f);
    let helpers = [&launcher, &receipt, &hook].map(|p| fs::read(p).unwrap());
    assert_eq!(
        extras(&f, &["display-name", "work", "--clear"], 0)["data"]["changed"],
        false
    );
    assert_eq!(
        extras(&f, &["display-name", "work", "Work"], 1)["error"]["code"],
        "recovery_required"
    );
    assert_eq!(registry(&f), before);
    assert_eq!(
        [&launcher, &receipt, &hook].map(|p| fs::read(p).unwrap()),
        helpers
    );
    fs::remove_file(hook).unwrap();
    let mut drifted = helpers[1].clone();
    drifted.push(b' ');
    fs::write(&receipt, &drifted).unwrap();
    assert_eq!(
        extras(&f, &["display-name", "work", "Work"], 1)["error"]["code"],
        "recovery_required"
    );
    assert_eq!(registry(&f), before);
    assert_eq!(fs::read(&receipt).unwrap(), drifted);
    fs::write(&receipt, &helpers[1]).unwrap();
    f.larp_json(&["cc", "alias", "remove", "other-alias", "--json"], 0);
    f.larp_json(&["cc", "alias", "add", "other-alias", "other", "--json"], 0);
    let before: Value = serde_json::from_slice(&registry(&f)).unwrap();
    let helpers = [&launcher, &receipt].map(|p| fs::read(p).unwrap());
    assert_eq!(
        extras(&f, &["display-name", "work", "Work"], 0)["data"]["changed"],
        true
    );
    let after: Value = serde_json::from_slice(&registry(&f)).unwrap();
    assert_eq!(before["aliases"], after["aliases"]);
    assert_eq!([&launcher, &receipt].map(|p| fs::read(p).unwrap()), helpers);
}

#[cfg(all(unix, feature = "synthetic-launch"))]
#[test]
fn intact_alias_from_a_different_image_requires_remove_and_add() {
    use std::path::Path;

    let f = Fixture::new();
    f.profile(&["add", "claude-work", "--provider", "codex"], 0);
    let add = &["cc", "alias", "add", "codex-45", "claude-work", "--json"];
    // A different build installs its own intact executable and receipt.
    let other = Path::new(env!("CARGO_BIN_EXE_larpcc-synthetic"));
    let image = f.temp.path().join("other-image");
    copy_executable(other, &image);
    exec(
        f.command_for(other, &["stage05-install", image.to_str().unwrap()]),
        0,
    );
    let launcher = f.launcher("codex-45");
    let receipt = f.alias_receipt("codex-45");
    let before = registry(&f);
    let helpers = [&launcher, &receipt].map(|path| fs::read(path).unwrap());
    assert_eq!(
        f.larp_json(&["cc", "alias", "list", "--json"], 0)["data"]["aliases"][0]["state"],
        "ok"
    );
    assert_eq!(
        extras(&f, &["display-name", "claude-work", "Work"], 1)["error"]["code"],
        "recovery_required"
    );
    assert_eq!(registry(&f), before);
    assert_eq!(
        [&launcher, &receipt].map(|path| fs::read(path).unwrap()),
        helpers
    );

    f.larp_json(&["cc", "alias", "remove", "codex-45", "--json"], 0);
    f.larp_json(add, 0);
    let helpers = [&launcher, &receipt].map(|path| fs::read(path).unwrap());
    let applied = extras(&f, &["display-name", "claude-work", "Work"], 0);
    assert_eq!(applied["revision"], "5");
    assert_eq!(inspect(&f, "claude-work")["data"]["display_name"], "Work");
    assert_eq!(
        [&launcher, &receipt].map(|path| fs::read(path).unwrap()),
        helpers
    );
}

#[test]
fn concurrent_edits_from_one_revision_commit_once() {
    let f = setup();
    let start = |label| {
        f.command(&[
            "cc",
            "profile",
            "display-name",
            "work",
            label,
            "--expected-revision",
            "1",
            "--json",
        ])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap()
    };
    let first = start("First");
    let second = start("Second");
    let mut replies = [first, second].map(|child| child.wait_with_output().unwrap());
    replies.sort_by_key(|reply| reply.status.code());
    assert_eq!(replies[0].status.code(), Some(0));
    assert_eq!(replies[1].status.code(), Some(1));
    assert_eq!(envelope(&replies[1])["error"]["code"], "conflict");
    assert_eq!(inspect(&f, "work")["revision"], "2");
}

#[cfg(all(unix, feature = "synthetic-launch"))]
#[test]
fn synthetic_run_uses_the_saved_vector_only_for_direct_interactive_run() {
    use sha2::{Digest, Sha256};
    use std::{os::unix::ffi::OsStringExt, path::Path};

    let f = setup();
    let fake = f.temp.path().join("fake");
    copy_executable(Path::new(env!("CARGO_BIN_EXE_larpcc-fake-provider")), &fake);
    let digest = format!("{:x}", Sha256::digest(fs::read(&fake).unwrap()));
    let record = f.temp.path().join("argv.json");
    let command = |args: &[&str]| {
        let mut cmd = f.command_for(Path::new(env!("CARGO_BIN_EXE_larpcc-synthetic")), args);
        cmd.env("LARPCC_EXTRAS_FAKE_DIGEST", &digest)
            .env("LARPCC_FAKE_RECORD", &record)
            .env_remove("CODEX_HOME");
        cmd
    };
    let set = &[
        "cc",
        "profile",
        "launch-args",
        "work",
        "--json",
        "--",
        "--fixture-mode",
        "two words",
    ];
    assert_eq!(
        envelope(&exec(command(set), 1))["error"]["code"],
        "not_found"
    );
    f.run(
        &["cc", "provider", "bind", "codex", fake.to_str().unwrap()],
        0,
    );
    assert_eq!(envelope(&exec(command(set), 0))["data"]["changed"], true);
    assert_eq!(envelope(&exec(command(set), 0))["data"]["changed"], false);
    assert!(!record.exists());
    let read_argv = || {
        let value: Value = serde_json::from_slice(&fs::read(&record).unwrap()).unwrap();
        fs::remove_file(&record).unwrap();
        fs::remove_file(record.with_extension("json.done")).unwrap();
        value["args"]
            .as_array()
            .unwrap()
            .iter()
            .skip(1)
            .map(|arg| {
                let hex = arg.as_str().unwrap().as_bytes();
                let bytes = hex
                    .as_chunks::<2>()
                    .0
                    .iter()
                    .map(|pair| u8::from_str_radix(std::str::from_utf8(pair).unwrap(), 16).unwrap())
                    .collect::<Vec<_>>();
                String::from_utf8(bytes).unwrap()
            })
            .collect::<Vec<_>>()
    };
    exec(command(&["cc", "run", "work"]), 0);
    assert_eq!(read_argv(), ["--fixture-mode", "two words"]);
    exec(
        command(&["cc", "run", "work", "--", "--fixture-mode", "other"]),
        0,
    );
    assert_eq!(read_argv(), ["--fixture-mode", "other"]);
    exec(command(&["cc", "run", "work", "--"]), 0);
    assert!(read_argv().is_empty());
    exec(command(&["cc", "login", "work", "--yes"]), 0);
    assert_eq!(read_argv(), ["invented-login"]);
    let bad = &[
        "cc",
        "profile",
        "launch-args",
        "work",
        "--json",
        "--",
        "SENTINEL",
    ];
    let error = envelope(&exec(command(bad), 2));
    assert_eq!(error["error"]["code"], "usage");
    assert!(!error.to_string().contains("SENTINEL"));
    let mut non_utf8 = command(&["cc", "profile", "launch-args", "work", "--json", "--"]);
    non_utf8.arg(std::ffi::OsString::from_vec(vec![255]));
    assert_eq!(envelope(&exec(non_utf8, 2))["error"]["code"], "usage");

    let other = f.temp.path().join("other-image");
    copy_executable(
        Path::new(env!("CARGO_BIN_EXE_larpcc-fake-provider")),
        &other,
    );
    use std::io::Write;
    fs::OpenOptions::new()
        .append(true)
        .open(&other)
        .unwrap()
        .write_all(b"other")
        .unwrap();
    f.run(
        &[
            "cc",
            "provider",
            "bind",
            "codex",
            "--replace",
            other.to_str().unwrap(),
        ],
        0,
    );
    assert_eq!(
        envelope(&exec(command(set), 1))["error"]["code"],
        "unsafe_path"
    );
    exec(command(&["cc", "run", "work"]), 1);
    assert!(!record.exists());
    assert_eq!(
        inspect(&f, "work")["data"]["launch_args"],
        json!(["--fixture-mode", "two words"])
    );
    assert_eq!(
        extras(&f, &["launch-args", "work", "--clear"], 0)["data"]["changed"],
        true
    );
}
