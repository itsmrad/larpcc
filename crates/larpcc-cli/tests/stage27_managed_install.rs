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
    /// Announces a large body and trickles 16 KiB every 100 ms for up to 60 s.
    Slow,
    /// Sends this many bytes with no Content-Length, ending at connection close.
    Unsized(usize),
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
                let (r, h, l) = (r.clone(), h.clone(), l.clone());
                // One thread per connection, so a slow download never blocks other requests.
                std::thread::spawn(move || {
                    let mut request = Vec::new();
                    let mut byte = [0; 1];
                    while !request.ends_with(b"\r\n\r\n")
                        && stream.read(&mut byte).unwrap_or(0) == 1
                    {
                        request.push(byte[0]);
                    }
                    let line = String::from_utf8_lossy(&request);
                    let path = line.split(' ').nth(1).unwrap_or("").to_owned();
                    h.fetch_add(1, Ordering::SeqCst);
                    l.lock().unwrap().push(path.clone());
                    let reply = r.lock().unwrap().get(&path).cloned();
                    let head = |n: usize| {
                        format!(
                            "HTTP/1.1 200 OK\r\nContent-Length: {n}\r\nConnection: close\r\n\r\n"
                        )
                    };
                    let _ = match reply {
                        Some(Reply::Ok(body)) => stream
                            .write_all(head(body.len()).as_bytes())
                            .and_then(|()| stream.write_all(&body)),
                        Some(Reply::Truncated(body)) => stream
                            .write_all(head(body.len()).as_bytes())
                            .and_then(|()| stream.write_all(&body[..body.len() / 2])),
                        Some(Reply::Slow) => (|| {
                            stream.write_all(head(64 << 20).as_bytes())?;
                            for _ in 0..600 {
                                stream.write_all(&[b'x'; 16 << 10])?;
                                std::thread::sleep(std::time::Duration::from_millis(100));
                            }
                            Ok(())
                        })(),
                        Some(Reply::Unsized(n)) => stream
                            .write_all(b"HTTP/1.1 200 OK\r\nConnection: close\r\n\r\n")
                            .and_then(|()| stream.write_all(&vec![b'x'; n])),
                        None => stream.write_all(
                            b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                        ),
                    };
                });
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

/// Builds `codex-<triple>.tar.gz` with `build(dir, member)` filling the folder, and
/// publishes it as release `tag` with the given asset fields (None leaves one out).
fn publish_codex(
    fixture: &Fixture,
    server: &Server,
    tag: &str,
    prerelease: bool,
    build: impl FnOnce(&Path, &str),
    asset: impl FnOnce(&mut Value),
) {
    let triple = codex_triple();
    let work = fixture.temp.path().join(format!("archive-{tag}"));
    fs::create_dir(&work).unwrap();
    let member = format!("codex-{triple}");
    build(&work, &member);
    let mut names: Vec<String> = fs::read_dir(&work)
        .unwrap()
        .flatten()
        .map(|e| e.file_name().into_string().unwrap())
        .collect();
    names.sort();
    // The member goes last, so a hardlink member refers to an earlier entry.
    names.retain(|n| n != &member);
    names.push(member.clone());
    let out = fixture.temp.path().join(format!("{tag}.tar.gz"));
    let status = std::process::Command::new("tar")
        .arg("-czf")
        .arg(&out)
        .arg("-C")
        .arg(&work)
        .args(&names)
        .status()
        .unwrap();
    assert!(status.success());
    let archive = fs::read(&out).unwrap();
    let name = format!("codex-{triple}.tar.gz");
    let mut entry = json!({
        "name": name,
        "size": archive.len(),
        "digest": format!("sha256:{}", hex(&archive)),
        "browser_download_url": format!("{}/openai/codex/releases/download/{tag}/{name}", server.origin),
    });
    asset(&mut entry);
    server.route(
        "/repos/openai/codex/releases/latest",
        Reply::Ok(json!({"tag_name":tag}).to_string().into_bytes()),
    );
    server.route(
        &format!("/repos/openai/codex/releases/tags/{tag}"),
        Reply::Ok(
            json!({"tag_name":tag,"prerelease":prerelease,"assets":[entry]})
                .to_string()
                .into_bytes(),
        ),
    );
    server.route(
        &format!("/openai/codex/releases/download/{tag}/{name}"),
        Reply::Ok(archive),
    );
}

fn codex_binary(dir: &Path, member: &str) {
    fs::write(dir.join(member), artifact()).unwrap();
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
    // The conflicting binding is refused before anything is downloaded.
    assert!(!server.requested(&format!("{CLAUDE}/1.3.0/manifest.json")));
    assert_eq!(leftovers(&managed(&fixture, "claude")), ["1.2.3"]);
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
    assert_eq!(replaced["data"]["install"]["already_installed"], false);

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
    publish_claude(&server, "1.3.0", &body, &hex(&body));
    json_run(
        &fixture,
        &server,
        &["--json", "cc", "provider", "install", "claude", "--yes"],
        0,
    );
    // A cancelled earlier install leaves a staging folder behind.
    let stale = managed(&fixture, "claude").join(".staging-1.3.0-1");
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
            "--version",
            "1.3.0",
            "--replace",
            "--yes",
            "--progress",
        ],
    );
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    let value: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(output.stdout.iter().filter(|b| **b == b'\n').count(), 1);
    assert_eq!(value["data"]["install"]["binding"], "replaced");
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

/// Starts larp with SIGINT, SIGTERM and SIGHUP at their defaults, so a test runner that
/// ignores one (a background shell ignores SIGINT) cannot change what larp does with it.
/// With `ignore_hup`, SIGHUP is ignored instead, as nohup does.
fn signal_defaults(command: &mut std::process::Command, ignore_hup: bool) {
    use std::os::unix::process::CommandExt;
    // SAFETY: runs in the forked child before exec and only calls signal.
    unsafe {
        command.pre_exec(move || {
            for signal in [libc::SIGINT, libc::SIGTERM, libc::SIGHUP] {
                libc::signal(signal, libc::SIG_DFL);
            }
            if ignore_hup {
                libc::signal(libc::SIGHUP, libc::SIG_IGN);
            }
            Ok(())
        });
    }
}

fn spawn_install(fixture: &Fixture, server: &Server, args: &[&str]) -> std::process::Child {
    let mut command = fixture.command(args);
    command
        .env("LARPCC_SYNTHETIC_DOWNLOAD_ORIGIN", &server.origin)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    signal_defaults(&mut command, false);
    command.spawn().unwrap()
}

/// Waits until a staging folder appears, i.e. the artifact download has started.
fn wait_for_staging(fixture: &Fixture) {
    let dir = managed(fixture, "claude");
    for _ in 0..200 {
        if leftovers(&dir).iter().any(|n| n.starts_with(".staging-")) {
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    panic!("the download never started");
}

#[cfg(target_os = "linux")]
fn helpers_for(origin: &str) -> usize {
    fs::read_dir("/proc")
        .unwrap()
        .flatten()
        .filter(|e| {
            fs::read(e.path().join("cmdline"))
                .is_ok_and(|c| String::from_utf8_lossy(&c).contains(origin))
        })
        .count()
}

#[test]
fn sigterm_kills_the_download_and_leaves_no_staging() {
    let (fixture, server) = setup();
    let body = artifact();
    publish_claude(&server, "1.2.3", &body, &hex(&body));
    server.route(
        &format!("{CLAUDE}/1.2.3/{}/claude", claude_platform()),
        Reply::Slow,
    );
    for signal in [libc::SIGTERM, libc::SIGINT] {
        let mut child = spawn_install(
            &fixture,
            &server,
            &["--json", "cc", "provider", "install", "claude", "--yes"],
        );
        wait_for_staging(&fixture);
        // SAFETY: signals the larp child this test spawned.
        unsafe { libc::kill(child.id() as libc::pid_t, signal) };
        let started = std::time::Instant::now();
        let status = child.wait().unwrap();
        assert!(started.elapsed() < std::time::Duration::from_secs(5));
        use std::os::unix::process::ExitStatusExt;
        assert_eq!(status.signal(), Some(signal), "{status:?}");
        assert!(leftovers(&managed(&fixture, "claude")).is_empty());
        #[cfg(target_os = "linux")]
        assert_eq!(helpers_for(&server.origin), 0, "curl outlived larp");
    }
    let list = json_run(&fixture, &server, &["--json", "cc", "provider", "list"], 0);
    assert!(!list.to_string().contains("managed"), "{list}");
}

#[test]
fn listing_works_while_an_install_runs() {
    let (fixture, server) = setup();
    let body = artifact();
    publish_claude(&server, "1.2.3", &body, &hex(&body));
    server.route(
        &format!("{CLAUDE}/1.2.3/{}/claude", claude_platform()),
        Reply::Slow,
    );
    let mut child = spawn_install(
        &fixture,
        &server,
        &["--json", "cc", "provider", "install", "claude", "--yes"],
    );
    wait_for_staging(&fixture);
    let listing = json_run(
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
    assert_eq!(listing["data"]["network"], "contacted");
    assert_eq!(listing["data"]["recommended"], "1.2.3");
    // The listing wrote nothing into the provider folder.
    let names = leftovers(&managed(&fixture, "claude"));
    assert!(
        names.iter().all(|n| n.starts_with(".staging-")),
        "{names:?}"
    );
    // SAFETY: signals the larp child this test spawned.
    unsafe { libc::kill(child.id() as libc::pid_t, libc::SIGTERM) };
    child.wait().unwrap();
}

#[test]
fn damaged_copy_is_listed_quickly_but_replaced_on_install() {
    let (fixture, server) = setup();
    let body = artifact();
    publish_claude(&server, "1.2.3", &body, &hex(&body));
    json_run(
        &fixture,
        &server,
        &["--json", "cc", "provider", "install", "claude", "--yes"],
        0,
    );
    let exe = managed(&fixture, "claude").join("1.2.3/claude");
    // Same size and modification time, different bytes.
    let mtime = fs::metadata(&exe).unwrap().modified().unwrap();
    let mut damaged = body.clone();
    let last = damaged.len() - 1;
    damaged[last] ^= 0xff;
    fs::write(&exe, &damaged).unwrap();
    fs::File::options()
        .write(true)
        .open(&exe)
        .unwrap()
        .set_modified(mtime)
        .unwrap();
    let listing = json_run(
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
    assert_eq!(
        listing["data"]["versions"][0]["installed"], true,
        "listing compares size and mtime only"
    );
    // Install re-hashes, finds the damage, and replaces the copy.
    let again = json_run(
        &fixture,
        &server,
        &["--json", "cc", "provider", "install", "claude", "--yes"],
        0,
    );
    assert_eq!(again["data"]["install"]["already_installed"], false);
    assert_eq!(fs::read(&exe).unwrap(), body);
    assert_eq!(leftovers(&managed(&fixture, "claude")), ["1.2.3"]);
    // A size change shows up in the quick listing.
    fs::write(&exe, b"short").unwrap();
    let listing = json_run(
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
    assert_eq!(listing["data"]["versions"], json!([]));
}

#[test]
fn qualified_digest_pins_the_bytes() {
    let (fixture, server) = setup();
    let body = artifact();
    publish_claude(&server, "1.2.3", &body, &hex(&body));
    let run = |pin: &str, code: i32| {
        let mut command =
            fixture.command(&["--json", "cc", "provider", "install", "claude", "--yes"]);
        command
            .env("LARPCC_SYNTHETIC_DOWNLOAD_ORIGIN", &server.origin)
            .env("LARPCC_SYNTHETIC_QUALIFIED", format!("claude:1.2.3:{pin}"));
        let output = capture(command).unwrap();
        assert_eq!(output.status.code(), Some(code), "{}", stdout(&output));
        envelope(&output)
    };
    let mismatch = run(&"0".repeat(64), 1);
    assert_eq!(mismatch["error"]["code"], "checksum_mismatch");
    assert!(
        !server.requested(&format!("{CLAUDE}/stable")),
        "the qualified row picks the version"
    );
    assert!(leftovers(&managed(&fixture, "claude")).is_empty());
    let matched = run(&hex(&body), 0);
    assert_eq!(matched["data"]["install"]["qualified"], true);
    assert_eq!(matched["data"]["warnings"], json!([]));
}

#[test]
fn codex_metadata_must_name_the_exact_release_and_a_digest() {
    let (fixture, server) = setup();
    let install = |code: i32| {
        json_run(
            &fixture,
            &server,
            &["--json", "cc", "provider", "install", "codex", "--yes"],
            code,
        )
    };
    publish_codex(&fixture, &server, "rust-v0.9.0", false, codex_binary, |a| {
        a["browser_download_url"] = json!("https://example.invalid/codex.tar.gz");
    });
    assert_eq!(install(1)["error"]["code"], "network");
    assert!(
        !server
            .log
            .lock()
            .unwrap()
            .iter()
            .any(|p| p.contains("/releases/download/"))
    );
    publish_codex(&fixture, &server, "rust-v0.8.0", false, codex_binary, |a| {
        a.as_object_mut().unwrap().remove("digest");
    });
    let missing = install(1);
    assert_eq!(missing["error"]["code"], "unsupported", "{missing}");
    let human = larp(
        &fixture,
        &server,
        &["cc", "provider", "install", "codex", "--yes"],
    );
    assert!(
        stderr(&human).contains("newer version"),
        "{}",
        stderr(&human)
    );
    assert!(leftovers(&managed(&fixture, "codex")).is_empty());
}

#[test]
fn link_members_in_the_archive_are_refused() {
    let (fixture, server) = setup();
    publish_codex(
        &fixture,
        &server,
        "rust-v0.9.0",
        false,
        |dir, member| {
            std::os::unix::fs::symlink("/bin/sh", dir.join(member)).unwrap();
        },
        |_| {},
    );
    let symlink = json_run(
        &fixture,
        &server,
        &["--json", "cc", "provider", "install", "codex", "--yes"],
        1,
    );
    assert_eq!(symlink["error"]["code"], "unsupported", "{symlink}");
    assert!(leftovers(&managed(&fixture, "codex")).is_empty());
    publish_codex(
        &fixture,
        &server,
        "rust-v0.9.1",
        false,
        |dir, member| {
            fs::write(dir.join("real"), artifact()).unwrap();
            fs::hard_link(dir.join("real"), dir.join(member)).unwrap();
        },
        |_| {},
    );
    let output = larp(
        &fixture,
        &server,
        &["--json", "cc", "provider", "install", "codex", "--yes"],
    );
    if cfg!(target_os = "linux") {
        // GNU tar streams no bytes for a link member.
        assert_eq!(envelope(&output)["error"]["code"], "unsupported");
        assert!(leftovers(&managed(&fixture, "codex")).is_empty());
    }
    // Whatever tar does, LarpCC created the file itself: never a link.
    let exe = managed(&fixture, "codex").join("0.9.1/codex");
    if let Ok(meta) = fs::symlink_metadata(&exe) {
        use std::os::unix::fs::MetadataExt;
        assert!(meta.is_file() && meta.nlink() == 1);
    }
}

#[test]
fn prerelease_warning_survives_reuse() {
    let (fixture, server) = setup();
    publish_codex(
        &fixture,
        &server,
        "rust-v0.9.0-alpha.1",
        true,
        codex_binary,
        |_| {},
    );
    let args = [
        "--json",
        "cc",
        "provider",
        "install",
        "codex",
        "--version",
        "0.9.0-alpha.1",
        "--yes",
    ];
    let first = json_run(&fixture, &server, &args, 0);
    let codes = |v: &Value| {
        v["data"]["warnings"]
            .as_array()
            .unwrap()
            .iter()
            .map(|w| w["code"].as_str().unwrap().to_owned())
            .collect::<Vec<_>>()
    };
    assert_eq!(codes(&first), ["not_qualified", "prerelease"]);
    let again = json_run(&fixture, &server, &args, 0);
    assert_eq!(again["data"]["install"]["already_installed"], true);
    assert_eq!(codes(&again), ["not_qualified", "prerelease"]);
}

#[test]
fn real_output_matches_the_contract_schema() {
    let (fixture, server) = setup();
    let body = artifact();
    publish_claude(&server, "1.2.3", &body, &hex(&body));
    publish_claude(&server, "1.3.0", &body, &hex(&body));
    let mut envelopes = vec![
        json_run(
            &fixture,
            &server,
            &["--json", "cc", "provider", "install", "claude"],
            2,
        ),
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
            ],
            0,
        ),
        json_run(
            &fixture,
            &server,
            &["--json", "cc", "provider", "install", "claude", "--yes"],
            0,
        ),
        json_run(
            &fixture,
            &server,
            &["--json", "cc", "provider", "install", "claude", "--yes"],
            0,
        ),
        json_run(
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
        ),
        json_run(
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
        ),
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
        ),
        json_run(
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
        ),
        json_run(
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
        ),
        json_run(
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
                "--replace",
                "--yes",
            ],
            1,
        ),
    ];
    publish_claude(&server, "2.0.0", &body, &"0".repeat(64));
    envelopes.push(json_run(
        &fixture,
        &server,
        &[
            "--json",
            "cc",
            "provider",
            "install",
            "claude",
            "--version",
            "2.0.0",
            "--yes",
            "--replace",
        ],
        1,
    ));
    let file = fixture.temp.path().join("envelopes.json");
    fs::write(&file, serde_json::to_vec(&envelopes).unwrap()).unwrap();
    let contracts = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs/contracts");
    let output = std::process::Command::new("python3")
        .arg("-I")
        .arg(Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/support/stage27_schema.py"))
        .arg(&contracts)
        .arg(&file)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}\n{}",
        stdout(&output),
        stderr(&output)
    );
    assert!(
        stdout(&output).contains("11 stage-27 envelopes valid"),
        "{}",
        stdout(&output)
    );
}

#[test]
fn size_caps_hold_without_a_content_length() {
    let (fixture, server) = setup();
    // Metadata: the in-memory read is capped at 1 MiB.
    server.route(&format!("{CLAUDE}/stable"), Reply::Unsized(2 << 20));
    let listing = json_run(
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
        1,
    );
    assert_eq!(listing["error"]["code"], "too_large", "{listing}");
    // Artifact: the manifest claims a small size, but the body keeps going.
    let body = b"0123456789".to_vec();
    publish_claude(&server, "1.2.3", &body, &hex(&body));
    server.route(
        &format!("{CLAUDE}/1.2.3/{}/claude", claude_platform()),
        Reply::Unsized(1 << 20),
    );
    let mut command = fixture.command(&[
        "--json",
        "cc",
        "provider",
        "install",
        "claude",
        "--version",
        "1.2.3",
        "--yes",
    ]);
    command
        .env("LARPCC_SYNTHETIC_DOWNLOAD_ORIGIN", &server.origin)
        .env("LARPCC_SYNTHETIC_ARTIFACT_CAP", "65536");
    let output = capture(command).unwrap();
    assert_eq!(output.status.code(), Some(1), "{}", stderr(&output));
    assert_eq!(envelope(&output)["error"]["code"], "too_large");
    assert!(leftovers(&managed(&fixture, "claude")).is_empty());
}

#[test]
fn sigterm_during_extract_kills_tar_and_leaves_no_staging() {
    let (fixture, server) = setup();
    publish_codex(
        &fixture,
        &server,
        "rust-v0.9.2",
        false,
        |dir, member| {
            // Large but highly compressible, so extraction takes a moment.
            fs::write(dir.join(member), vec![0u8; 64 << 20]).unwrap();
        },
        |_| {},
    );
    let mut command = fixture.command(&[
        "--json",
        "cc",
        "provider",
        "install",
        "codex",
        "--yes",
        "--progress",
    ]);
    command
        .env("LARPCC_SYNTHETIC_DOWNLOAD_ORIGIN", &server.origin)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::piped());
    signal_defaults(&mut command, false);
    let mut child = command.spawn().unwrap();
    let mut events = std::io::BufReader::new(child.stderr.take().unwrap());
    let mut line = String::new();
    loop {
        line.clear();
        assert!(
            std::io::BufRead::read_line(&mut events, &mut line).unwrap() > 0,
            "the extract phase never started"
        );
        if line.contains(r#""phase":"extract""#) {
            break;
        }
    }
    // tar's command line names the archive inside the data root: wait until it runs.
    #[cfg(target_os = "linux")]
    {
        let root = fixture.root.to_string_lossy().into_owned();
        let started = std::time::Instant::now();
        while helpers_for(&root) == 0 {
            assert!(
                started.elapsed() < std::time::Duration::from_secs(10),
                "tar never started"
            );
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
    }
    // SAFETY: signals the larp child this test spawned.
    unsafe { libc::kill(child.id() as libc::pid_t, libc::SIGTERM) };
    let status = child.wait().unwrap();
    use std::os::unix::process::ExitStatusExt;
    assert_eq!(status.signal(), Some(libc::SIGTERM), "{status:?}");
    assert!(leftovers(&managed(&fixture, "codex")).is_empty());
    #[cfg(target_os = "linux")]
    assert_eq!(
        helpers_for(&fixture.root.to_string_lossy()),
        0,
        "tar outlived larp"
    );
}

#[test]
fn an_ignored_sighup_stays_ignored() {
    let (fixture, server) = setup();
    let body = artifact();
    publish_claude(&server, "1.2.3", &body, &hex(&body));
    server.route(
        &format!("{CLAUDE}/1.2.3/{}/claude", claude_platform()),
        Reply::Slow,
    );
    let mut command = fixture.command(&[
        "--json",
        "cc",
        "provider",
        "install",
        "claude",
        "--version",
        "1.2.3",
        "--yes",
    ]);
    command
        .env("LARPCC_SYNTHETIC_DOWNLOAD_ORIGIN", &server.origin)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    // As nohup does: SIGHUP is ignored before larp starts.
    signal_defaults(&mut command, true);
    let mut child = command.spawn().unwrap();
    wait_for_staging(&fixture);
    // SAFETY: signals the larp child this test spawned.
    unsafe { libc::kill(child.id() as libc::pid_t, libc::SIGHUP) };
    std::thread::sleep(std::time::Duration::from_millis(700));
    assert!(
        child.try_wait().unwrap().is_none(),
        "SIGHUP was not ignored"
    );
    assert!(
        leftovers(&managed(&fixture, "claude"))
            .iter()
            .any(|n| n.starts_with(".staging-")),
        "the download stopped"
    );
    // SAFETY: as above.
    unsafe { libc::kill(child.id() as libc::pid_t, libc::SIGTERM) };
    let status = child.wait().unwrap();
    use std::os::unix::process::ExitStatusExt;
    assert_eq!(status.signal(), Some(libc::SIGTERM), "{status:?}");
    assert!(leftovers(&managed(&fixture, "claude")).is_empty());
}

#[test]
fn slow_download_progress_is_bounded() {
    let (fixture, server) = setup();
    let body = artifact();
    publish_claude(&server, "1.2.3", &body, &hex(&body));
    // 16 KiB every 100 ms: `received` changes about ten times a second.
    server.route(
        &format!("{CLAUDE}/1.2.3/{}/claude", claude_platform()),
        Reply::Slow,
    );
    let mut command = fixture.command(&[
        "--json",
        "cc",
        "provider",
        "install",
        "claude",
        "--version",
        "1.2.3",
        "--yes",
        "--progress",
    ]);
    command
        .env("LARPCC_SYNTHETIC_DOWNLOAD_ORIGIN", &server.origin)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::piped());
    signal_defaults(&mut command, false);
    let mut child = command.spawn().unwrap();
    let mut events = child.stderr.take().unwrap();
    let reader = std::thread::spawn(move || {
        let mut text = String::new();
        events.read_to_string(&mut text).unwrap();
        text
    });
    wait_for_staging(&fixture);
    let watched = std::time::Duration::from_secs(4);
    std::thread::sleep(watched);
    // SAFETY: signals the larp child this test spawned.
    unsafe { libc::kill(child.id() as libc::pid_t, libc::SIGTERM) };
    child.wait().unwrap();
    let received: Vec<u64> = reader
        .join()
        .unwrap()
        .lines()
        .map(|l| serde_json::from_str::<Value>(l).unwrap())
        .filter(|e| e["event"] == "download")
        .map(|e| e["received"].as_str().unwrap().parse().unwrap())
        .collect();
    // About one per second (plus the first); at 100 ms polling it would be ~40.
    assert!(
        (2..=7).contains(&received.len()),
        "{} download events: {received:?}",
        received.len()
    );
    assert!(received.windows(2).all(|w| w[0] < w[1]), "{received:?}");
}

#[test]
fn rebinding_an_installed_version_makes_no_request() {
    let (fixture, server) = setup();
    let body = artifact();
    publish_claude(&server, "1.2.3", &body, &hex(&body));
    publish_claude(&server, "1.3.0", &body, &hex(&body));
    let install = |version: &str, replace: bool| {
        let mut args = vec![
            "--json",
            "cc",
            "provider",
            "install",
            "claude",
            "--version",
            version,
            "--yes",
        ];
        if replace {
            args.push("--replace");
        }
        json_run(&fixture, &server, &args, 0)
    };
    install("1.2.3", false);
    install("1.3.0", true);
    let hits = server.hits();
    let again = install("1.2.3", true);
    assert_eq!(server.hits(), hits, "the vendor was contacted");
    assert_eq!(again["data"]["install"]["already_installed"], true);
    assert_eq!(again["data"]["install"]["binding"], "replaced");
}
