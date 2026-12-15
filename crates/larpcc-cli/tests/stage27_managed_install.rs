#![cfg(all(unix, feature = "synthetic-launch"))]
//! Stage 27 managed installs against a local fake release server. Nothing here
//! contacts a real vendor: every origin is the loopback server below.
mod common;
use common::{Fixture, capture, envelope, stderr, stdout};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    fs,
    io::{Read, Write},
    net::TcpListener,
    os::unix::fs::PermissionsExt,
    path::Path,
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
};

#[derive(Clone)]
enum Reply {
    Ok(Vec<u8>),
    /// Announces the full length, sends half, then closes.
    Truncated(Vec<u8>),
}

struct Server {
    origin: String,
    routes: Arc<Mutex<HashMap<String, Reply>>>,
    hits: Arc<AtomicUsize>,
    log: Arc<Mutex<Vec<String>>>,
}

impl Server {
    fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        let routes: Arc<Mutex<HashMap<String, Reply>>> = Arc::default();
        let hits = Arc::new(AtomicUsize::new(0));
        let log: Arc<Mutex<Vec<String>>> = Arc::default();
        let (r, h, l) = (routes.clone(), hits.clone(), log.clone());
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { continue };
                let mut request = Vec::new();
                let mut byte = [0; 1];
                while !request.ends_with(b"\r\n\r\n") && stream.read(&mut byte).unwrap_or(0) == 1 {
                    request.push(byte[0]);
                }
                let line = String::from_utf8_lossy(&request);
                let path = line.split(' ').nth(1).unwrap_or("").to_owned();
                h.fetch_add(1, Ordering::SeqCst);
                l.lock().unwrap().push(path.clone());
                let reply = r.lock().unwrap().get(&path).cloned();
                let _ = match reply {
                    Some(Reply::Ok(body)) => stream
                        .write_all(format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len()).as_bytes())
                        .and_then(|()| stream.write_all(&body)),
                    Some(Reply::Truncated(body)) => stream
                        .write_all(format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len()).as_bytes())
                        .and_then(|()| stream.write_all(&body[..body.len() / 2])),
                    None => stream.write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"),
                };
            }
        });
        Self {
            origin,
            routes,
            hits,
            log,
        }
    }
    fn route(&self, path: &str, reply: Reply) {
        self.routes.lock().unwrap().insert(path.into(), reply);
    }
    fn hits(&self) -> usize {
        self.hits.load(Ordering::SeqCst)
    }
    fn requested(&self, path: &str) -> bool {
        self.log.lock().unwrap().iter().any(|p| p == path)
    }
}

fn hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// A native executable that is not larp itself, standing in for a vendor binary.
fn artifact() -> Vec<u8> {
    fs::read(env!("CARGO_BIN_EXE_larpcc-fake-provider")).unwrap()
}

const CLAUDE: &str = "/claude-code-releases";

fn claude_platform() -> &'static str {
    match std::env::consts::ARCH {
        "aarch64" => {
            if cfg!(target_os = "macos") {
                "darwin-arm64"
            } else {
                "linux-arm64"
            }
        }
        _ => {
            if cfg!(target_os = "macos") {
                "darwin-x64"
            } else {
                "linux-x64"
            }
        }
    }
}
fn codex_triple() -> String {
    let os = if cfg!(target_os = "macos") {
        "apple-darwin"
    } else {
        "unknown-linux-musl"
    };
    format!("{}-{os}", std::env::consts::ARCH)
}

fn publish_claude(server: &Server, version: &str, body: &[u8], checksum: &str) {
    let platform = claude_platform();
    server.route(
        &format!("{CLAUDE}/{version}/manifest.json"),
        Reply::Ok(
            json!({"version":version,"platforms":{platform:{"binary":"claude","checksum":checksum,"size":body.len()}}})
                .to_string()
                .into_bytes(),
        ),
    );
    server.route(
        &format!("{CLAUDE}/{version}/{platform}/claude"),
        Reply::Ok(body.to_vec()),
    );
}

fn setup() -> (Fixture, Server) {
    let fixture = Fixture::new();
    let server = Server::start();
    server.route(&format!("{CLAUDE}/stable"), Reply::Ok(b"1.2.3\n".to_vec()));
    server.route(&format!("{CLAUDE}/latest"), Reply::Ok(b"1.3.0\n".to_vec()));
    (fixture, server)
}

fn larp(fixture: &Fixture, server: &Server, args: &[&str]) -> std::process::Output {
    let mut command = fixture.command(args);
    command.env("LARPCC_SYNTHETIC_DOWNLOAD_ORIGIN", &server.origin);
    capture(command).unwrap()
}

fn json_run(fixture: &Fixture, server: &Server, args: &[&str], code: i32) -> Value {
    let output = larp(fixture, server, args);
    assert_eq!(
        output.status.code(),
        Some(code),
        "{}\n{}",
        stdout(&output),
        stderr(&output)
    );
    envelope(&output)
}

fn managed(fixture: &Fixture, provider: &str) -> std::path::PathBuf {
    fixture.root.join("managed").join(provider)
}

fn leftovers(dir: &Path) -> Vec<String> {
    fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| e.file_name().to_str().map(str::to_owned))
        .filter(|n| n != ".lock")
        .collect()
}

#[test]
fn install_requires_consent_before_any_network() {
    let (fixture, server) = setup();
    let value = json_run(
        &fixture,
        &server,
        &["--json", "cc", "provider", "install", "claude"],
        2,
    );
    assert_eq!(value["command"], "provider.install");
    assert_eq!(value["error"]["code"], "confirmation_required");
    assert_eq!(server.hits(), 0);
    assert!(!fixture.root.join("managed").exists());
    let human = larp(&fixture, &server, &["cc", "provider", "install", "claude"]);
    assert_eq!(human.status.code(), Some(2));
    assert!(stderr(&human).contains("--yes"), "{}", stderr(&human));
    assert_eq!(server.hits(), 0);
}

#[test]
fn install_verifies_then_binds_and_reuses_the_copy() {
    let (fixture, server) = setup();
    let body = artifact();
    publish_claude(&server, "1.2.3", &body, &hex(&body));
    let value = json_run(
        &fixture,
        &server,
        &["--json", "cc", "provider", "install", "claude", "--yes"],
        0,
    );
    assert_eq!(value["ok"], true, "{value}");
    let install = &value["data"]["install"];
    assert_eq!(install["version"], "1.2.3");
    assert_eq!(install["binding"], "bound");
    assert_eq!(install["qualified"], false);
    assert_eq!(install["already_installed"], false);
    assert_eq!(install["sha256"], hex(&body));
    assert_eq!(value["data"]["warnings"][0]["code"], "not_qualified");
    let exe = managed(&fixture, "claude").join("1.2.3/claude");
    assert_eq!(install["path"], exe.to_str().unwrap());
    assert_eq!(
        fs::metadata(&exe).unwrap().permissions().mode() & 0o7777,
        0o755
    );
    assert_eq!(fs::read(&exe).unwrap(), body);
    let receipt: Value =
        serde_json::from_slice(&fs::read(exe.with_file_name("install.json")).unwrap()).unwrap();
    assert_eq!(receipt["executable_sha256"], hex(&body));
    assert_eq!(leftovers(&managed(&fixture, "claude")), ["1.2.3"]);

    let list = json_run(&fixture, &server, &["--json", "cc", "provider", "list"], 0);
    assert!(list.to_string().contains(exe.to_str().unwrap()), "{list}");

    // A second install reuses the verified copy without downloading it again.
    let hits = server.hits();
    let again = json_run(
        &fixture,
        &server,
        &["--json", "cc", "provider", "install", "claude", "--yes"],
        0,
    );
    assert_eq!(again["data"]["install"]["already_installed"], true);
    assert_eq!(again["data"]["install"]["binding"], "unchanged");
    assert_eq!(again["data"]["changed"], false);
    assert_eq!(server.hits(), hits + 1, "only the stable pointer is read");
}

#[test]
fn checksum_mismatch_is_refused_and_cleaned_up() {
    let (fixture, server) = setup();
    let body = artifact();
    publish_claude(&server, "1.2.3", &body, &"0".repeat(64));
    let value = json_run(
        &fixture,
        &server,
        &["--json", "cc", "provider", "install", "claude", "--yes"],
        1,
    );
    assert_eq!(value["error"]["code"], "checksum_mismatch");
    assert!(server.requested(&format!("{CLAUDE}/1.2.3/{}/claude", claude_platform())));
    assert!(leftovers(&managed(&fixture, "claude")).is_empty());
    let list = json_run(&fixture, &server, &["--json", "cc", "provider", "list"], 0);
    assert!(!list.to_string().contains("managed"), "{list}");
}

#[test]
fn partial_download_is_cleaned_up() {
    let (fixture, server) = setup();
    let body = artifact();
    publish_claude(&server, "1.2.3", &body, &hex(&body));
    server.route(
        &format!("{CLAUDE}/1.2.3/{}/claude", claude_platform()),
        Reply::Truncated(body),
    );
    let value = json_run(
        &fixture,
        &server,
        &["--json", "cc", "provider", "install", "claude", "--yes"],
        1,
    );
    assert_eq!(value["error"]["code"], "network", "{value}");
    assert!(leftovers(&managed(&fixture, "claude")).is_empty());
}

#[test]
fn offline_and_unpublished_versions_have_clear_errors() {
    let (fixture, server) = setup();
    let value = json_run(
        &fixture,
        &server,
        &[
            "--json",
            "cc",
            "provider",
            "install",
            "claude",
            "--version",
            "9.9.9",
            "--yes",
        ],
        1,
    );
    assert_eq!(value["error"]["code"], "not_found");
    let bad = json_run(
        &fixture,
        &server,
        &[
            "--json",
            "cc",
            "provider",
            "install",
            "claude",
            "--version",
            "../x",
            "--yes",
        ],
        2,
    );
    assert_eq!(bad["error"]["code"], "usage");

    let closed = TcpListener::bind("127.0.0.1:0").unwrap();
    let origin = format!("http://{}", closed.local_addr().unwrap());
    drop(closed);
    let mut command = fixture.command(&["--json", "cc", "provider", "install", "claude", "--yes"]);
    command.env("LARPCC_SYNTHETIC_DOWNLOAD_ORIGIN", &origin);
    let output = capture(command).unwrap();
    assert_eq!(output.status.code(), Some(1));
    assert_eq!(envelope(&output)["error"]["code"], "offline");
}

#[test]
fn codex_archive_is_verified_extracted_and_bound() {
    let (fixture, server) = setup();
    let triple = codex_triple();
    let work = fixture.temp.path().join("archive");
    fs::create_dir(&work).unwrap();
    let member = format!("codex-{triple}");
    fs::write(work.join(&member), artifact()).unwrap();
    let status = std::process::Command::new("tar")
        .arg("-czf")
        .arg(work.join("a.tar.gz"))
        .arg("-C")
        .arg(&work)
        .arg(&member)
        .status()
        .unwrap();
    assert!(status.success());
    let archive = fs::read(work.join("a.tar.gz")).unwrap();
    let name = format!("codex-{triple}.tar.gz");
    let tag = "rust-v0.9.0";
    server.route(
        "/repos/openai/codex/releases/latest",
        Reply::Ok(json!({"tag_name":tag}).to_string().into_bytes()),
    );
    server.route(
        &format!("/repos/openai/codex/releases/tags/{tag}"),
        Reply::Ok(json!({"tag_name":tag,"prerelease":false,"assets":[{
            "name":name,"size":archive.len(),"digest":format!("sha256:{}", hex(&archive)),
            "browser_download_url":format!("{}/openai/codex/releases/download/{tag}/{name}", server.origin)
        }]}).to_string().into_bytes()),
    );
    server.route(
        &format!("/openai/codex/releases/download/{tag}/{name}"),
        Reply::Ok(archive),
    );
    let value = json_run(
        &fixture,
        &server,
        &["--json", "cc", "provider", "install", "codex", "--yes"],
        0,
    );
    assert_eq!(value["data"]["install"]["version"], "0.9.0", "{value}");
    assert_eq!(value["data"]["install"]["binding"], "bound");
    let exe = managed(&fixture, "codex").join("0.9.0/codex");
    assert_eq!(fs::read(&exe).unwrap(), artifact());
    assert_eq!(leftovers(&managed(&fixture, "codex")), ["0.9.0"]);
    assert_eq!(
        leftovers(&managed(&fixture, "codex").join("0.9.0")).len(),
        2
    );
}

#[test]
fn list_versions_contacts_the_vendor_only_with_consent() {
    let (fixture, server) = setup();
    let local = json_run(
        &fixture,
        &server,
        &[
            "--json",
            "cc",
            "provider",
            "install",
            "claude",
            "--list-versions",
        ],
        0,
    );
    assert_eq!(local["command"], "provider.install.versions");
    assert_eq!(local["data"]["network"], "not_contacted");
    assert_eq!(local["data"]["recommended"], Value::Null);
    assert_eq!(server.hits(), 0);
    let remote = json_run(
        &fixture,
        &server,
        &[
            "--json",
            "cc",
            "provider",
            "install",
            "claude",
            "--list-versions",
            "--yes",
        ],
        0,
    );
    assert_eq!(remote["data"]["network"], "contacted");
    assert_eq!(remote["data"]["recommended"], "1.2.3");
    assert_eq!(remote["data"]["recommended_qualified"], false);
    let versions: Vec<&str> = remote["data"]["versions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v["version"].as_str().unwrap())
        .collect();
    assert_eq!(versions, ["1.3.0", "1.2.3"]);
}

#[test]
fn uninstall_keeps_the_bound_copy() {
    let (fixture, server) = setup();
    let body = artifact();
    publish_claude(&server, "1.2.3", &body, &hex(&body));
    publish_claude(&server, "1.3.0", &body, &hex(&body));
    json_run(
        &fixture,
        &server,
        &["--json", "cc", "provider", "install", "claude", "--yes"],
        0,
    );
    let conflict = json_run(
        &fixture,
        &server,
        &[
            "--json",
            "cc",
            "provider",
            "install",
            "claude",
            "--version",
            "1.3.0",
            "--yes",
        ],
        2,
    );
    assert_eq!(conflict["error"]["code"], "conflict");
    // The verified copy stays; --replace binds it without downloading again.
    let hits = server.hits();
    let replaced = json_run(
        &fixture,
        &server,
        &[
            "--json",
            "cc",
            "provider",
            "install",
            "claude",
            "--version",
            "1.3.0",
            "--replace",
            "--yes",
        ],
        0,
    );
    assert_eq!(replaced["data"]["install"]["binding"], "replaced");
    assert_eq!(replaced["data"]["install"]["already_installed"], true);
    assert_eq!(server.hits(), hits);

    let no_yes = json_run(
        &fixture,
        &server,
        &["--json", "cc", "provider", "uninstall", "claude", "--all"],
        2,
    );
    assert_eq!(no_yes["error"]["code"], "usage");
    let bound = json_run(
        &fixture,
        &server,
        &[
            "--json",
            "cc",
            "provider",
            "uninstall",
            "claude",
            "--version",
            "1.3.0",
            "--yes",
        ],
        1,
    );
    assert_eq!(bound["error"]["code"], "conflict");
    let all = json_run(
        &fixture,
        &server,
        &[
            "--json",
            "cc",
            "provider",
            "uninstall",
            "claude",
            "--all",
            "--yes",
        ],
        0,
    );
    assert_eq!(all["command"], "provider.uninstall");
    assert_eq!(all["data"]["removed"], json!(["1.2.3"]));
    assert_eq!(all["data"]["kept_bound"], "1.3.0");
    assert_eq!(leftovers(&managed(&fixture, "claude")), ["1.3.0"]);
    let missing = json_run(
        &fixture,
        &server,
        &[
            "--json",
            "cc",
            "provider",
            "uninstall",
            "claude",
            "--version",
            "1.2.3",
            "--yes",
        ],
        1,
    );
    assert_eq!(missing["error"]["code"], "not_found");
}

#[test]
fn managed_folder_is_the_only_bindable_place_inside_the_data_root() {
    let (fixture, server) = setup();
    let body = artifact();
    publish_claude(&server, "1.2.3", &body, &hex(&body));
    json_run(
        &fixture,
        &server,
        &["--json", "cc", "provider", "install", "claude", "--yes"],
        0,
    );
    // Same bytes, but one level off the managed layout: still refused.
    let odd = managed(&fixture, "claude").join("1.2.3/extra");
    fs::create_dir(&odd).unwrap();
    fs::set_permissions(&odd, fs::Permissions::from_mode(0o700)).unwrap();
    let copy = odd.join("claude");
    fs::write(&copy, &body).unwrap();
    fs::set_permissions(&copy, fs::Permissions::from_mode(0o755)).unwrap();
    let refused = json_run(
        &fixture,
        &server,
        &[
            "--json",
            "cc",
            "provider",
            "bind",
            "claude",
            copy.to_str().unwrap(),
            "--replace",
        ],
        1,
    );
    assert_eq!(refused["error"]["code"], "unsafe_path", "{refused}");
    // Codex may not bind Claude's managed folder.
    let cross = json_run(
        &fixture,
        &server,
        &[
            "--json",
            "cc",
            "provider",
            "bind",
            "codex",
            managed(&fixture, "claude")
                .join("1.2.3/claude")
                .to_str()
                .unwrap(),
        ],
        1,
    );
    assert_eq!(cross["error"]["code"], "unsafe_path", "{cross}");
}

#[test]
fn cancelled_staging_is_swept_and_progress_stays_on_stderr() {
    let (fixture, server) = setup();
    let body = artifact();
    publish_claude(&server, "1.2.3", &body, &hex(&body));
    // A cancelled earlier install leaves a staging folder behind.
    json_run(
        &fixture,
        &server,
        &[
            "--json",
            "cc",
            "provider",
            "install",
            "claude",
            "--list-versions",
            "--yes",
        ],
        0,
    );
    let stale = managed(&fixture, "claude").join(".staging-1.2.3-1");
    fs::create_dir(&stale).unwrap();
    fs::write(stale.join("download.part"), b"partial").unwrap();
    let output = larp(
        &fixture,
        &server,
        &[
            "--json",
            "cc",
            "provider",
            "install",
            "claude",
            "--yes",
            "--progress",
        ],
    );
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    let value: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(output.stdout.iter().filter(|b| **b == b'\n').count(), 1);
    assert_eq!(value["data"]["install"]["binding"], "bound");
    assert!(!stale.exists());
    let events: Vec<Value> = stderr(&output)
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    let phases: Vec<&str> = events.iter().filter_map(|e| e["phase"].as_str()).collect();
    assert_eq!(
        phases,
        [
            "resolve", "metadata", "download", "verify", "install", "bind"
        ]
    );
    let last = events
        .iter()
        .rev()
        .find(|e| e["event"] == "download")
        .unwrap();
    assert_eq!(last["received"], body.len().to_string());
    assert_eq!(last["total"], body.len().to_string());
}
