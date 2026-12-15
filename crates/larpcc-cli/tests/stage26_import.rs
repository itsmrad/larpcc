//! Stage 26: importing skills and MCP servers from existing homes. Synthetic
//! homes only: the fixture points HOME, CLAUDE_CONFIG_DIR and CODEX_HOME at
//! temp dirs. Credential, session and history files are FIFOs (a blocking open
//! would hang), and nothing outside the data root may change.
#![cfg(unix)]
mod common;
use common::{Fixture, create_directory, create_file};
use serde_json::Value;
use std::{
    collections::BTreeMap,
    fs,
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
    time::SystemTime,
};

fn fifo(path: &Path) {
    let _ = fs::remove_file(path);
    let c = std::ffi::CString::new(path.as_os_str().as_encoded_bytes()).unwrap();
    // SAFETY: `c` is a valid NUL-terminated path for the duration of the call.
    assert_eq!(unsafe { libc::mkfifo(c.as_ptr(), 0o600) }, 0);
}

fn claude(f: &Fixture) -> PathBuf {
    f.temp.path().join("claude")
}
fn codex(f: &Fixture) -> PathBuf {
    f.temp.path().join("codex")
}
fn agents(f: &Fixture) -> PathBuf {
    f.temp.path().join("home/.agents/skills")
}

/// Credential, session and history sentinels in every home are FIFOs.
fn prepared() -> Fixture {
    let f = Fixture::new();
    f.install_larp();
    for home in [claude(&f), codex(&f), f.temp.path().join("home")] {
        for name in [".credentials.json", "auth.json", "history.jsonl"] {
            fifo(&home.join(name));
        }
    }
    create_directory(&claude(&f).join("sessions"));
    fifo(&claude(&f).join("sessions/current.jsonl"));
    create_directory(&codex(&f).join("sessions"));
    fifo(&codex(&f).join("sessions/rollout.jsonl"));
    f
}

fn mkdirs(path: &Path) {
    let mut missing: Vec<_> = path.ancestors().take_while(|p| !p.exists()).collect();
    missing.reverse();
    for dir in missing {
        create_directory(dir);
    }
}

fn skill(dir: &Path, body: &str) {
    mkdirs(dir);
    create_file(&dir.join("SKILL.md"), body.as_bytes());
}

type Snapshot = BTreeMap<PathBuf, (u64, Vec<u8>, u32, SystemTime)>;

/// Everything outside the data root and the installed larp. FIFOs are never opened.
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

fn larp(f: &Fixture, args: &[&str], code: i32) -> Value {
    let args: Vec<_> = args.iter().copied().chain(["--json"]).collect();
    f.larp_json(&args, code)
}

fn by_id<'a>(items: &'a Value, id: &str) -> &'a Value {
    items["data"]["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|i| i["id"] == id)
        .unwrap_or_else(|| panic!("{id} missing: {items}"))
}

/// All bytes stored under the data root.
fn root_bytes(f: &Fixture) -> Vec<u8> {
    fn walk(path: &Path, out: &mut Vec<u8>) {
        for entry in fs::read_dir(path).unwrap() {
            let path = entry.unwrap().path();
            let meta = fs::symlink_metadata(&path).unwrap();
            if meta.is_dir() {
                walk(&path, out);
            } else if meta.is_file() {
                out.extend(fs::read(&path).unwrap());
            }
        }
    }
    let mut out = Vec::new();
    if f.root.exists() {
        walk(&f.root, &mut out);
    }
    out
}

fn contains(haystack: &[u8], needle: &str) -> bool {
    haystack
        .windows(needle.len())
        .any(|w| w == needle.as_bytes())
}

#[test]
fn stage26_skills_scan_copy_and_rescan() {
    let f = prepared();
    let claude_skills = claude(&f).join("skills");
    skill(
        &claude_skills.join("review"),
        "---\nname: review\n---\nReview.\n",
    );
    create_file(&claude_skills.join("review/notes.md"), b"notes\n");
    // skills.sh default layout: Claude entry is a symlink to the canonical copy.
    skill(&agents(&f).join("frontend"), "---\nname: frontend\n---\n");
    std::os::unix::fs::symlink(agents(&f).join("frontend"), claude_skills.join("frontend"))
        .unwrap();
    // Dot and credential-shaped entries are skipped unopened.
    fifo(&claude_skills.join(".hidden"));
    fifo(&claude_skills.join("auth.json"));
    skill(&codex(&f).join("skills/.system/builtin"), "system\n");
    mkdirs(&codex(&f).join("skills/no-entry"));
    skill(&agents(&f).join("Bad.Name"), "bad\n");
    // A credential name inside a package refuses it before any file is opened.
    skill(&agents(&f).join("leaky"), "leaky\n");
    fifo(&agents(&f).join("leaky/auth.json"));
    create_file(&agents(&f).join("plain-file"), b"x\n");
    let before = snapshot(&f);

    let scan = larp(&f, &["cc", "skills", "import", "--scan"], 0);
    assert_eq!(scan["command"], "skills.import.scan");
    assert_eq!(scan["revision"], "0");
    let sources = scan["data"]["sources"].as_array().unwrap();
    let ids: Vec<_> = sources.iter().map(|s| s["id"].as_str().unwrap()).collect();
    assert_eq!(ids, ["claude", "codex", "agents"]);
    assert!(sources.iter().all(|s| s["state"] == "ok"), "{scan}");
    assert_eq!(sources[0]["path"], claude_skills.to_str().unwrap());
    let items = scan["data"]["items"].as_array().unwrap();
    let listed: Vec<_> = items.iter().map(|i| i["id"].as_str().unwrap()).collect();
    assert!(
        !listed
            .iter()
            .any(|id| id.contains("hidden") || id.contains("auth") || id.contains("system"))
    );
    assert_eq!(by_id(&scan, "claude:review")["state"], "new");
    assert_eq!(by_id(&scan, "claude:review")["files"], 2);
    assert_eq!(by_id(&scan, "claude:frontend")["reason"], "symlink");
    assert_eq!(by_id(&scan, "agents:frontend")["state"], "new");
    assert_eq!(by_id(&scan, "agents:leaky")["reason"], "unsafe_path");
    assert_eq!(by_id(&scan, "agents:plain-file")["reason"], "not_directory");
    assert_eq!(by_id(&scan, "codex:no-entry")["reason"], "missing_skill_md");
    let bad = items.iter().find(|i| i["name"].is_null()).unwrap();
    assert_eq!(bad["reason"], "name");
    assert!(bad["id"].as_str().unwrap().starts_with("agents:~"));
    // Ordered by source, then ID tail.
    let keys: Vec<_> = items
        .iter()
        .map(|i| {
            let id = i["id"].as_str().unwrap();
            (
                ids.iter().position(|s| *s == i["source"]).unwrap(),
                id.split_once(':').unwrap().1.to_owned(),
            )
        })
        .collect();
    let mut sorted = keys.clone();
    sorted.sort();
    assert_eq!(keys, sorted);

    // Usage and refusal codes.
    for args in [
        &["cc", "skills", "import"][..],
        &["cc", "skills", "import", "--scan", "claude:review"],
        &["cc", "skills", "import", "nope"],
        &["cc", "skills", "import", "claude:review", "claude:review"],
        &["cc", "skills", "import", "project-000000000000:x"],
    ] {
        let e = larp(&f, args, 2);
        assert_eq!(e["error"]["code"], "usage", "{args:?}");
        assert!(e["command"].as_str().unwrap().starts_with("skills.import"));
    }
    let stale = larp(
        &f,
        &[
            "cc",
            "skills",
            "import",
            "claude:review",
            "--expected-revision",
            "9",
        ],
        1,
    );
    assert_eq!(stale["error"]["code"], "conflict");
    let missing = larp(&f, &["cc", "skills", "import", "claude:absent"], 1);
    assert_eq!(missing["error"]["code"], "import_not_found");
    let unsupported = larp(
        &f,
        &["cc", "skills", "import", "claude:review", "agents:leaky"],
        1,
    );
    assert_eq!(unsupported["error"]["code"], "import_unsupported");
    // Refusals happen before the first write.
    assert_eq!(
        larp(&f, &["cc", "skills", "list"], 0)["data"]["skills"],
        serde_json::json!([])
    );

    let imported = larp(
        &f,
        &[
            "cc",
            "skills",
            "import",
            "claude:review",
            "agents:frontend",
            "--expected-revision",
            "0",
        ],
        0,
    );
    assert_eq!(imported["command"], "skills.import");
    let names: Vec<_> = imported["data"]["imported"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| i["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["review", "frontend"]);
    assert_eq!(
        imported["data"]["imported"][0]["sha256"],
        by_id(&scan, "claude:review")["sha256"]
    );
    let revision = imported["revision"].as_str().unwrap().to_owned();
    assert_ne!(revision, "0");
    // Copied, never linked.
    for name in ["review", "frontend"] {
        let stored = f.root.join("shared/skills").join(name);
        let meta = fs::symlink_metadata(&stored).unwrap();
        assert!(meta.is_dir() && !meta.file_type().is_symlink());
        assert!(
            fs::symlink_metadata(stored.join("SKILL.md"))
                .unwrap()
                .is_file()
        );
    }
    let list = larp(&f, &["cc", "skills", "list"], 0);
    assert_eq!(list["data"]["skills"].as_array().unwrap().len(), 2);
    assert_eq!(snapshot(&f), before, "sources must stay untouched");

    // Idempotent: a re-scan shows imported items; importing again changes nothing.
    let rescan = larp(&f, &["cc", "skills", "import", "--scan"], 0);
    assert_eq!(rescan["revision"], revision.as_str());
    assert_eq!(by_id(&rescan, "claude:review")["state"], "imported");
    assert_eq!(by_id(&rescan, "agents:frontend")["state"], "imported");
    let again = larp(
        &f,
        &[
            "cc",
            "skills",
            "import",
            "claude:review",
            "--expected-revision",
            &revision,
        ],
        0,
    );
    assert_eq!(again["data"]["imported"], serde_json::json!([]));
    assert_eq!(again["data"]["unchanged"][0]["id"], "claude:review");
    assert_eq!(again["revision"], revision.as_str());

    // A changed source is reported and refused; the catalog keeps the original.
    fs::write(claude_skills.join("review/notes.md"), b"edited\n").unwrap();
    let changed = larp(&f, &["cc", "skills", "import", "--scan"], 0);
    assert_eq!(by_id(&changed, "claude:review")["state"], "changed");
    let refused = larp(&f, &["cc", "skills", "import", "claude:review"], 1);
    assert_eq!(refused["error"]["code"], "import_changed");
    assert_eq!(
        fs::read(f.root.join("shared/skills/review/notes.md")).unwrap(),
        b"notes\n"
    );
}

fn write_configs(f: &Fixture, tool: &Path) -> PathBuf {
    let tool = tool.to_str().unwrap();
    let claude_json = serde_json::json!({
        "oauthAccount": {"emailAddress": "account-sentinel@example.invalid", "accountUuid": "ACCOUNT-UUID-SENTINEL"},
        "userID": "USER-ID-SENTINEL",
        "projects": {"/work": {"mcpServers": {"localonly": {"command": tool}}, "history": ["HISTORY-SENTINEL"]}},
        "mcpServers": {
            "search": {"command": tool, "args": ["--stdio"], "env": {
                "SEARCH_API_KEY": "sk-ant-api03-LITERALSECRETVALUE0123456789abcdefABCDEF",
                "SEARCH_REGION": "${SEARCH_REGION}"}},
            "docs": {"type": "http", "url": "https://docs.example.invalid/mcp", "headers": {"Authorization": "${DOCS_TOKEN}"}},
            "GitHub": {"type": "sse", "url": "https://gh.example.invalid/sse"},
            "npx-thing": {"command": "npx", "args": ["-y", "some-package"]},
            "wide-args": {"command": tool, "args": ["--port", "9000"]},
            "literal": {"type": "http", "url": "https://x.example.invalid/mcp", "headers": {"X-Key": "LITERAL-HEADER-SENTINEL"}},
            "socket": {"type": "ws", "url": "wss://ws.example.invalid/mcp"},
            "helper": {"command": tool, "oauth": {"clientId": "OAUTH-SENTINEL"}},
            "bad.name": {"command": tool}
        }
    });
    create_file(
        &claude(f).join(".claude.json"),
        claude_json.to_string().as_bytes(),
    );
    let toml = format!(
        "model = \"m\"\n[profiles.p]\ntoken = \"CODEX-OTHER-SENTINEL\"\n\n\
         [mcp_servers.tools]\ncommand = \"{tool}\"\nargs = [\"--stdio\"]\nenv_vars = [\"TOOLS_HOME\"]\n\
         env = {{ TOOLS_KEY = \"CODEX-ENV-SENTINEL\" }}\nstartup_timeout_sec = 20\n\n\
         [mcp_servers.tracker]\nurl = \"https://tracker.example.invalid/mcp\"\nbearer_token_env_var = \"TRACKER_TOKEN\"\n\n\
         [mcp_servers.remote]\nurl = \"https://remote.example.invalid/mcp\"\nenv_http_headers = {{ Authorization = \"REMOTE_TOKEN\" }}\n\n\
         [mcp_servers.static]\nurl = \"https://static.example.invalid/mcp\"\nhttp_headers = {{ X-Api-Key = \"STATIC-HEADER-SENTINEL\" }}\n\n\
         [mcp_servers.cwdy]\ncommand = \"{tool}\"\ncwd = \"/tmp\"\n"
    );
    create_file(&codex(f).join("config.toml"), toml.as_bytes());
    let project = f.temp.path().join("project");
    create_directory(&project);
    let mcp_json = serde_json::json!({"mcpServers": {"proj": {"type": "http", "url": "https://proj.example.invalid/mcp"}}});
    create_file(&project.join(".mcp.json"), mcp_json.to_string().as_bytes());
    project
}

const SENTINELS: [&str; 11] = [
    "account-sentinel",
    "ACCOUNT-UUID-SENTINEL",
    "USER-ID-SENTINEL",
    "HISTORY-SENTINEL",
    "localonly",
    "LITERALSECRETVALUE",
    "LITERAL-HEADER-SENTINEL",
    "OAUTH-SENTINEL",
    "CODEX-OTHER-SENTINEL",
    "CODEX-ENV-SENTINEL",
    "STATIC-HEADER-SENTINEL",
];

#[test]
fn stage26_mcp_scan_import_names_only() {
    let f = prepared();
    let tool = f.install_larp();
    let project = write_configs(&f, &tool);
    let project_arg = project.to_str().unwrap();
    let before = snapshot(&f);

    let args = [
        "cc",
        "mcp",
        "import",
        "--scan",
        "--project",
        project_arg,
        "--json",
    ];
    let output = common::exec(f.command_for(&tool, &args), 0);
    for sentinel in SENTINELS {
        assert!(!contains(&output.stdout, sentinel), "{sentinel} leaked");
    }
    let scan = common::envelope(&output);
    assert_eq!(scan["command"], "mcp.import.scan");
    let sources = scan["data"]["sources"].as_array().unwrap();
    assert_eq!(sources.len(), 3);
    assert!(sources.iter().all(|s| s["state"] == "ok"), "{scan}");
    assert_eq!(
        sources[0]["path"],
        claude(&f).join(".claude.json").to_str().unwrap()
    );
    assert_eq!(sources[1]["kind"], "codex_config");
    assert_eq!(sources[2]["kind"], "claude_project");
    let project_id = sources[2]["id"].as_str().unwrap().to_owned();
    assert!(project_id.starts_with("project-") && project_id.len() == 20);

    let search = by_id(&scan, "claude:search");
    assert_eq!(
        (search["state"].as_str(), search["transport"].as_str()),
        (Some("new"), Some("stdio"))
    );
    assert_eq!(
        search["env_refs"],
        serde_json::json!(["SEARCH_API_KEY", "SEARCH_REGION"])
    );
    assert_eq!(search["setup"], serde_json::json!(["SEARCH_API_KEY"]));
    assert_eq!(search["needs_setup"], true);
    assert_eq!(
        by_id(&scan, "claude:docs")["header_refs"],
        serde_json::json!(["Authorization"])
    );
    assert_eq!(by_id(&scan, "claude:docs")["needs_setup"], false);
    assert_eq!(by_id(&scan, "claude:github")["state"], "new");
    for (id, reason) in [
        ("claude:npx-thing", "command_path"),
        ("claude:wide-args", "args"),
        ("claude:literal", "literal_header"),
        ("claude:socket", "transport"),
        ("claude:helper", "option"),
        ("codex:tracker", "bearer_token"),
        ("codex:static", "literal_header"),
        ("codex:cwdy", "option"),
    ] {
        let item = by_id(&scan, id);
        assert_eq!(
            (item["state"].as_str(), item["reason"].as_str()),
            (Some("unsupported"), Some(reason)),
            "{id}"
        );
    }
    let opaque: Vec<_> = scan["data"]["items"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|i| i["name"].is_null())
        .collect();
    assert_eq!(opaque.len(), 1);
    assert_eq!(opaque[0]["reason"], "name");
    let tools = by_id(&scan, "codex:tools");
    assert_eq!(
        tools["env_refs"],
        serde_json::json!(["TOOLS_HOME", "TOOLS_KEY"])
    );
    assert_eq!(tools["setup"], serde_json::json!(["TOOLS_KEY"]));
    assert_eq!(
        by_id(&scan, "codex:remote")["header_refs"],
        serde_json::json!(["Authorization"])
    );
    let proj = format!("{project_id}:proj");
    assert_eq!(by_id(&scan, &proj)["state"], "new");

    let unsupported = larp(&f, &["cc", "mcp", "import", "codex:tracker"], 1);
    assert_eq!(unsupported["error"]["code"], "import_unsupported");
    let relative = larp(
        &f,
        &["cc", "mcp", "import", "--scan", "--project", "relative"],
        2,
    );
    assert_eq!(relative["error"]["code"], "usage");

    let imported = larp(
        &f,
        &[
            "cc",
            "mcp",
            "import",
            "claude:search",
            "claude:docs",
            "codex:tools",
            "codex:remote",
            &proj,
            "--project",
            project_arg,
            "--expected-revision",
            "0",
        ],
        0,
    );
    assert_eq!(
        imported["data"]["imported"].as_array().unwrap().len(),
        5,
        "{imported}"
    );
    assert_eq!(
        imported["data"]["imported"][0]["setup"],
        serde_json::json!(["SEARCH_API_KEY"])
    );
    let revision = imported["revision"].as_str().unwrap().to_owned();
    let list = larp(&f, &["cc", "mcp", "list"], 0);
    assert_eq!(list["data"]["servers"].as_array().unwrap().len(), 5);
    let stored = root_bytes(&f);
    for sentinel in SENTINELS {
        assert!(!contains(&stored, sentinel), "{sentinel} stored");
    }
    assert_eq!(snapshot(&f), before, "sources must stay untouched");

    let rescan = larp(&f, &["cc", "mcp", "import", "--scan"], 0);
    assert_eq!(by_id(&rescan, "claude:search")["state"], "imported");
    assert_eq!(by_id(&rescan, "codex:tools")["state"], "imported");
    let again = larp(
        &f,
        &[
            "cc",
            "mcp",
            "import",
            "claude:docs",
            "--expected-revision",
            &revision,
        ],
        0,
    );
    assert_eq!(again["data"]["unchanged"][0]["name"], "docs");
    assert_eq!(again["revision"], revision.as_str());
}

#[test]
fn stage26_adopted_home_drift_and_unreadable_configs() {
    let f = prepared();
    skill(&claude(&f).join("skills/review"), "review\n");
    let adopted = larp(&f, &["cc", "profile", "adopt", "claude"], 0);
    assert_eq!(adopted["data"]["adopted"][0]["provider"], "claude");
    let scan = larp(&f, &["cc", "skills", "import", "--scan"], 0);
    assert_eq!(scan["data"]["sources"][0]["state"], "ok");
    assert_eq!(by_id(&scan, "claude:review")["state"], "new");

    // Replace the adopted home: its sources are refused as drifted.
    fs::rename(claude(&f), f.temp.path().join("claude-old")).unwrap();
    create_directory(&claude(&f));
    let drifted = larp(&f, &["cc", "skills", "import", "--scan"], 0);
    assert_eq!(drifted["data"]["sources"][0]["state"], "refused");
    assert_eq!(drifted["data"]["sources"][0]["reason"], "drifted");
    let mcp = larp(&f, &["cc", "mcp", "import", "--scan"], 0);
    assert_eq!(mcp["data"]["sources"][0]["reason"], "drifted");
    let refused = larp(&f, &["cc", "skills", "import", "claude:review"], 1);
    assert_eq!(refused["error"]["code"], "import_unsupported");

    // Codex config: invalid TOML, then a FIFO config, are refused without hanging.
    create_file(&codex(&f).join("config.toml"), b"[mcp_servers.x\n");
    let invalid = larp(&f, &["cc", "mcp", "import", "--scan"], 0);
    assert_eq!(invalid["data"]["sources"][1]["reason"], "invalid");
    fifo(&codex(&f).join("config.toml"));
    let special = larp(&f, &["cc", "mcp", "import", "--scan"], 0);
    assert_eq!(special["data"]["sources"][1]["reason"], "unsafe_path");
    // Remote routing is refused before any read.
    let remote = common::exec(
        f.command_for(
            &f.install_larp(),
            &[
                "cc", "--host", "box", "skills", "import", "--scan", "--json",
            ],
        ),
        2,
    );
    assert_eq!(common::envelope(&remote)["error"]["code"], "unsupported");
}

#[test]
fn stage26_duplicates_limits_permissions_and_urls() {
    use std::os::unix::fs::PermissionsExt;
    let f = prepared();
    // Same name, different content in two sources: picking both is refused.
    skill(&claude(&f).join("skills/notes"), "claude notes\n");
    skill(&agents(&f).join("notes"), "agents notes\n");
    let dup = larp(
        &f,
        &["cc", "skills", "import", "claude:notes", "agents:notes"],
        1,
    );
    assert_eq!(dup["error"]["code"], "import_duplicate");
    assert_eq!(
        larp(&f, &["cc", "skills", "list"], 0)["data"]["skills"],
        serde_json::json!([])
    );

    // More than 256 entries refuses the whole source.
    for n in 0..257 {
        mkdirs(&codex(&f).join(format!("skills/s{n:03}")));
    }
    let many = larp(&f, &["cc", "skills", "import", "--scan"], 0);
    assert_eq!(many["data"]["sources"][1]["state"], "refused");
    assert_eq!(many["data"]["sources"][1]["reason"], "too_many");
    assert!(
        !many["data"]["items"]
            .as_array()
            .unwrap()
            .iter()
            .any(|i| i["source"] == "codex")
    );

    // A group-writable config is refused with a permissions reason and a fix.
    let config = codex(&f).join("config.toml");
    fs::write(
        &config,
        b"[mcp_servers.x]\nurl = \"https://x.example.invalid/mcp\"\n",
    )
    .unwrap();
    fs::set_permissions(&config, fs::Permissions::from_mode(0o620)).unwrap();
    let writable = larp(&f, &["cc", "mcp", "import", "--scan"], 0);
    assert_eq!(
        writable["data"]["sources"][1]["reason"],
        "writable_by_others"
    );
    let human = common::exec(
        f.command_for(&f.install_larp(), &["cc", "mcp", "import", "--scan"]),
        0,
    );
    assert!(common::stdout(&human).contains(&format!("chmod -R go-w '{}'", config.display())));
    fs::set_permissions(&config, fs::Permissions::from_mode(0o600)).unwrap();

    // A wrong URL path is `url`; `/w/app/` and `/w/app` are one project.
    let project = f.temp.path().join("app-project");
    create_directory(&project);
    let servers = serde_json::json!({"mcpServers": {
        "versioned": {"type": "http", "url": "https://host.example.invalid/v1/mcp"}}});
    create_file(&project.join(".mcp.json"), servers.to_string().as_bytes());
    let plain = project.to_str().unwrap().to_owned();
    let slashed = format!("{plain}/");
    let a = larp(
        &f,
        &["cc", "mcp", "import", "--scan", "--project", &plain],
        0,
    );
    let b = larp(
        &f,
        &["cc", "mcp", "import", "--scan", "--project", &slashed],
        0,
    );
    assert_eq!(a["data"]["sources"][2]["id"], b["data"]["sources"][2]["id"]);
    let id = format!(
        "{}:versioned",
        a["data"]["sources"][2]["id"].as_str().unwrap()
    );
    assert_eq!(by_id(&a, &id)["reason"], "url");
    let twice = larp(
        &f,
        &[
            "cc",
            "mcp",
            "import",
            "--scan",
            "--project",
            &plain,
            "--project",
            &slashed,
        ],
        2,
    );
    assert_eq!(twice["error"]["code"], "usage");
}

#[test]
fn stage26_skill_items_name_the_permission_problem() {
    use std::os::unix::fs::PermissionsExt;
    let f = prepared();
    let mode = |path: &Path, mode: u32| {
        fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
    };
    // A umask 002 copy: group-writable folders and files inside the package.
    let loose = agents(&f).join("loose");
    skill(&loose, "loose\n");
    mkdirs(&loose.join("docs"));
    create_file(&loose.join("docs/guide.md"), b"guide\n");
    for (path, m) in [
        (loose.clone(), 0o775),
        (loose.join("docs"), 0o775),
        (loose.join("SKILL.md"), 0o664),
        (loose.join("docs/guide.md"), 0o664),
    ] {
        mode(&path, m);
    }
    // Only a file deep inside is group-writable.
    let deep = agents(&f).join("deep");
    skill(&deep, "deep\n");
    mkdirs(&deep.join("a/b"));
    create_file(&deep.join("a/b/c.md"), b"c\n");
    mode(&deep.join("a/b/c.md"), 0o664);
    // A symlink inside the package, next to a group-writable file: the link wins.
    let linked = agents(&f).join("linked");
    skill(&linked, "linked\n");
    std::os::unix::fs::symlink(f.temp.path().join("elsewhere"), linked.join("ref")).unwrap();
    mode(&linked.join("SKILL.md"), 0o664);
    // A dot entry other than `.DS_Store` or `.git` is named.
    let dotted = agents(&f).join("dotted");
    skill(&dotted, "dotted\n");
    create_file(&dotted.join(".hidden"), b"x\n");

    let scan = larp(&f, &["cc", "skills", "import", "--scan"], 0);
    assert_eq!(scan["data"]["sources"][2]["state"], "ok");
    for (id, reason) in [
        ("agents:loose", "writable_by_others"),
        ("agents:deep", "writable_by_others"),
        ("agents:linked", "symlink"),
        ("agents:dotted", "hidden_entry"),
    ] {
        assert_eq!(by_id(&scan, id)["state"], "unsupported", "{id}");
        assert_eq!(by_id(&scan, id)["reason"], reason, "{id}");
    }
    let human = common::stdout(&common::exec(
        f.command_for(&f.install_larp(), &["cc", "skills", "import", "--scan"]),
        0,
    ))
    .to_owned();
    assert!(
        human.contains(&format!("chmod -R go-w '{}'", loose.display())),
        "{human}"
    );
    assert!(
        human.contains(&format!("chmod -R go-w '{}'", deep.display())),
        "{human}"
    );
    assert!(human.contains("is a symbolic link"), "{human}");

    // After the suggested fix the skill is importable.
    let fixed = std::process::Command::new("chmod")
        .args(["-R", "go-w"])
        .arg(&loose)
        .status()
        .unwrap();
    assert!(fixed.success());
    let rescan = larp(&f, &["cc", "skills", "import", "--scan"], 0);
    assert_eq!(by_id(&rescan, "agents:loose")["state"], "new");
    assert_eq!(by_id(&rescan, "agents:loose")["reason"], Value::Null);
}

#[test]
fn stage26_import_skips_ds_store_and_git() {
    let f = prepared();
    // `.DS_Store` files and a `.git` folder are skipped, at the top and nested.
    // FIFOs inside `.git` would refuse the package if it were entered.
    let repo = agents(&f).join("repo");
    skill(&repo, "repo\n");
    create_file(&repo.join(".DS_Store"), b"DSSTORE-SENTINEL");
    mkdirs(&repo.join(".git/objects"));
    create_file(&repo.join(".git/config"), b"GIT-SENTINEL");
    fifo(&repo.join(".git/HEAD"));
    fifo(&repo.join(".git/objects/pack"));
    mkdirs(&repo.join("docs"));
    create_file(&repo.join("docs/guide.md"), b"guide\n");
    create_file(&repo.join("docs/.DS_Store"), b"DSSTORE-SENTINEL");
    // A `.git` symlink is skipped, never followed (its target is a FIFO).
    let outside = f.temp.path().join("outside-git");
    fifo(&outside);
    let linked = agents(&f).join("linked-git");
    skill(&linked, "linked\n");
    std::os::unix::fs::symlink(&outside, linked.join(".git")).unwrap();
    // A `.git` regular file (a submodule or worktree pointer) is skipped unread.
    let pointer = agents(&f).join("submodule");
    skill(&pointer, "submodule\n");
    create_file(&pointer.join(".git"), b"gitdir: ../x GITFILE-SENTINEL\n");
    // A `.git` FIFO is neither skipped nor opened: it is a hidden entry.
    let odd = agents(&f).join("odd-git");
    skill(&odd, "odd\n");
    fifo(&odd.join(".git"));
    // Any other dot entry is `hidden_entry`, named in JSON and human output.
    let env = agents(&f).join("with-env");
    skill(&env, "env\n");
    mkdirs(&env.join("conf"));
    create_file(&env.join("conf/.env"), b"ENV-SENTINEL=1");

    let scan = larp(&f, &["cc", "skills", "import", "--scan"], 0);
    let repo_item = by_id(&scan, "agents:repo");
    assert_eq!(repo_item["state"], "new", "{scan}");
    assert_eq!(repo_item["files"], 2);
    assert_eq!(repo_item["skipped_entries"], 3);
    assert_eq!(repo_item["hidden_entry"], Value::Null);
    let pointer_item = by_id(&scan, "agents:submodule");
    assert_eq!(pointer_item["state"], "new", "{scan}");
    assert_eq!(pointer_item["files"], 1);
    assert_eq!(pointer_item["skipped_entries"], 1);
    assert_eq!(by_id(&scan, "agents:odd-git")["reason"], "hidden_entry");
    assert_eq!(by_id(&scan, "agents:odd-git")["hidden_entry"], ".git");
    let linked_item = by_id(&scan, "agents:linked-git");
    assert_eq!(linked_item["state"], "new", "{scan}");
    assert_eq!(linked_item["skipped_entries"], 1);
    let env_item = by_id(&scan, "agents:with-env");
    assert_eq!(env_item["state"], "unsupported");
    assert_eq!(env_item["reason"], "hidden_entry");
    assert_eq!(env_item["hidden_entry"], "conf/.env");
    assert_eq!(env_item["skipped_entries"], Value::Null);
    let human = common::stdout(&common::exec(
        f.command_for(&f.install_larp(), &["cc", "skills", "import", "--scan"]),
        0,
    ));
    assert!(
        human.contains("It contains a hidden file or folder (conf/.env), which Larp CC doesn't import. Remove it, or import the skill by hand."),
        "{human}"
    );

    let imported = larp(
        &f,
        &[
            "cc",
            "skills",
            "import",
            "agents:repo",
            "agents:linked-git",
            "agents:submodule",
            "--expected-revision",
            "0",
        ],
        0,
    );
    assert_eq!(imported["data"]["imported"].as_array().unwrap().len(), 3);
    let stored = root_bytes(&f);
    assert!(contains(&stored, "guide\n"));
    for sentinel in [
        "DSSTORE-SENTINEL",
        "GIT-SENTINEL",
        "GITFILE-SENTINEL",
        "ENV-SENTINEL",
    ] {
        assert!(!contains(&stored, sentinel), "{sentinel} copied");
    }
    let rescan = larp(&f, &["cc", "skills", "import", "--scan"], 0);
    assert_eq!(by_id(&rescan, "agents:repo")["state"], "imported");
    assert_eq!(by_id(&rescan, "agents:linked-git")["state"], "imported");

    // Plain `skills add` keeps refusing every dot entry.
    let add = larp(
        &f,
        &[
            "cc",
            "skills",
            "add",
            repo.to_str().unwrap(),
            "--name",
            "repo-added",
        ],
        1,
    );
    assert_eq!(add["ok"], false, "{add}");
}

#[test]
fn stage26_hint_paths_use_the_folder_name_and_are_quoted() {
    use std::os::unix::fs::PermissionsExt;
    let f = prepared();
    // A HOME with a space and a quote, and a folder name in uppercase.
    let home = f.temp.path().join("Bob's home");
    mkdirs(&home);
    let loose = home.join(".agents/skills/Loose");
    skill(&loose, "loose\n");
    fs::set_permissions(&loose, fs::Permissions::from_mode(0o775)).unwrap();
    let mut command = f.command_for(&f.install_larp(), &["cc", "skills", "import", "--scan"]);
    command.env("HOME", &home);
    let human = common::stdout(&common::exec(command, 0));
    let quoted = format!("'{}'", loose.display().to_string().replace('\'', r"'\''"));
    assert!(
        quoted.contains(r"Bob'\''s home/.agents/skills/Loose'"),
        "{quoted}"
    );
    assert!(
        human.contains("agents:loose  unsupported (writable_by_others)"),
        "{human}"
    );
    assert!(
        human.contains(&format!("chmod -R go-w {quoted} ")),
        "{human}"
    );
    // The JSON is unchanged: no path field on items.
    let mut command = f.command_for(
        &f.install_larp(),
        &["cc", "skills", "import", "--scan", "--json"],
    );
    command.env("HOME", &home);
    let json: Value = serde_json::from_slice(&common::exec(command, 0).stdout).unwrap();
    let item = by_id(&json, "agents:loose");
    assert_eq!(item["reason"], "writable_by_others");
    assert!(item.get("path").is_none());
}

#[test]
fn stage26_unprintable_home_paths_are_not_printed() {
    use std::os::unix::fs::PermissionsExt;
    let f = prepared();
    // ESC, BEL and a newline in HOME must never reach the terminal.
    let home = f.temp.path().join("h\x1b]0;owned\x07\nfake line");
    mkdirs(&home);
    let loose = home.join(".agents/skills/loose");
    skill(&loose, "loose\n");
    fs::set_permissions(&loose, fs::Permissions::from_mode(0o775)).unwrap();
    let mut command = f.command_for(&f.install_larp(), &["cc", "skills", "import", "--scan"]);
    command.env("HOME", &home);
    let output = common::exec(command, 0);
    let human = common::stdout(&output);
    assert!(
        output
            .stdout
            .iter()
            .all(|&b| b == b'\n' || (0x20..=0x7e).contains(&b)),
        "{human:?}"
    );
    assert!(
        !human.lines().any(|l| l.starts_with("fake line")),
        "{human}"
    );
    assert!(
        human.contains("Source agents: <path with unprintable characters> [ok]"),
        "{human}"
    );
    assert!(
        human.contains("agents:loose  unsupported (writable_by_others)"),
        "{human}"
    );
    assert!(
        human.contains(
            "Other users can write to it. Fix the permissions, then scan again. Path: <path with unprintable characters>"
        ),
        "{human}"
    );
    assert!(!human.contains("chmod"), "{human}");
}
