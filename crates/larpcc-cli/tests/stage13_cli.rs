mod common;

use common::{Fixture, capture, create_file};
use serde_json::{Value, json};
use std::{fs, thread};

fn json_run(fixture: &Fixture, args: &[&str], expected: i32) -> Value {
    json_output(
        fixture.command(&[&["--json", "cc"][..], args].concat()),
        args,
        expected,
    )
}

fn json_output(command: std::process::Command, args: &[&str], expected: i32) -> Value {
    let output = capture(command).unwrap();
    assert!(output.stderr.is_empty(), "{args:?}");
    assert_eq!(
        output.status.code(),
        Some(expected),
        "{args:?}: {:?}",
        output.stdout
    );
    assert_eq!(output.stdout.last(), Some(&b'\n'));
    assert_eq!(
        output.stdout.iter().filter(|&&byte| byte == b'\n').count(),
        1
    );
    serde_json::from_slice(&output.stdout).unwrap()
}

#[test]
fn stage13_hosts_crud_exact_fixtures_and_no_ssh() {
    let fixture = Fixture::new();
    let examples: Vec<Value> =
        serde_json::from_str(include_str!("../../../docs/contracts/cli-v1.examples.json")).unwrap();
    let find = |command| {
        examples
            .iter()
            .find(|value| value["ok"] == true && value["command"] == command)
            .unwrap()
    };

    let fresh = json_run(&fixture, &["host", "list", "--expected-revision", "0"], 0);
    assert_eq!(
        fresh,
        json!({"schema":1,"command":"host.list","ok":true,"revision":"0","data":{"hosts":[]}})
    );
    assert!(!fixture.root.exists());
    let private_path = if cfg!(windows) {
        r"C:\example\keys\dev-vm"
    } else {
        "/example/keys/dev-vm"
    };
    let with = |args: &[&str], exit| json_run(&fixture, args, exit);
    let added = with(
        &["host", "add", "codex-45", "--ssh-config-host", "work.vm"],
        0,
    );
    let mut expected = find("host.add").clone();
    expected["data"]["name"] = json!("codex-45");
    assert_eq!(added, expected);
    let mut expected = find("host.show").clone();
    expected["data"]["host"]["name"] = json!("codex-45");
    assert_eq!(with(&["host", "show", "codex-45"], 0), expected);
    assert_eq!(
        with(
            &["host", "add", "codex-45", "--ssh-config-host", "work.vm"],
            1
        )["error"]["code"],
        "conflict"
    );
    let _ = with(
        &[
            "host",
            "add",
            "claude-work",
            "--ssh",
            "dev@sandbox.example:2222",
            "--larp",
            "/opt/Larp Tools/larp",
            "--identity-file",
            private_path,
        ],
        0,
    );
    let mut expected = find("host.list").clone();
    expected["data"]["hosts"][0]["name"] = json!("claude-work");
    expected["data"]["hosts"][0]["identity_file"] = json!(private_path);
    expected["data"]["hosts"][1]["name"] = json!("codex-45");
    assert_eq!(with(&["host", "list"], 0), expected);
    assert_eq!(
        with(
            &["host", "show", "claude-work", "--expected-revision", "1"],
            1
        )["error"]["code"],
        "conflict"
    );
    assert_eq!(
        with(&["host", "remove", "claude-work"], 2)["error"]["code"],
        "usage"
    );
    let remove = with(&["host", "remove", "claude-work", "--yes"], 0);
    let mut expected = find("host.remove").clone();
    expected["data"]["name"] = json!("claude-work");
    expected["revision"] = json!("3");
    assert_eq!(remove, expected);
    assert!(!fixture.root.join("registry.json").exists());
}

#[test]
fn stage13_hosts_strict_files_and_concurrent_name_reuse() {
    let fixture = Fixture::new();
    let root = fixture.root.clone();
    thread::scope(|scope| {
        let add = || {
            capture(fixture.command(&[
                "--json",
                "cc",
                "host",
                "add",
                "claude-work",
                "--ssh-config-host",
                "host.test",
            ]))
            .unwrap()
            .status
            .code()
            .unwrap()
        };
        let left = scope.spawn(add);
        let right = scope.spawn(add);
        let mut exits = [left.join().unwrap(), right.join().unwrap()];
        exits.sort_unstable();
        assert_eq!(exits, [0, 1]);
    });
    let path = root.join("hosts.json");
    let good = fs::read(&path).unwrap();
    let value: Value = serde_json::from_slice(&good).unwrap();
    assert_eq!(value["revision"], "1");
    for invalid in [
        json!({"version":1,"revision":"01","hosts":[]}),
        json!({"version":1,"revision":"18446744073709551616","hosts":[]}),
        json!({"version":1,"revision":"1","hosts":[value["hosts"][0],value["hosts"][0]]}),
        json!({"version":1,"revision":"1","hosts":[{"name":"claude-work","ssh":{"mode":"config","alias":"host.test"},"larp":null,"identity_file":null}]}),
        json!({"version":1,"revision":"1","hosts":[{"name":"claude-work","ssh":{"mode":"config","alias":"host.test","unknown":true},"larp":null,"larpcc_home":null,"identity_file":null}]}),
    ] {
        fs::write(&path, serde_json::to_vec(&invalid).unwrap()).unwrap();
        assert_eq!(
            json_run(&fixture, &["host", "list"], 1)["error"]["code"],
            "corrupt"
        );
    }
    fs::write(&path, [b'x'; 4096].repeat(257)).unwrap();
    assert_eq!(
        json_run(&fixture, &["host", "list"], 1)["error"]["code"],
        "corrupt"
    );
    fs::write(&path, &good).unwrap();
    assert_eq!(
        json_run(&fixture, &["host", "show", "claude-work"], 0)["revision"],
        "1"
    );
    assert!(!root.join("hosts.json.tmp").exists());
}

#[test]
fn stage13_revision_native_and_receiver_gates_before_effects() {
    let fixture = Fixture::new();
    let refused =
        |args, exit, error| assert_eq!(json_run(&fixture, args, exit)["error"]["code"], error);
    refused(
        &["--host", "claude-work", "run", "codex-45"][..],
        2,
        "json_native_io",
    );
    refused(
        &["--host", "claude-work", "login", "codex-45"][..],
        2,
        "json_native_io",
    );
    refused(
        &["--host", "claude-work", "doctor", "--detect-versions"][..],
        2,
        "unsupported",
    );
    refused(
        &[
            "--remote-request",
            "--host",
            "claude-work",
            "profile",
            "list",
        ][..],
        2,
        "unsupported",
    );
    refused(
        &[
            "--remote-request",
            "host",
            "add",
            "codex-45",
            "--ssh-config-host",
            "host.test",
        ][..],
        2,
        "unsupported",
    );
    refused(
        &["host", "catalog", "export", "skills", "codex-45"][..],
        2,
        "unsupported",
    );
    for (args, command) in [
        (&["show", "work", "--extras"][..], "profile.show.extras"),
        (
            &["display-name", "work", "Work"][..],
            "profile.display-name",
        ),
        (
            &["launch-args", "work", "--clear"][..],
            "profile.launch-args",
        ),
    ] {
        for route in [&["--host", "claude-work"][..], &["--remote-request"][..]] {
            let reply = json_run(&fixture, &[route, &["profile"], args].concat(), 2);
            assert_eq!(reply["error"]["code"], "unsupported");
            assert_eq!(reply["command"], command);
        }
    }
    assert!(!fixture.root.exists());
}

#[cfg(feature = "synthetic-launch")]
fn synthetic_ssh(fixture: &Fixture) -> (std::path::PathBuf, impl Fn(&[&str], i32) -> Value + '_) {
    use std::path::Path;

    let fake = fixture.temp.path().join("fake-ssh");
    common::create_directory(&fake);
    common::copy_executable(
        Path::new(env!("CARGO_BIN_EXE_larpcc-fake-ssh")),
        &fake.join(format!("ssh{}", std::env::consts::EXE_SUFFIX)),
    );
    let directory = fake.clone();
    let run = move |args: &[&str], expected| {
        let mut command = fixture.command_for(
            Path::new(env!("CARGO_BIN_EXE_larpcc-synthetic")),
            &[&["--json", "cc"][..], args].concat(),
        );
        command
            .env("LARPCC_STAGE13_FAKE_SSH_DIR", &directory)
            .env("PATH", &directory)
            .env("SSH_AUTH_SOCK", "synthetic agent socket");
        json_output(command, args, expected)
    };
    (fake, run)
}

#[test]
#[cfg(feature = "synthetic-launch")]
fn stage13_revision_forwarding_check_and_one_shot_mutation() {
    let fixture = Fixture::new();
    let target = Fixture::new();
    let (fake, run) = synthetic_ssh(&fixture);
    let replay = |name: &str, value: &Value| {
        fs::write(fake.join(name), format!("{value}\n")).unwrap();
    };
    run(
        &[
            "host",
            "add",
            "claude-work",
            "--ssh-config-host",
            "work.vm",
            "--larp",
            "/opt/Larp's tools/larp",
            "--larpcc-home",
            "/tmp/host $fixture",
        ],
        0,
    );
    assert_eq!(run(&["host", "list"], 0)["revision"], "1");
    assert_eq!(
        run(
            &[
                "--host",
                "claude-work",
                "--expected-host-revision=0",
                "profile",
                "list"
            ],
            1
        )["error"]["code"],
        "conflict"
    );
    assert!(!fake.join("version-checked").exists());

    let version = target.run(&["--json", "--version"], 0);
    fs::write(fake.join("probe-reply"), version.stdout).unwrap();
    fs::write(fake.join("scenario"), "reply").unwrap();
    assert_eq!(
        run(&["host", "check", "claude-work"], 0)["data"]["status"],
        "ok"
    );
    fs::remove_file(fake.join("calls")).unwrap();

    let target_profile = json_run(
        &target,
        &["profile", "add", "codex-45", "--provider", "codex"],
        0,
    );
    json_run(
        &fixture,
        &["profile", "add", "codex-45", "--provider", "claude"],
        0,
    );
    let expected = json_run(
        &target,
        &[
            "--remote-request",
            "profile",
            "show",
            "codex-45",
            "--expected-revision=1",
        ],
        0,
    );
    replay("reply", &expected);
    let forwarded = run(
        &[
            "--host",
            "claude-work",
            "profile",
            "show",
            "codex-45",
            "--expected-host-revision=1",
            "--expected-revision=1",
        ],
        0,
    );
    assert_eq!(forwarded, expected);
    assert_eq!(
        forwarded["data"]["id"],
        target_profile["data"]["profile_id"]
    );
    assert_eq!(forwarded["data"]["provider"], "codex");
    let argv: Value = serde_json::from_slice(&fs::read(fake.join("argv.json")).unwrap()).unwrap();
    assert_eq!(
        argv,
        json!([
            "-T",
            "-a",
            "-x",
            "-o",
            "BatchMode=yes",
            "-o",
            "ClearAllForwardings=yes",
            "-o",
            "LogLevel=ERROR",
            "-o",
            "ConnectTimeout=4",
            "--",
            "work.vm",
            "sh -s"
        ])
    );
    let script = fs::read_to_string(fake.join("script")).unwrap();
    assert!(script.contains("export LARPCC_HOME='/tmp/host $fixture' </dev/null\n"));
    assert!(script.ends_with("exec '/opt/Larp'\\''s tools/larp' '--json' '--remote-request' 'cc' 'profile' 'show' 'codex-45' '--expected-revision=1' </dev/null\n"));
    assert_eq!(
        fs::read_to_string(fake.join("calls")).unwrap(),
        "probe\nrequest\n"
    );

    #[cfg(unix)]
    {
        let local = json_run(&target, &["--remote-request", "usage", "codex-45"], 0);
        assert_eq!(local["data"]["requested_mode"], "local");
        replay("reply", &local);
        let usage = ["--host", "claude-work", "usage", "codex-45"];
        let result = run(&usage, 0);
        assert_eq!(result["data"]["profiles"][0]["mode"], "local");
        let mut bad = local;
        bad["data"]["profiles"][0]["mode"] = json!("live");
        replay("reply", &bad);
        assert_eq!(run(&usage, 1)["error"]["code"], "remote_output");
        let calls = fs::read(fake.join("calls")).unwrap();
        assert_eq!(
            run(&["--host", "claude-work", "usage", "--live"], 2)["error"]["code"],
            "unsupported"
        );
        assert_eq!(fs::read(fake.join("calls")).unwrap(), calls);
    }

    let stale = json_run(
        &target,
        &[
            "--remote-request",
            "profile",
            "rename",
            "codex-45",
            "claude-work",
            "--expected-revision=0",
        ],
        1,
    );
    replay("reply", &stale);
    fs::write(fake.join("exit"), "1").unwrap();
    let rename = [
        "--host",
        "claude-work",
        "profile",
        "rename",
        "codex-45",
        "claude-work",
        "--expected-revision=0",
    ];
    assert_eq!(run(&rename, 1)["error"]["code"], "conflict");
    assert_eq!(
        json_run(&target, &["profile", "show", "codex-45"], 0),
        expected
    );
    fs::remove_file(fake.join("calls")).unwrap();
    fs::write(fake.join("scenario"), "refusal").unwrap();
    let uncertain = run(&rename, 1);
    assert_eq!(uncertain["error"]["code"], "remote_outcome_unknown");
    assert!(!uncertain.to_string().contains("sentinel"));
    assert_eq!(
        fs::read_to_string(fake.join("calls")).unwrap(),
        "probe\nrequest\n"
    );

    run(&["host", "remove", "claude-work", "--yes"], 0);
    run(
        &[
            "host",
            "add",
            "claude-work",
            "--ssh-config-host",
            "different.vm",
        ],
        0,
    );
    assert_eq!(
        run(
            &[
                "--host",
                "claude-work",
                "--expected-host-revision=1",
                "profile",
                "list"
            ],
            1
        )["error"]["code"],
        "conflict"
    );
    assert_eq!(
        fs::read_to_string(fake.join("calls")).unwrap(),
        "probe\nrequest\n"
    );
}

#[test]
#[cfg(feature = "synthetic-launch")]
fn stage13_catalog_copy_stages_approved_bytes_in_both_directions() {
    let source = Fixture::new();
    let (fake, run) = synthetic_ssh(&source);
    let version = json!({"schema":1,"command":"version","ok":true,"revision":null,"data":{"version":"0.1.1"}});
    fs::write(fake.join("probe-reply"), format!("{version}\n")).unwrap();
    run(
        &[
            "host",
            "add",
            "claude-work",
            "--ssh",
            "fixture@host.test:2222",
        ],
        0,
    );
    let package = source.temp.path().join("package");
    common::create_directory(&package);
    create_file(&package.join("SKILL.md"), b"# Copy fixture\n");
    create_file(&package.join("data.bin"), b"\x00\xff");
    run(
        &[
            "skills",
            "add",
            package.to_str().unwrap(),
            "--name",
            "codex-45",
        ],
        0,
    );
    let list = run(&["host", "catalog", "list", "skills"], 0);
    let digest = list["data"]["entries"][0]["content_sha256"]
        .as_str()
        .unwrap();
    let copy = |from, to, source_revision, destination_revision| {
        [
            "host",
            "catalog",
            "copy",
            "skills",
            "codex-45",
            "--from",
            from,
            "--to",
            to,
            "--expected-source-revision",
            source_revision,
            "--expected-revision",
            destination_revision,
            "--sha256",
            digest,
        ]
    };
    let receipt = json!({"schema":1,"command":"host.catalog.import","ok":true,"revision":"1",
        "data":{"profile_id":null,"name":"codex-45","changed":true,"warnings":[]}});
    fs::write(fake.join("scenario"), "import").unwrap();
    fs::write(fake.join("reply"), format!("{receipt}\n")).unwrap();
    let copied = run(&copy("@local", "claude-work", "1", "0"), 0);
    assert_eq!(copied["data"]["changed"], true);
    assert_eq!(copied["revision"], "1");
    let frame = fs::read(fake.join("payload")).unwrap();
    let exported = capture(source.command(&[
        "--json",
        "--remote-request",
        "cc",
        "host",
        "catalog",
        "export",
        "skills",
        "codex-45",
        "--expected-revision=1",
    ]))
    .unwrap();
    assert!(exported.status.success());
    assert_eq!(frame, exported.stdout);
    assert_eq!(
        fs::read(fake.join("agent")).unwrap(),
        b"synthetic agent socket"
    );
    let argv: Vec<String> =
        serde_json::from_slice(&fs::read(fake.join("argv.json")).unwrap()).unwrap();
    assert_eq!(&argv[..3], ["-F", "none", "-T"]);
    assert!(
        argv.windows(2)
            .any(|args| args == ["-o", "StrictHostKeyChecking=yes"])
    );
    assert!(argv.ends_with(
        &["-l", "fixture", "-p", "2222", "--", "host.test", "sh -s"].map(str::to_owned)
    ));

    run(&["skills", "remove", "codex-45"], 0);
    fs::write(fake.join("scenario"), "reply").unwrap();
    fs::write(fake.join("reply"), frame).unwrap();
    let received = run(&copy("claude-work", "@local", "1", "2"), 0);
    assert_eq!(received["data"]["changed"], true);
    assert_eq!(received["revision"], "3");
    assert_eq!(
        fs::read(source.root.join("shared/skills/codex-45/data.bin")).unwrap(),
        b"\x00\xff"
    );
    let noop = run(&copy("claude-work", "@local", "1", "3"), 0);
    assert_eq!(noop["data"]["changed"], false);
    assert_eq!(noop["revision"], "3");
}

#[test]
fn stage13_catalog_local_sharing_inheritance_and_copy_route_rules() {
    let fixture = Fixture::new();
    let entry = "codex-45";
    let with = |args: &[&str], code| json_run(&fixture, args, code);
    let empty = with(&["host", "catalog", "list", "skills"], 0);
    assert_eq!(empty["revision"], "0");
    assert_eq!(empty["data"]["entries"], json!([]));
    let source = fixture.temp.path().join("package");
    common::create_directory(&source);
    create_file(&source.join("SKILL.md"), b"# Fixture\n");
    let added = with(
        &["skills", "add", source.to_str().unwrap(), "--name", entry],
        0,
    );
    let revision = added["revision"].as_str().unwrap();
    let shared = with(
        &[
            "host",
            "catalog",
            "share",
            "skills",
            entry,
            "on",
            "--expected-revision",
            revision,
        ],
        0,
    );
    assert_eq!(shared["data"]["changed"], true);
    let next = shared["revision"].as_str().unwrap();
    let list = with(
        &[
            "host",
            "catalog",
            "list",
            "skills",
            "--expected-revision",
            next,
        ],
        0,
    );
    assert_eq!(list["data"]["entries"][0]["all_machines"], true);
    let digest = list["data"]["entries"][0]["content_sha256"]
        .as_str()
        .unwrap();
    let noop = with(
        &[
            "host",
            "catalog",
            "share",
            "skills",
            entry,
            "on",
            "--expected-revision",
            next,
        ],
        0,
    );
    assert_eq!(noop["data"]["changed"], false);
    assert_eq!(noop["revision"], next);
    let profile = with(
        &["profile", "add", "claude-work", "--provider", "claude"],
        0,
    );
    let matrix = with(&["skills", "matrix"], 0);
    assert_eq!(matrix["data"]["rows"][0]["enabled"], json!([true]));
    let newer = profile["revision"].as_str().unwrap();
    let bad = with(
        &[
            "host",
            "catalog",
            "copy",
            "skills",
            entry,
            "--from",
            "@local",
            "--to",
            "@local",
            "--expected-source-revision",
            newer,
            "--expected-revision",
            newer,
            "--sha256",
            digest,
        ],
        2,
    );
    assert_eq!(bad["error"]["code"], "usage");

    with(&["profile", "display-name", "claude-work", "Work"], 0);
    assert_eq!(
        with(&["host", "catalog", "share", "skills", entry, "off"], 0)["data"]["changed"],
        true
    );
    assert_eq!(
        with(&["profile", "show", "claude-work", "--extras"], 0)["data"]["display_name"],
        "Work"
    );
}

#[test]
fn stage13_mcp_references_unset_name_without_server_launch() {
    let fixture = Fixture::new();
    let server = fixture
        .temp
        .path()
        .join(format!("fixture{}", std::env::consts::EXE_SUFFIX));
    // The receiver checks the file only. Its contents cannot be executed.
    create_file(&server, b"fixture");
    let env_ref = "LARPCC_STAGE13_UNSET_REFERENCE";
    let apply = json_run(
        &fixture,
        &[
            "--remote-request",
            "host",
            "catalog",
            "apply",
            "mcp",
            "codex-45",
            "--command",
            server.to_str().unwrap(),
            "--env-ref",
            env_ref,
            "--arg=--stdio",
            "--expected-revision",
            "0",
        ],
        0,
    );
    assert_eq!(apply["command"], "host.catalog.apply");
    assert_eq!(apply["data"]["changed"], true);
    let list = json_run(&fixture, &["mcp", "list"], 0);
    assert_eq!(
        list["data"]["servers"][0]["secret_refs"],
        json!([{"kind":"env","name":env_ref}])
    );
    let absent = fixture.temp.path().join("absent");
    let missing = json_run(
        &fixture,
        &[
            "--remote-request",
            "host",
            "catalog",
            "apply",
            "mcp",
            "claude-work",
            "--command",
            absent.to_str().unwrap(),
            "--env-ref",
            env_ref,
        ],
        1,
    );
    assert_eq!(missing["error"]["code"], "not_found");
    let unsupported = json_run(
        &fixture,
        &[
            "--remote-request",
            "host",
            "catalog",
            "apply",
            "mcp",
            "claude-work",
            "--command",
            server.to_str().unwrap(),
            "--env-ref",
            "fixture.invalid",
        ],
        1,
    );
    assert_eq!(unsupported["error"]["code"], "secret_reference");
    json_run(&fixture, &["mcp", "sync-all", "on"], 0);
    json_run(
        &fixture,
        &["profile", "add", "claude-work", "--provider", "claude"],
        0,
    );
    let new_entry = json_run(
        &fixture,
        &[
            "--remote-request",
            "host",
            "catalog",
            "apply",
            "mcp",
            "claude-work",
            "--url",
            "https://example.test/mcp",
        ],
        0,
    );
    assert_eq!(new_entry["data"]["changed"], true);
    let matrix = json_run(&fixture, &["mcp", "matrix"], 0);
    assert_eq!(
        matrix["data"]["rows"],
        json!([
            {"name":"claude-work","enabled":[true]},
            {"name":"codex-45","enabled":[true]}
        ])
    );
}

#[test]
fn stage13_skill_transfer_receiver_keeps_stage_private_and_accepts_verified_bytes() {
    use std::{
        io::{BufRead, BufReader, Read, Write},
        process::Stdio,
    };

    let source = Fixture::new();
    let target = Fixture::new();
    let denied = Fixture::new();
    let entry = "codex-45";
    let package = source.temp.path().join("package");
    common::create_directory(&package);
    common::create_directory(&package.join("support"));
    create_file(&package.join("SKILL.md"), b"# Test package\n");
    create_file(&package.join("support/data.bin"), b"\x00\xff\x03");
    let added = json_run(
        &source,
        &["skills", "add", package.to_str().unwrap(), "--name", entry],
        0,
    );
    let revision = added["revision"].as_str().unwrap();
    let list = json_run(&source, &["host", "catalog", "list", "skills"], 0);
    let digest = list["data"]["entries"][0]["content_sha256"]
        .as_str()
        .unwrap();
    let export = capture(source.command(&[
        "--json",
        "--remote-request",
        "cc",
        "host",
        "catalog",
        "export",
        "skills",
        entry,
        "--expected-revision",
        revision,
    ]))
    .unwrap();
    assert!(export.status.success());
    assert!(export.stderr.is_empty());
    assert!(export.stdout.starts_with(b"LARPCC-SKILLS/1\n"));
    let import = |fixture: &Fixture, payload: Option<&[u8]>, revision: &str, expected: i32| {
        let mut child = fixture
            .command(&[
                "--json",
                "--remote-request",
                "cc",
                "host",
                "catalog",
                "import",
                "skills",
                entry,
                "--expected-revision",
                revision,
                "--sha256",
                digest,
            ])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let mut stdout = BufReader::new(child.stdout.take().unwrap());
        let mut first = String::new();
        stdout.read_line(&mut first).unwrap();
        let mut input = child.stdin.take().unwrap();
        let data = if let Some(payload) = payload {
            assert_eq!(first, "LARPCC-IMPORT/1 READY\n");
            input.write_all(payload).unwrap();
            drop(input);
            let mut receipt = Vec::new();
            stdout.read_to_end(&mut receipt).unwrap();
            receipt
        } else {
            drop(input);
            first.into_bytes()
        };
        let result = child.wait_with_output().unwrap();
        assert!(result.stderr.is_empty());
        assert_eq!(result.status.code(), Some(expected), "{data:?}");
        serde_json::from_slice::<Value>(&data).unwrap()
    };
    let stale = import(&denied, None, "1", 1);
    assert_eq!(stale["error"]["code"], "conflict");
    assert!(!denied.root.exists());
    let corrupt = import(
        &denied,
        Some(&export.stdout[..export.stdout.len() - 1]),
        "0",
        1,
    );
    assert_eq!(corrupt["error"]["code"], "corrupt");
    assert!(!denied.root.exists());
    let imported = import(&target, Some(&export.stdout), "0", 0);
    assert_eq!(imported["data"]["changed"], true);
    assert_eq!(imported["command"], "host.catalog.import");
    let destination = target.root.join("shared/skills").join(entry);
    assert_eq!(
        fs::read(destination.join("SKILL.md")).unwrap(),
        b"# Test package\n"
    );
    assert_eq!(
        fs::read(destination.join("support/data.bin")).unwrap(),
        b"\x00\xff\x03"
    );
    let revision = imported["revision"].as_str().unwrap();
    let duplicate = import(&target, Some(&export.stdout), revision, 0);
    assert_eq!(duplicate["data"]["changed"], false);
    assert_eq!(duplicate["revision"], revision);
    assert!(!fs::read_dir(&target.root).unwrap().any(|entry| {
        entry
            .unwrap()
            .file_name()
            .to_string_lossy()
            .starts_with("skill-import-")
    }));
}
