#![allow(dead_code)]
#![cfg_attr(
    windows,
    allow(
        clippy::duplicate_mod,
        reason = "Platform tests and common fixtures each own their private Windows ACL fixture"
    )
)]
#[path = "../src/aliases.rs"]
mod aliases;
mod common;
#[path = "../src/desktop/mod.rs"]
mod desktop;
#[path = "../src/launch/mod.rs"]
mod launch;
#[path = "../src/platform/mod.rs"]
mod platform;
#[path = "../src/provider/mod.rs"]
mod provider;
#[path = "../src/registry/mod.rs"]
mod registry;
#[path = "../src/remote/mod.rs"]
#[allow(unused_imports)]
mod remote;
#[path = "../src/share/mod.rs"]
mod share;
use aliases::*;
use common::*;
use registry::{ProfileName, Provider, Registry, Surface};
use std::{ffi::OsStr, fs, path::Path};

#[test]
fn stage05_collisions_reserved_shadow_and_malformed_argv0() {
    for value in [
        "larp",
        "con",
        "com1",
        "lpt9",
        "aux",
        "nul",
        "../codex-45",
        "Codex",
        "a.exe",
        "a b",
        "a\0b",
        "",
    ] {
        assert!(name(value, true).is_err(), "{value:?}");
    }
    for value in ["claude", "codex"] {
        assert!(name(value, false).is_err());
        assert!(name(value, true).is_ok());
    }
    for value in ["claude-work", "codex-45", "other"] {
        assert_eq!(name(value, false).unwrap().as_str(), value);
        assert_eq!(
            invocation(OsStr::new(value)).unwrap().unwrap().as_str(),
            value
        );
    }
    assert!(invocation(OsStr::new("larp")).unwrap().is_none());
    for value in ["", "a b", "../", "CON", "a.exe.exe"] {
        assert!(invocation(OsStr::new(value)).is_err());
    }
    #[cfg(windows)]
    assert_eq!(
        invocation(OsStr::new(r"C:\space dir\codex-45.exe"))
            .unwrap()
            .unwrap()
            .as_str(),
        "codex-45"
    );
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;
        assert!(invocation(OsStr::from_bytes(b"codex-\xff")).is_err());
    }
}

#[test]
fn stage05_dispatch_receipt_identity_hash_root_and_rename() {
    let f = Fixture::new();
    let registry = Registry::at(f.root.clone()).unwrap();
    let profile = registry
        .add(
            ProfileName::parse_new("claude-work").unwrap(),
            Provider::Codex,
        )
        .unwrap();
    let source_dir = f.temp.path().join("Larp source ü space");
    create_directory(&source_dir);
    let source_path = source_dir.join(if cfg!(windows) { "larp.exe" } else { "larp" });
    copy_executable(Path::new(env!("CARGO_BIN_EXE_larp")), &source_path);
    // Source::current deliberately cannot accept an arbitrary binding; fixture
    // uses a test-only helper to retain exactly this checked Larp copy.
    let source = aliases::test_source(&source_path, &f.root);
    create_directory(&f.root.join("bin"));
    let alias = name("codex-45", false).unwrap();
    let executable = launcher_path(&f.root, &alias);
    copy_executable(&source_path, &executable);
    let receipt = Receipt::prepare(
        &f.root,
        alias.clone(),
        profile.profile.id,
        Surface::Cli,
        &source,
    )
    .unwrap();
    let encoded = receipt.encode().unwrap();
    let receipt_file = receipt_path(&f.root, &alias);
    create_file(&receipt_file, &encoded);
    let (loaded, digest) = Receipt::adjacent(&executable, &alias).unwrap();
    assert_ne!(digest, [0; 32]);
    assert_eq!(loaded.root(), f.root);
    assert_eq!(loaded.surface(), Surface::Cli);
    assert_eq!(loaded.profile_id(), profile.profile.id);
    loaded
        .validate(&executable, OsStr::new("codex-45"))
        .unwrap();
    registry
        .rename(
            &profile.profile.name,
            ProfileName::parse_new("codex-45").unwrap(),
        )
        .unwrap();
    assert_eq!(registry.list().unwrap()[0].profile.id, loaded.profile_id());
    assert!(
        loaded
            .validate(&executable, OsStr::new("claude-work"))
            .is_err()
    );
    assert!(
        loaded
            .validate(Path::new("/elsewhere/codex-45"), OsStr::new("codex-45"))
            .is_err()
    );
    // Source drift independently refuses even when the launcher is untouched.
    let original_source = fs::read(&source_path).unwrap();
    let mut changed_source = original_source.clone();
    let last = changed_source.len() - 1;
    changed_source[last] ^= 1;
    fs::write(&source_path, changed_source).unwrap();
    assert!(
        loaded
            .validate(&executable, OsStr::new("codex-45"))
            .is_err()
    );
    fs::write(&source_path, original_source).unwrap();
    loaded
        .validate(&executable, OsStr::new("codex-45"))
        .unwrap();
    // Identical bytes at a new inode are still drift.
    let replacement = f.root.join("bin/replacement");
    copy_executable(&executable, &replacement);
    fs::remove_file(&executable).unwrap();
    fs::rename(&replacement, &executable).unwrap();
    assert!(
        loaded
            .validate(&executable, OsStr::new("codex-45"))
            .is_err()
    );
    // A forged ABI or unknown receipt field cannot be accepted as this ABI.
    let mut forged: serde_json::Value = serde_json::from_slice(&encoded).unwrap();
    forged["abi"] = 999.into();
    fs::write(&receipt_file, serde_json::to_vec(&forged).unwrap()).unwrap();
    let (forged, _) = Receipt::adjacent(&executable, &alias).unwrap();
    assert!(
        forged
            .validate(&executable, OsStr::new("codex-45"))
            .is_err()
    );
    fs::write(&receipt_file, b"{}").unwrap();
    assert!(Receipt::adjacent(&executable, &alias).is_err());
}

#[test]
fn stage05_collisions_existing_path_and_receipt_never_overwrite() {
    let f = Fixture::new();
    create_directory(&f.root);
    create_directory(&f.root.join("bin"));
    let alias = name("claude-work", false).unwrap();
    check_collision(&f.root, &alias, None, false).unwrap();
    let directory = f.temp.path().join("commands ü space");
    create_directory(&directory);
    let collision = directory.join(if cfg!(windows) {
        "claude-work.cmd"
    } else {
        "claude-work"
    });
    create_file(&collision, b"unrelated command sentinel");
    let search_path = std::env::join_paths([&directory]).unwrap();
    assert!(check_collision(&f.root, &alias, Some(&search_path), false).is_err());
    assert_eq!(fs::read(&collision).unwrap(), b"unrelated command sentinel");
    create_file(
        &receipt_path(&f.root, &alias),
        b"unrelated receipt sentinel",
    );
    assert!(check_collision(&f.root, &alias, None, false).is_err());
    assert_eq!(
        fs::read(receipt_path(&f.root, &alias)).unwrap(),
        b"unrelated receipt sentinel"
    );
}

#[test]
fn stage05_dispatch_larp_copy_uses_ambient_root_and_ordinary_gate() {
    const PENDING: &str = "error: provider operation is disabled for this combination\nhint: review the documented qualification matrix\n";
    let f = Fixture::new();
    let original = f.install_larp();
    let registry = Registry::at(f.root.clone()).unwrap();
    let profile = ProfileName::parse_new("claude-work").unwrap();
    registry.add(profile.clone(), Provider::Codex).unwrap();
    let alias = ProfileName::parse_new("codex-45").unwrap();
    registry
        .alias_add_with(alias, &profile, Surface::Cli, None, false, |root| {
            Ok(aliases::test_source(&original, root))
        })
        .unwrap();

    let launcher = f.launcher("codex-45");
    let ambient = f.temp.path().join("ambient");
    let mut command = f.command_for(&launcher, &["cc", "profile", "list", "--json"]);
    command.env("LARPCC_HOME", &ambient);
    let output = exec(command, 1);
    assert_eq!(stderr(&output), PENDING);
    assert!(output.stdout.is_empty());

    let standard = launcher.with_file_name(format!("larp{}", std::env::consts::EXE_SUFFIX));
    copy_executable(&launcher, &standard);
    create_file(
        &standard.with_file_name("larp.larp-alias.json"),
        &fs::read(f.alias_receipt("codex-45")).unwrap(),
    );
    let mut command = f.command_for(&standard, &["cc", "profile", "list", "--json"]);
    command.env("LARPCC_HOME", &ambient);
    let value = envelope(&exec(command, 0));
    assert_eq!(value["data"]["profiles"], serde_json::json!([]));
    assert!(!ambient.exists());
    for path in [&standard, &original] {
        let mut command = f.command_for(path, &["cc", "run", "claude-work"]);
        command.env("LARPCC_HOME", &ambient);
        let output = exec(command, 1);
        assert_eq!(stderr(&output), PENDING);
        assert!(output.stdout.is_empty() && !ambient.exists());
    }
}
