// Stage 29c: atomic alias replace, rename and refresh through the shipped binary.
// Interrupted phases are covered by the registry unit tests (`stage29c_interrupted_*`).
#![cfg(unix)]
mod common;
use common::*;
use serde_json::{Value, json};
use std::fs;

fn setup() -> Fixture {
    let f = Fixture::new();
    for (name, provider) in [("claude-work", "codex"), ("codex-45", "claude")] {
        f.larp_json(
            &[
                "cc",
                "profile",
                "add",
                name,
                "--provider",
                provider,
                "--json",
            ],
            0,
        );
    }
    f
}
fn example(command: &str) -> Value {
    let all: Vec<Value> =
        serde_json::from_str(include_str!("../../../docs/contracts/cli-v1.examples.json")).unwrap();
    all.into_iter().find(|e| e["command"] == command).unwrap()
}
fn states(f: &Fixture) -> Vec<String> {
    f.larp_json(&["cc", "alias", "list", "--json"], 0)["data"]["aliases"]
        .as_array()
        .unwrap()
        .iter()
        .map(|a| format!("{}:{}:{}", a["name"], a["profile_id"], a["state"]).replace('"', ""))
        .collect()
}

#[test]
fn stage29c_alias_replace_rename_and_refresh_shapes() {
    let f = setup();
    f.larp_json(
        &["cc", "alias", "add", "codex-45", "claude-work", "--json"],
        0,
    );
    let refused = f.larp_json(&["cc", "alias", "add", "codex-45", "codex-45", "--json"], 1);
    assert_eq!(refused["error"]["code"], "conflict");
    let replaced = f.larp_json(
        &[
            "cc",
            "alias",
            "add",
            "codex-45",
            "codex-45",
            "--replace",
            "--json",
        ],
        0,
    );
    assert_eq!(replaced["command"], "alias.add");
    assert_eq!(
        replaced["data"],
        json!({"changed":true,"profile_id":"2","name":"codex-45","warnings":[]})
    );
    let same = f.larp_json(
        &[
            "cc",
            "alias",
            "add",
            "codex-45",
            "codex-45",
            "--replace",
            "--json",
        ],
        0,
    );
    assert_eq!(same["data"]["changed"], false);
    assert_eq!(same["revision"], replaced["revision"]);
    assert_eq!(states(&f), ["codex-45:2:ok"]);

    let usage = f.larp_json(
        &["cc", "alias", "rename", "codex-45", "claude", "--json"],
        2,
    );
    assert_eq!(usage["error"]["code"], "usage");
    assert_eq!(usage["command"], "alias.rename");
    let renamed = f.larp_json(&["cc", "alias", "rename", "codex-45", "next", "--json"], 0);
    assert_eq!(
        renamed["data"],
        json!({"changed":true,"profile_id":"2","name":"next","warnings":[]})
    );
    assert_eq!(renamed["data"], example("alias.rename")["data"]);
    assert!(!f.launcher("codex-45").exists() && !f.alias_receipt("codex-45").exists());
    assert_eq!(states(&f), ["next:2:ok"]);
    let missing = f.larp_json(&["cc", "alias", "rename", "codex-45", "x", "--json"], 1);
    assert_eq!(missing["error"]["code"], "not_found");

    let larp = f.install_larp();
    let nothing = f.larp_json(&["cc", "alias", "refresh", "--json"], 0);
    assert_eq!(
        nothing["data"],
        json!({"changed":false,"refreshed":[],"skipped":[],"warnings":[]})
    );
    assert_eq!(
        stdout(&exec(f.command_for(&larp, &["cc", "alias", "refresh"]), 0)),
        "No aliases needed a refresh.\n"
    );
    // A Larp update publishes a new image over the same path.
    let next = larp.with_extension("next");
    copy_executable(&larp, &next);
    fs::rename(&next, &larp).unwrap();
    assert_eq!(states(&f), ["next:2:incompatible"]);
    let refreshed = f.larp_json(&["cc", "alias", "refresh", "--json"], 0);
    assert_eq!(refreshed["command"], "alias.refresh");
    assert_eq!(refreshed["data"], example("alias.refresh")["data"]);
    assert_eq!(
        refreshed["data"],
        json!({"changed":true,"refreshed":["next"],"skipped":[],"warnings":[]})
    );
    assert_eq!(states(&f), ["next:2:ok"]);
    assert!(!f.root.join("share-journal.json").exists());
    // Human output names what changed.
    let next = larp.with_extension("next");
    copy_executable(&larp, &next);
    fs::rename(&next, &larp).unwrap();
    assert_eq!(
        stdout(&exec(f.command_for(&larp, &["cc", "alias", "refresh"]), 0)),
        "Refreshed aliases: next.\n"
    );
    assert_eq!(
        stdout(&exec(
            f.command_for(&larp, &["cc", "alias", "rename", "next", "other"]),
            0
        )),
        "Renamed alias to other (profile id 2).\n"
    );
}
