#![cfg(unix)]
#![cfg_attr(
    not(feature = "synthetic-launch"),
    allow(
        dead_code,
        reason = "fixture helpers are for the synthetic-launch tests"
    )
)]
//! Stage 29: unverified launch opt-in, fixture providers only, plus zsh shell setup.
mod common;
use common::*;
use serde_json::{Value, json};
use std::{fs, path::Path, process::Command};

const PENDING: &str = "error: provider operation is disabled for this combination\nhint: review the documented qualification matrix\n";
const NOTICE: &str = "Isolation for this version is not verified yet (unverified launch is on).";

fn hex(value: &str) -> String {
    value.bytes().map(|b| format!("{b:02x}")).collect()
}

fn larp(f: &Fixture, args: &[&str]) -> Command {
    let mut command = f.command(args);
    command
        .env_remove("CODEX_HOME")
        .env_remove("CLAUDE_CONFIG_DIR");
    command
}

#[cfg(feature = "synthetic-launch")]
fn setup() -> Fixture {
    use std::os::unix::fs::PermissionsExt;
    let f = Fixture::new();
    let fake = f.temp.path().join("native-fake");
    fs::copy(env!("CARGO_BIN_EXE_larpcc-fake-provider"), &fake).unwrap();
    private(&fake, false);
    fs::set_permissions(&fake, fs::Permissions::from_mode(0o700)).unwrap();
    for provider in ["codex", "claude"] {
        f.run(
            &["cc", "provider", "bind", provider, fake.to_str().unwrap()],
            0,
        );
    }
    f.profile(&["add", "work", "--provider", "codex"], 0);
    f.profile(&["add", "claude-1", "--provider", "claude"], 0);
    f
}

fn opt_in(f: &Fixture, on: bool) -> Value {
    let state = if on { "on" } else { "off" };
    f.larp_json(
        &[
            "cc",
            "settings",
            "unverified-launch",
            state,
            "--yes",
            "--json",
        ],
        0,
    )
}

fn record(path: &Path) -> Value {
    serde_json::from_slice(&fs::read(path).unwrap()).unwrap()
}

fn args_after_argv0(value: &Value) -> Vec<Value> {
    value["args"].as_array().unwrap()[1..].to_vec()
}

#[test]
fn stage29_settings_receipt_readback_and_confirmation() {
    let f = Fixture::new();
    let listed = f.larp_json(&["cc", "profile", "list", "--json"], 0);
    // Absent while off, so older remote clients keep their exact shape.
    assert!(listed["data"].get("unverified_launch").is_none());
    let refused = f.larp_json(&["cc", "settings", "unverified-launch", "on", "--json"], 2);
    assert_eq!(refused["error"]["code"], "usage");
    assert!(!f.root.join("registry.json").exists());
    let on = opt_in(&f, true);
    assert_eq!(
        on,
        json!({"schema":1,"command":"settings.unverified-launch","ok":true,"revision":"1",
            "data":{"changed":true,"profile_id":null,"name":null,"warnings":[],"unverified_launch":true}})
    );
    assert_eq!(opt_in(&f, true)["data"]["changed"], false);
    let listed = f.larp_json(&["cc", "profile", "list", "--json"], 0);
    assert_eq!(listed["data"]["unverified_launch"], true);
    let stale = f.larp_json(
        &[
            "cc",
            "settings",
            "unverified-launch",
            "off",
            "--expected-revision",
            "0",
            "--json",
        ],
        1,
    );
    assert_eq!(stale["error"]["code"], "conflict");
    let human = exec(larp(&f, &["cc", "settings", "unverified-launch", "off"]), 0);
    assert_eq!(stdout(&human), "Unverified launch is off.\n");
    let listed = f.larp_json(&["cc", "profile", "list", "--json"], 0);
    assert!(listed["data"].get("unverified_launch").is_none());
    assert_eq!(listed["revision"], "2");
}

#[cfg(feature = "synthetic-launch")]
#[test]
fn stage29_opt_in_off_keeps_qualification_pending() {
    let f = setup();
    let before = fs::read(f.root.join("registry.json")).unwrap();
    for args in [
        &["cc", "run", "work"][..],
        &["cc", "run", "work", "--", "prompt"],
        &["cc", "login", "work", "--yes"],
        &["cc", "logout", "claude-1", "--yes"],
    ] {
        let out = exec(larp(&f, args), 1);
        assert_eq!(stderr(&out), PENDING, "{args:?}");
    }
    let status = envelope(&exec(larp(&f, &["cc", "status", "work", "--json"]), 0));
    assert_eq!(status["data"]["account"]["state"], "not_qualified");
    assert_eq!(status["data"]["account"]["unverified"], false);
    // Missing profiles and roots still refuse with the same pending error.
    assert_eq!(
        stderr(&exec(larp(&f, &["cc", "run", "nobody"]), 1)),
        PENDING
    );
    let mut missing = larp(&f, &["cc", "run", "work"]);
    missing.env("LARPCC_HOME", f.temp.path().join("absent"));
    assert_eq!(stderr(&exec(missing, 1)), PENDING);
    assert!(!f.temp.path().join("absent").exists());
    assert_eq!(fs::read(f.root.join("registry.json")).unwrap(), before);
    assert!(!f.root.join("auth-locks").exists());
}

#[cfg(feature = "synthetic-launch")]
#[test]
fn stage29_run_forwards_all_arguments_with_profile_home_and_notice() {
    let f = setup();
    opt_in(&f, true);
    let before = fs::read(f.root.join("registry.json")).unwrap();
    let path = f.temp.path().join("run-record");
    let mut command = larp(
        &f,
        &[
            "cc", "run", "work", "--", "--model", "a b", "--", "-p", "hi",
        ],
    );
    command.env("LARPCC_FAKE_RECORD", &path);
    let out = exec(command, 0);
    assert_eq!(stderr(&out).matches(NOTICE).count(), 1, "{}", stderr(&out));
    assert!(stderr(&out).contains("Profiles select native state"));
    let value = record(&path);
    assert_eq!(
        args_after_argv0(&value),
        ["--model", "a b", "--", "-p", "hi"]
            .map(|a| json!(hex(a)))
            .to_vec()
    );
    let home = f.root.join("profiles/1/cli");
    assert_eq!(value["CODEX_HOME"], hex(home.to_str().unwrap()));
    assert_eq!(value["CLAUDE_CONFIG_DIR"], Value::Null);
    assert_eq!(fs::read(f.root.join("registry.json")).unwrap(), before);
    // An inherited selected-home variable still refuses before any child.
    let mut conflict = larp(&f, &["cc", "run", "work"]);
    conflict.env("CODEX_HOME", "");
    assert!(stderr(&exec(conflict, 1)).contains("conflicting environment variables: CODEX_HOME"));
}

#[cfg(feature = "synthetic-launch")]
#[test]
fn stage29_auth_vectors_confirmation_and_status_exit_codes() {
    let f = setup();
    opt_in(&f, true);
    for (name, op, expected, variable) in [
        ("work", "login", &["login"][..], "CODEX_HOME"),
        ("work", "logout", &["logout"], "CODEX_HOME"),
        ("claude-1", "login", &["auth", "login"], "CLAUDE_CONFIG_DIR"),
        (
            "claude-1",
            "logout",
            &["auth", "logout"],
            "CLAUDE_CONFIG_DIR",
        ),
    ] {
        let path = f.temp.path().join(format!("{name}-{op}"));
        let mut command = larp(&f, &["cc", op, name, "--yes"]);
        command.env("LARPCC_FAKE_RECORD", &path);
        let out = exec(command, 0);
        assert_eq!(stderr(&out).matches(NOTICE).count(), 1);
        assert!(stderr(&out).contains("Quiesce relevant sessions"));
        let value = record(&path);
        assert_eq!(
            args_after_argv0(&value),
            expected.iter().map(|a| json!(hex(a))).collect::<Vec<_>>()
        );
        assert!(value[variable].is_string());
    }
    // Without --yes and without a terminal, login and logout refuse before any child.
    for op in ["login", "logout"] {
        let path = f.temp.path().join(format!("unconfirmed-{op}"));
        let mut command = larp(&f, &["cc", op, "work"]);
        command.env("LARPCC_FAKE_RECORD", &path);
        let out = exec(command, 2);
        assert!(stderr(&out).contains("requires confirmation"));
        assert!(!path.exists());
    }
    for (name, code, state, expected) in [
        ("work", "0", "signed_in", &["login", "status"][..]),
        ("work", "1", "signed_out", &["login", "status"]),
        ("work", "7", "unknown", &["login", "status"]),
        ("claude-1", "0", "signed_in", &["auth", "status"]),
    ] {
        let path = f.temp.path().join(format!("status-{name}-{code}"));
        let mut command = larp(&f, &["cc", "status", name, "--json"]);
        command
            .env("LARPCC_FAKE_RECORD", &path)
            .env("LARPCC_FAKE_EXIT", code);
        let out = exec(command, 0);
        assert!(out.stderr.is_empty(), "{}", stderr(&out));
        let value = envelope(&out);
        assert_eq!(value["command"], "status.account");
        assert_eq!(
            value["data"]["account"],
            json!({"state":state,"email":null,"plan":null,"unverified":true})
        );
        assert_eq!(value["data"]["provider_version"], Value::Null);
        assert_eq!(
            args_after_argv0(&record(&path)),
            expected.iter().map(|a| json!(hex(a))).collect::<Vec<_>>()
        );
    }
    let mut human = larp(&f, &["cc", "status", "work"]);
    human.env("LARPCC_FAKE_EXIT", "1");
    let out = exec(human, 0);
    assert!(stdout(&out).contains("Signed out"));
    assert_eq!(stderr(&out).matches(NOTICE).count(), 1);
    // JSON native IO gating is unchanged.
    let refused = envelope(&exec(larp(&f, &["cc", "run", "work", "--json"]), 2));
    assert_eq!(refused["error"]["code"], "json_native_io");
}

#[cfg(feature = "synthetic-launch")]
#[test]
fn stage29_toggling_the_opt_in_closes_again() {
    let f = setup();
    opt_in(&f, true);
    opt_in(&f, false);
    assert_eq!(stderr(&exec(larp(&f, &["cc", "run", "work"]), 1)), PENDING);
}

#[cfg(feature = "synthetic-launch")]
#[test]
fn stage29_alias_dispatch_forwards_all_arguments() {
    let f = setup();
    f.larp_json(&["cc", "alias", "add", "work", "work", "--json"], 0);
    let launch = |args: &[&str], path: &Path, code| {
        let mut command = f.command_for(&f.launcher("work"), args);
        command
            .env_remove("CODEX_HOME")
            .env_remove("CLAUDE_CONFIG_DIR")
            .env("LARPCC_HOME", f.temp.path().join("ambient"))
            .env("LARPCC_FAKE_RECORD", path);
        exec(command, code)
    };
    let path = f.temp.path().join("alias-closed");
    assert_eq!(stderr(&launch(&["prompt"], &path, 1)), PENDING);
    assert!(!path.exists());
    opt_in(&f, true);
    let path = f.temp.path().join("alias-record");
    let out = launch(&["cc", "--json", "two words"], &path, 0);
    assert_eq!(stderr(&out).matches(NOTICE).count(), 1);
    assert_eq!(
        args_after_argv0(&record(&path)),
        ["cc", "--json", "two words"]
            .map(|a| json!(hex(a)))
            .to_vec()
    );
    assert!(!f.temp.path().join("ambient").exists());
}

#[cfg(feature = "synthetic-launch")]
#[test]
fn stage29_live_usage_consent_follows_the_opt_in() {
    let f = setup();
    let consent = [
        "cc",
        "settings",
        "usage",
        "live",
        "on",
        "--acknowledge-risk",
        "--json",
    ];
    assert_eq!(f.larp_json(&consent, 1)["error"]["code"], "live_disabled");
    opt_in(&f, true);
    let on = f.larp_json(&consent, 0);
    assert_eq!(on["data"]["changed"], true);
    let mode = f.larp_json(&["cc", "settings", "usage", "mode", "live", "--json"], 0);
    assert_eq!(mode["data"]["changed"], true);
    let settings = f.larp_json(&["cc", "settings", "usage", "--json"], 0);
    assert_eq!(settings["data"]["live"]["state"], "on");
}

fn shell(f: &Fixture, args: &[&str]) -> Command {
    let mut command = larp(f, &[&["cc", "shell-setup", "zsh"][..], args].concat());
    command.env_remove("ZDOTDIR");
    command
}

fn block(f: &Fixture) -> String {
    format!(
        "# >>> larpcc >>>\nexport PATH=\"{}/bin:$PATH\"\n# <<< larpcc <<<\n",
        f.root.to_str().unwrap()
    )
}

#[test]
fn stage29_shell_setup_prints_applies_once_with_backup() {
    use std::os::unix::fs::PermissionsExt;
    let f = Fixture::new();
    create_directory(&f.root);
    let home = f.temp.path().join("home");
    let rc = home.join(".zshrc");
    let printed = envelope(&exec(shell(&f, &["--print", "--json"]), 0));
    assert_eq!(
        printed,
        json!({"schema":1,"command":"shell-setup","ok":true,"revision":null,"data":{
            "shell":"zsh","rc_path":rc.to_str().unwrap(),"block":block(&f),
            "outcome":"printed","backup_path":null}})
    );
    assert_eq!(stdout(&exec(shell(&f, &["--print"]), 0)), block(&f));
    assert!(!rc.exists());
    let refused = envelope(&exec(shell(&f, &["--apply", "--json"]), 2));
    assert_eq!(refused["error"]["code"], "usage");
    assert!(!rc.exists());
    // A missing rc file is created with only the block and needs no backup.
    let created = envelope(&exec(shell(&f, &["--apply", "--yes", "--json"]), 0));
    assert_eq!(created["data"]["outcome"], "applied");
    assert_eq!(created["data"]["backup_path"], Value::Null);
    assert_eq!(fs::read_to_string(&rc).unwrap(), block(&f));
    fs::remove_file(&rc).unwrap();
    // An existing rc file is backed up byte for byte, then appended once.
    fs::write(&rc, "export EDITOR=vi").unwrap();
    fs::set_permissions(&rc, fs::Permissions::from_mode(0o644)).unwrap();
    let applied = envelope(&exec(shell(&f, &["--apply", "--yes", "--json"]), 0));
    assert_eq!(applied["data"]["outcome"], "applied");
    let backup = Path::new(applied["data"]["backup_path"].as_str().unwrap()).to_owned();
    assert_eq!(backup.parent().unwrap(), home);
    assert!(
        backup
            .file_name()
            .unwrap()
            .to_str()
            .unwrap()
            .starts_with(".zshrc.larpcc-backup-")
    );
    assert_eq!(fs::read_to_string(&backup).unwrap(), "export EDITOR=vi");
    assert_eq!(
        fs::metadata(&backup).unwrap().permissions().mode() & 0o777,
        0o600
    );
    let expected = format!("export EDITOR=vi\n{}", block(&f));
    assert_eq!(fs::read_to_string(&rc).unwrap(), expected);
    let again = exec(shell(&f, &["--apply", "--yes"]), 0);
    assert!(stdout(&again).contains("already set up"));
    assert_eq!(fs::read_to_string(&rc).unwrap(), expected);
    let backups = fs::read_dir(&home)
        .unwrap()
        .filter(|e| {
            e.as_ref()
                .unwrap()
                .file_name()
                .to_str()
                .unwrap()
                .starts_with(".zshrc.larpcc-backup-")
        })
        .count();
    assert_eq!(backups, 1);
    // A different LarpCC block (another data folder) is never rewritten.
    fs::write(
        &rc,
        "# >>> larpcc >>>\nexport PATH=\"/elsewhere/bin:$PATH\"\n# <<< larpcc <<<\n",
    )
    .unwrap();
    let conflict = envelope(&exec(shell(&f, &["--apply", "--yes", "--json"]), 1));
    assert_eq!(conflict["error"]["code"], "conflict");
}

#[test]
fn stage29_shell_setup_refuses_unsafe_rc_files_and_follows_safe_symlinks() {
    use std::os::unix::fs::{PermissionsExt, symlink};
    let f = Fixture::new();
    create_directory(&f.root);
    let home = f.temp.path().join("home");
    let rc = home.join(".zshrc");
    // Group-writable rc file.
    fs::write(&rc, "x\n").unwrap();
    fs::set_permissions(&rc, fs::Permissions::from_mode(0o666)).unwrap();
    let refused = envelope(&exec(shell(&f, &["--apply", "--yes", "--json"]), 1));
    assert_eq!(refused["error"]["code"], "unsafe_path");
    assert_eq!(fs::read_to_string(&rc).unwrap(), "x\n");
    fs::remove_file(&rc).unwrap();
    // Symlink into a directory other users can write.
    let shared = f.temp.path().join("shared");
    fs::create_dir(&shared).unwrap();
    fs::set_permissions(&shared, fs::Permissions::from_mode(0o777)).unwrap();
    fs::write(shared.join("zshrc"), "y\n").unwrap();
    fs::set_permissions(shared.join("zshrc"), fs::Permissions::from_mode(0o644)).unwrap();
    symlink(shared.join("zshrc"), &rc).unwrap();
    let refused = envelope(&exec(shell(&f, &["--apply", "--yes", "--json"]), 1));
    assert_eq!(refused["error"]["code"], "unsafe_path");
    assert_eq!(fs::read_to_string(shared.join("zshrc")).unwrap(), "y\n");
    // Dangling symlink.
    fs::remove_file(&rc).unwrap();
    symlink(f.temp.path().join("missing"), &rc).unwrap();
    let refused = envelope(&exec(shell(&f, &["--apply", "--yes", "--json"]), 1));
    assert_eq!(refused["error"]["code"], "unsafe_path");
    assert!(!f.temp.path().join("missing").exists());
    // A private dotfiles target is followed and changed in place; the link stays.
    fs::remove_file(&rc).unwrap();
    let dotfiles = f.temp.path().join("dotfiles");
    fs::create_dir(&dotfiles).unwrap();
    fs::set_permissions(&dotfiles, fs::Permissions::from_mode(0o700)).unwrap();
    fs::write(dotfiles.join("zshrc"), "z\n").unwrap();
    fs::set_permissions(dotfiles.join("zshrc"), fs::Permissions::from_mode(0o600)).unwrap();
    symlink(dotfiles.join("zshrc"), &rc).unwrap();
    let applied = envelope(&exec(shell(&f, &["--apply", "--yes", "--json"]), 0));
    assert_eq!(applied["data"]["outcome"], "applied");
    assert!(fs::symlink_metadata(&rc).unwrap().file_type().is_symlink());
    assert_eq!(
        fs::read_to_string(dotfiles.join("zshrc")).unwrap(),
        format!("z\n{}", block(&f))
    );
}

#[test]
fn stage29_shell_setup_refuses_unsafe_roots_and_preconditions() {
    use std::os::unix::fs::PermissionsExt;
    let f = Fixture::new();
    let rc = f.temp.path().join("home/.zshrc");
    let refused = |root: &Path, args: &[&str]| {
        let mut command = shell(&f, args);
        command.env("LARPCC_HOME", root);
        let out = exec(command, 1);
        assert!(out.stdout.is_empty() || envelope(&out)["ok"] == false);
        out
    };
    // A missing root is never written into the rc file.
    for args in [&["--print"][..], &["--apply", "--yes"]] {
        let out = refused(&f.root, args);
        assert!(stderr(&out).contains("does not exist"), "{}", stderr(&out));
        assert!(stdout(&out).is_empty());
    }
    assert!(!rc.exists());
    // `:` would split PATH into an extra entry.
    let split = f.temp.path().join("root:/tmp/evil");
    fs::create_dir_all(&split).unwrap();
    fs::set_permissions(
        f.temp.path().join("root:"),
        fs::Permissions::from_mode(0o700),
    )
    .unwrap();
    fs::set_permissions(&split, fs::Permissions::from_mode(0o700)).unwrap();
    let out = refused(&split, &["--apply", "--yes", "--json"]);
    assert_eq!(envelope(&out)["error"]["code"], "unsafe_path");
    assert!(!rc.exists());
    // A root under a folder other users can write.
    let shared = f.temp.path().join("shared");
    fs::create_dir(&shared).unwrap();
    fs::set_permissions(&shared, fs::Permissions::from_mode(0o777)).unwrap();
    let root = shared.join("root");
    fs::create_dir(&root).unwrap();
    fs::set_permissions(&root, fs::Permissions::from_mode(0o700)).unwrap();
    for args in [&["--print", "--json"][..], &["--apply", "--yes", "--json"]] {
        let out = refused(&root, args);
        assert_eq!(envelope(&out)["error"]["code"], "unsafe_path");
    }
    assert!(!rc.exists());
    // A non-private bin folder inside an otherwise private root.
    create_directory(&f.root);
    fs::create_dir(f.root.join("bin")).unwrap();
    fs::set_permissions(f.root.join("bin"), fs::Permissions::from_mode(0o777)).unwrap();
    let out = refused(&f.root, &["--print", "--json"]);
    assert_eq!(envelope(&out)["error"]["code"], "unsafe_path");
    fs::set_permissions(f.root.join("bin"), fs::Permissions::from_mode(0o700)).unwrap();
    assert_eq!(stdout(&exec(shell(&f, &["--print"]), 0)), block(&f));
    // Preconditions are refused as usage.
    for option in [
        "--expected-revision=0",
        "--expected-profile-id=1",
        "--expected-host-revision=0",
    ] {
        let out = exec(shell(&f, &["--print", "--json", option]), 2);
        assert_eq!(envelope(&out)["error"]["code"], "usage", "{option}");
    }
    assert!(!rc.exists());
}

#[cfg(feature = "synthetic-launch")]
const SECRET: &str = "fake-value-never-printed";

#[cfg(feature = "synthetic-launch")]
fn with_credentials(command: &mut Command) {
    for name in [
        "ANTHROPIC_API_KEY",
        "ANTHROPIC_AUTH_TOKEN",
        "CLAUDE_CODE_OAUTH_TOKEN",
        "OPENAI_API_KEY",
        "CODEX_API_KEY",
        "CODEX_ACCESS_TOKEN",
    ] {
        command.env(name, SECRET);
    }
}

#[cfg(feature = "synthetic-launch")]
#[test]
fn stage29_ambient_credentials_never_reach_unverified_children() {
    let f = setup();
    opt_in(&f, true);
    let codex = "Not passing OPENAI_API_KEY, CODEX_API_KEY, CODEX_ACCESS_TOKEN to this profile; profiles use their own sign-in.";
    let claude = "Not passing ANTHROPIC_API_KEY, ANTHROPIC_AUTH_TOKEN, CLAUDE_CODE_OAUTH_TOKEN to this profile; profiles use their own sign-in.";
    // The list is per provider: each profile loses its own provider's credentials.
    let claude_names = [
        "ANTHROPIC_API_KEY",
        "ANTHROPIC_AUTH_TOKEN",
        "CLAUDE_CODE_OAUTH_TOKEN",
    ];
    let codex_names = ["OPENAI_API_KEY", "CODEX_API_KEY", "CODEX_ACCESS_TOKEN"];
    for (args, notice, names) in [
        (&["cc", "run", "work", "--", "hi"][..], codex, codex_names),
        (&["cc", "run", "claude-1"], claude, claude_names),
        (&["cc", "login", "work", "--yes"], codex, codex_names),
        (&["cc", "logout", "claude-1", "--yes"], claude, claude_names),
        (&["cc", "status", "work"], codex, codex_names),
    ] {
        let path = f
            .temp
            .path()
            .join(format!("credentials-{}", args[1..].join("-")));
        let mut command = larp(&f, args);
        with_credentials(&mut command);
        command.env("LARPCC_FAKE_RECORD", &path);
        let out = exec(command, 0);
        let err = stderr(&out);
        assert_eq!(err.matches(notice).count(), 1, "{args:?}: {err}");
        assert!(!err.contains(SECRET) && !stdout(&out).contains(SECRET));
        let value = record(&path);
        for name in names {
            assert_eq!(value[name], Value::Null, "{args:?} {name}");
        }
    }
    // JSON status prints no notice, and the child still sees no credential.
    let path = f.temp.path().join("credentials-status-json");
    let mut command = larp(&f, &["cc", "status", "claude-1", "--json"]);
    with_credentials(&mut command);
    command.env("LARPCC_FAKE_RECORD", &path);
    let out = exec(command, 0);
    assert!(out.stderr.is_empty(), "{}", stderr(&out));
    assert!(!stdout(&out).contains(SECRET));
    let value = record(&path);
    for name in claude_names {
        assert_eq!(value[name], Value::Null, "{name}");
    }
    // Alias dispatch removes them too.
    f.larp_json(&["cc", "alias", "add", "claude-1", "claude-1", "--json"], 0);
    let path = f.temp.path().join("credentials-alias");
    let mut command = f.command_for(&f.launcher("claude-1"), &["prompt"]);
    command
        .env_remove("CODEX_HOME")
        .env_remove("CLAUDE_CONFIG_DIR")
        .env("LARPCC_FAKE_RECORD", &path);
    with_credentials(&mut command);
    let out = exec(command, 0);
    assert_eq!(stderr(&out).matches(claude).count(), 1);
    assert!(!stderr(&out).contains(SECRET));
    let value = record(&path);
    for name in claude_names {
        assert_eq!(value[name], Value::Null, "{name}");
    }
}

#[cfg(feature = "synthetic-launch")]
#[test]
fn stage29_live_usage_read_through_the_unverified_plan_is_marked() {
    let f = setup();
    opt_in(&f, true);
    for id in [1, 2] {
        create_file(
            &f.root.join(format!("profiles/{id}/cli/usage-scenario")),
            b"success",
        );
    }
    f.larp_json(
        &[
            "cc",
            "settings",
            "usage",
            "live",
            "on",
            "--acknowledge-risk",
            "--json",
        ],
        0,
    );
    let mut command = larp(&f, &["cc", "usage", "--live", "--json"]);
    with_credentials(&mut command);
    let out = exec(command, 0);
    assert!(!stdout(&out).contains(SECRET) && !stderr(&out).contains(SECRET));
    let result = envelope(&out);
    assert_eq!(result["data"]["requested_mode"], "live");
    let rows = result["data"]["profiles"].as_array().unwrap();
    assert_eq!(rows.len(), 2);
    for row in rows {
        assert_eq!(row["mode"], "live", "{row}");
        assert!(
            row["windows"]["five_hour"]["used_percent"].is_number(),
            "{row}"
        );
        assert_eq!(row["unverified"], true, "{row}");
    }
    assert!(
        f.root.join("profiles/1/cli/usage-child").exists()
            && f.root.join("profiles/2/cli/usage-child").exists()
    );
}

#[cfg(feature = "synthetic-launch")]
#[test]
fn stage29_status_fills_email_and_plan_from_the_official_clients_only_in_json() {
    let f = setup();
    opt_in(&f, true);
    let address = ["someone", "@", "example.test"].concat();
    // Claude: `claude auth status` JSON; only email and subscriptionType are taken.
    let body = json!({"loggedIn":true,"authMethod":"claude.ai","email":address,
        "subscriptionType":"max","orgName":"Org Never Shown"})
    .to_string();
    let claude = |json_mode: bool| {
        let args: &[&str] = if json_mode {
            &["cc", "status", "claude-1", "--json"]
        } else {
            &["cc", "status", "claude-1"]
        };
        let mut command = larp(&f, args);
        command.env("LARPCC_FAKE_STDOUT", &body);
        exec(command, 0)
    };
    let out = claude(true);
    assert!(out.stderr.is_empty(), "{}", stderr(&out));
    let value = envelope(&out);
    assert_eq!(
        value["data"]["account"],
        json!({"state":"signed_in","email":address,"plan":"max","unverified":true})
    );
    assert_eq!(value["data"]["provider_version"], Value::Null);
    assert!(!stdout(&out).contains("Org Never Shown"));
    // Human output never shows unverified account text.
    let out = claude(false);
    assert!(stdout(&out).contains("Signed in\n"), "{}", stdout(&out));
    assert!(!stdout(&out).contains(&address) && !stderr(&out).contains(&address));
    let mut signed_out = larp(&f, &["cc", "status", "claude-1", "--json"]);
    signed_out.env("LARPCC_FAKE_STDOUT", r#"{"loggedIn":false}"#);
    assert_eq!(
        envelope(&exec(signed_out, 0))["data"]["account"]["state"],
        "signed_out"
    );
    // A duplicate key at any depth makes the JSON unparseable: nulls, state from the exit.
    let mut duplicate = larp(&f, &["cc", "status", "claude-1", "--json"]);
    duplicate.env(
        "LARPCC_FAKE_STDOUT",
        format!(r#"{{"email":"{address}","subscriptionType":"max","x":{{"a":1,"a":2}}}}"#),
    );
    assert_eq!(
        envelope(&exec(duplicate, 0))["data"]["account"],
        json!({"state":"signed_in","email":null,"plan":null,"unverified":true})
    );

    // Codex: `codex login status` decides the state; app-server account/read adds the rest.
    let home = f.root.join("profiles/1/cli");
    let codex = |scenario: Option<&str>| {
        let path = home.join("account-scenario");
        let _ = fs::remove_file(&path);
        if let Some(scenario) = scenario {
            create_file(&path, scenario.as_bytes());
        }
        let out = exec(larp(&f, &["cc", "status", "work", "--json"]), 0);
        assert!(out.stderr.is_empty(), "{}", stderr(&out));
        envelope(&out)["data"]["account"].clone()
    };
    // Without the stage 11 LIVE consent no app-server session starts.
    assert_eq!(
        codex(Some("chatgpt")),
        json!({"state":"signed_in","email":null,"plan":null,"unverified":true})
    );
    assert!(!home.join("usage-child").exists());
    f.larp_json(
        &[
            "cc",
            "settings",
            "usage",
            "live",
            "on",
            "--acknowledge-risk",
            "--json",
        ],
        0,
    );
    assert_eq!(
        codex(Some("chatgpt")),
        json!({"state":"signed_in","email":"person@example.test","plan":"plus","unverified":true})
    );
    for scenario in [Some("apikey"), Some("hostile"), Some("signed-out"), None] {
        assert_eq!(
            codex(scenario),
            json!({"state":"signed_in","email":null,"plan":null,"unverified":true}),
            "{scenario:?}"
        );
    }
    create_file(&home.join("account-scenario"), b"chatgpt");
    let out = exec(larp(&f, &["cc", "status", "work"]), 0);
    assert!(!stdout(&out).contains("person@") && !stderr(&out).contains("person@"));
    // Signed out by exit code: no app-server session is started.
    fs::remove_file(home.join("usage-child")).unwrap();
    let mut command = larp(&f, &["cc", "status", "work", "--json"]);
    command.env("LARPCC_FAKE_EXIT", "1");
    assert_eq!(
        envelope(&exec(command, 0))["data"]["account"]["state"],
        "signed_out"
    );
    assert!(!home.join("usage-child").exists());
    // Opt-in off: not qualified, no client at all.
    opt_in(&f, false);
    assert_eq!(codex(Some("chatgpt"))["state"], "not_qualified");
    assert!(!home.join("usage-child").exists());
}
