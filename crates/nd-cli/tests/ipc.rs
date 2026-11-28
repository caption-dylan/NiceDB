#![cfg(unix)]
use nd_cli::{args::Args, execute, ipc};
use nd_core::{Core, CoreError};
use nd_net::KnownHosts;
use nd_secrets::{Memory, SecretStore};
use nd_store::Store;
use serde_json::{Value, json};
use std::{
    io::Write,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
};

struct Owner {
    home: tempfile::TempDir,
    directory: PathBuf,
    core: Arc<Core>,
    secrets: Arc<Memory>,
    changes: Arc<AtomicU64>,
    server: ipc::Server,
}
impl Owner {
    fn new() -> Self {
        let secrets = Arc::new(Memory::default());
        Self::with_backend(secrets.clone(), secrets)
    }
    fn with_backend(secrets: Arc<Memory>, backend: Arc<dyn SecretStore>) -> Self {
        let home = tempfile::Builder::new()
            .prefix("ndi-")
            .tempdir_in("/tmp")
            .expect("home");
        #[cfg(target_os = "macos")]
        let directory = home
            .path()
            .join("Library/Application Support/app.nicedb.desktop");
        #[cfg(not(target_os = "macos"))]
        let directory = home.path().join("data/app.nicedb.desktop");
        std::fs::create_dir_all(&directory).expect("mkdir");
        std::fs::set_permissions(&directory, std::fs::Permissions::from_mode(0o700))
            .expect("private");
        let core = Arc::new(Core::new(
            Store::open(&directory.join("nicedb.sqlite")).expect("store"),
            backend,
            KnownHosts { files: vec![] },
        ));
        let changes = Arc::new(AtomicU64::new(0));
        let count = changes.clone();
        let server = ipc::serve(
            &directory,
            core.clone(),
            Arc::new(move |revision| {
                count.store(revision, Ordering::SeqCst);
            }),
        )
        .expect("serve");
        Self {
            home,
            directory,
            core,
            secrets,
            changes,
            server,
        }
    }
    async fn cli(&self, args: &[&str], input: Option<String>) -> (i32, Value, String) {
        cli(self.home.path(), args, input).await
    }
}
async fn cli(home: &Path, args: &[&str], input: Option<String>) -> (i32, Value, String) {
    let home = home.to_owned();
    let args: Vec<String> = args.iter().map(|s| (*s).to_owned()).collect();
    tokio::task::spawn_blocking(move || {
        let mut child = Command::new(env!("CARGO_BIN_EXE_nicedb-cli"))
            .env("HOME", &home)
            .env("XDG_DATA_HOME", home.join("data"))
            .args(&args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("cli");
        if let Some(input) = input {
            child
                .stdin
                .take()
                .expect("stdin")
                .write_all(input.as_bytes())
                .expect("input");
        } else {
            drop(child.stdin.take());
        }
        let out = child.wait_with_output().expect("output");
        let text = String::from_utf8(out.stdout).expect("utf8");
        let values: Vec<Value> = text
            .lines()
            .map(|line| serde_json::from_str(line).expect("protocol"))
            .collect();
        assert!(
            out.stderr.is_empty(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        (
            out.status.code().expect("exit"),
            values.last().expect("result").clone(),
            text,
        )
    })
    .await
    .expect("join")
}
fn args(values: &[&str]) -> Args {
    Args::parse(values.iter().map(|s| (*s).to_owned())).expect("args")
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn real_cli_uses_gui_core_keychain_and_jsonl_while_store_is_locked() {
    let owner = Owner::new();
    let input=json!({"driver":"mysql","name":"online","host":"192.0.2.1","database":"shop","user":"ro","environment":"staging","password":" NEVER_PRINT_PASSWORD "}).to_string();
    let (status, created, text) = owner
        .cli(&["connection", "add", "--stdin", "--json"], Some(input))
        .await;
    assert_eq!(status, 0, "{created}");
    assert!(!text.contains("NEVER_PRINT_PASSWORD"));
    let id = created["data"]["id"].as_str().expect("id");
    assert_eq!(
        owner
            .secrets
            .get(&format!("{id}/password"))
            .expect("password"),
        Some(" NEVER_PRINT_PASSWORD ".into())
    );
    assert!(Store::open(&owner.directory.join("nicedb.sqlite")).is_err());
    let (_, updated, _) = owner
        .cli(
            &[
                "connection",
                "update",
                "--id",
                id,
                "--name",
                "online-updated",
                "--json",
            ],
            None,
        )
        .await;
    assert_eq!(updated["data"]["name"], "online-updated");
    let saved = owner.core.store(Store::connections).expect("read");
    assert_eq!(saved[0].name, "online-updated");
    assert_eq!(
        owner
            .secrets
            .get(&format!("{id}/password"))
            .expect("password"),
        Some(" NEVER_PRINT_PASSWORD ".into())
    );
    let gui = nd_cli::parser::parse(
        r#"{"driver":"sqlite","name":"from-gui","path":"/tmp/nicedb-docs.sqlite"}"#,
    )
    .expect("draft")
    .remove(0)
    .build(None)
    .expect("build");
    {
        let _gate = owner.core.management_gate().await;
        owner
            .core
            .save_connection(&gui, nd_core::Secrets::default())
            .await
            .expect("GUI write");
    }
    let (_, listed, _) = owner.cli(&["connection", "list", "--json"], None).await;
    assert_eq!(listed["data"].as_array().expect("rows").len(), 2);
    let (status,completed,lines)=owner.cli(&["connection","import","--stdin","--jsonl"],Some(r#"[{"driver":"sqlite","name":"from-gui","path":"/tmp/nicedb-docs.sqlite"},{"driver":"sqlite","name":"new-online","path":"/tmp/nicedb-other.sqlite"}]"#.into())).await;
    assert_eq!(status, 0, "{completed}");
    assert_eq!(completed["event"], "completed");
    assert_eq!(completed["data"]["skipped"], 1);
    assert_eq!(completed["data"]["created"], 1);
    assert!(lines.contains("connection_created"));
    assert!(lines.contains("connection_skipped"));
    assert_eq!(owner.changes.load(Ordering::SeqCst), 3);
    assert!(matches!(
        owner.core.check_external_revision(0),
        Err(CoreError::ConfigurationChanged)
    ));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn simultaneous_cli_updates_merge_explicit_fields_and_gui_stale_save_is_rejected() {
    let owner = Owner::new();
    let (_, created, _) = owner
        .cli(
            &[
                "connection",
                "add",
                "--driver",
                "mysql",
                "--name",
                "concurrent",
                "--host",
                "192.0.2.1",
                "--environment",
                "staging",
                "--json",
            ],
            None,
        )
        .await;
    let id = created["data"]["id"].as_str().expect("id");
    let revision = owner.core.external_revision();
    let host_args = [
        "connection",
        "update",
        "--id",
        id,
        "--host",
        "192.0.2.2",
        "--json",
    ];
    let database_args = [
        "connection",
        "update",
        "--id",
        id,
        "--database",
        "analytics",
        "--json",
    ];
    let user_args = [
        "connection",
        "update",
        "--id",
        id,
        "--user",
        "report_ro",
        "--json",
    ];
    let (one, two, three) = tokio::join!(
        owner.cli(&host_args, None),
        owner.cli(&database_args, None),
        owner.cli(&user_args, None)
    );
    for result in [one, two, three] {
        assert_eq!(result.0, 0, "{}", result.1);
    }
    let (_, profile, _) = owner
        .cli(&["connection", "get", "--id", id, "--json"], None)
        .await;
    assert_eq!(profile["data"]["host"], "192.0.2.2");
    assert_eq!(profile["data"]["database"], "analytics");
    assert_eq!(profile["data"]["user"], "report_ro");
    let _gate = owner.core.management_gate().await;
    assert!(matches!(
        owner.core.check_external_revision(revision),
        Err(CoreError::ConfigurationChanged)
    ));
    assert!(
        owner
            .core
            .check_external_revision(owner.core.external_revision())
            .is_ok()
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn private_socket_stale_endpoint_and_peer_permissions() {
    let owner = Owner::new();
    let socket = owner.directory.join("management.sock");
    assert_eq!(
        std::fs::metadata(&socket)
            .expect("meta")
            .permissions()
            .mode()
            & 0o777,
        0o600
    );
    std::fs::set_permissions(&socket, std::fs::Permissions::from_mode(0o666)).expect("chmod");
    let error = ipc::forward_at(&owner.directory, &args(&["connection", "list"]))
        .await
        .expect_err("unsafe endpoint");
    assert_eq!(error.code, "IPC_PERMISSIONS");
    std::fs::set_permissions(&socket, std::fs::Permissions::from_mode(0o600)).expect("chmod");
    owner.server.close().await;
    assert!(
        ipc::forward_at(&owner.directory, &args(&["connection", "list"]))
            .await
            .expect("stale")
            .is_none()
    );
    let _replacement = ipc::serve(&owner.directory, owner.core.clone(), Arc::new(|_| {}))
        .expect("rebind under same owner lock");
    assert!(
        ipc::forward_at(&owner.directory, &args(&["connection", "list"]))
            .await
            .expect("forward")
            .expect("owner")
            .is_ok()
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn gui_gate_blocks_cli_until_current_operation_finishes() {
    let owner = Owner::new();
    let gate = owner.core.management_gate().await;
    let list_args = args(&["connection", "list"]);
    let mut request = Box::pin(ipc::forward_at(&owner.directory, &list_args));
    assert!(
        tokio::time::timeout(std::time::Duration::from_millis(40), &mut request)
            .await
            .is_err()
    );
    drop(gate);
    assert!(request.await.expect("forward").expect("owner").is_ok());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn shared_executor_captures_input_and_streams_large_previews() {
    let owner = Owner::new();
    let mut request = args(&[
        "connection",
        "add",
        "--file",
        "/file/already/read/by/client.json",
    ]);
    request.input = Some(br#"{"driver":"mysql","name":"captured","host":"192.0.2.8"}"#.to_vec());
    request.password = Some("CAPTURED_SECRET".into());
    let result = ipc::forward_at(&owner.directory, &request)
        .await
        .expect("forward")
        .expect("owner")
        .expect("execute");
    let id = result["id"].as_str().expect("id");
    assert_eq!(
        owner
            .secrets
            .get(&format!("{id}/password"))
            .expect("password"),
        Some("CAPTURED_SECRET".into())
    );
    let mut relative = args(&["connection", "add", "--stdin"]);
    relative.cwd = Some(owner.home.path().to_owned());
    relative.input = Some(br#"{"name":"relative","target":{"driver":"sqlite","path":"relative.sqlite","read_only":true}}"#.to_vec());
    let saved = ipc::forward_at(&owner.directory, &relative)
        .await
        .expect("forward")
        .expect("owner")
        .expect("relative path");
    assert_eq!(
        saved["path"],
        owner
            .home
            .path()
            .join("relative.sqlite")
            .to_str()
            .expect("path")
    );
    let records: Vec<_> = (0..1200).map(|i| json!({"name":format!("bulk-{i}"),"target":{"driver":"sqlite","path":format!("/tmp/nicedb-ipc-{i}.sqlite"),"read_only":true}})).collect();
    let (status, completed, lines) = owner
        .cli(
            &["connection", "import", "--stdin", "--dry-run", "--jsonl"],
            Some(serde_json::to_string(&records).expect("batch")),
        )
        .await;
    assert_eq!(status, 0, "{completed}");
    assert_eq!(completed["data"]["created"], 1200);
    assert_eq!(lines.lines().count(), 2402);
    let parse = args(&["help"]);
    assert!(execute::execute(&parse, None).await.is_ok());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn disconnected_reply_is_explicitly_unknown_and_never_replayed_locally() {
    use tokio::{
        io::{AsyncReadExt, AsyncWriteExt},
        net::UnixListener,
    };
    for malformed in [false, true] {
        let home = tempfile::Builder::new()
            .prefix("ndu-")
            .tempdir_in("/tmp")
            .expect("home");
        std::fs::set_permissions(home.path(), std::fs::Permissions::from_mode(0o700))
            .expect("private");
        let socket = home.path().join("management.sock");
        let listener = UnixListener::bind(&socket).expect("bind");
        std::fs::set_permissions(&socket, std::fs::Permissions::from_mode(0o600))
            .expect("private socket");
        let task = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.expect("accept");
            let len = stream.read_u32().await.expect("len") as usize;
            let mut bytes = vec![0; len];
            stream.read_exact(&mut bytes).await.expect("request");
            if malformed {
                stream.write_u32(8).await.expect("length");
                stream.write_all(b"not-json").await.expect("invalid reply");
            }
            // Simulate a committed write with either a lost or corrupt reply.
        });
        let error = ipc::forward_at(home.path(), &args(&["connection", "list"]))
            .await
            .expect_err("unknown outcome");
        assert_eq!(error.code, "IPC_OUTCOME_UNKNOWN");
        task.await.expect("join");
        assert!(!home.path().join("nicedb.sqlite").exists());
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn restored_uuid_survives_old_gui_undo_purge() {
    let owner = Owner::new();
    let (_, created, _) = owner
        .cli(
            &[
                "connection",
                "add",
                "--driver",
                "mysql",
                "--name",
                "undo",
                "--host",
                "192.0.2.1",
                "--json",
            ],
            None,
        )
        .await;
    let id = created["data"]["id"].as_str().expect("id");
    owner
        .secrets
        .set(&format!("{id}/password"), "RESTORED_PASSWORD")
        .expect("seed");
    {
        let _gate = owner.core.management_gate().await;
        owner.core.trash_connection(id).expect("trash");
    }
    let (_,restored,_)=owner.cli(&["connection","import","--stdin","--json"],Some(json!({"id":id,"driver":"mysql","name":"undo-restored","host":"192.0.2.1","password":"RESTORED_PASSWORD"}).to_string())).await;
    assert_eq!(restored["success"], true, "{restored}");
    {
        let _gate = owner.core.management_gate().await;
        owner
            .core
            .purge_connection(id)
            .await
            .expect("old undo expiry");
    }
    assert_eq!(
        owner
            .secrets
            .get(&format!("{id}/password"))
            .expect("retained"),
        Some("RESTORED_PASSWORD".into())
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn cli_does_not_delete_connection_with_live_gui_session() {
    let owner = Owner::new();
    let database = owner.home.path().join("live.sqlite");
    create_empty_sqlite(&database);
    let (_,created,_)=owner.cli(&["connection","add","--stdin","--json"],Some(json!({"name":"live","environment":"local","session":{"idle_minutes":1},"target":{"driver":"sqlite","path":database,"read_only":true}}).to_string())).await;
    let id = created["data"]["id"].as_str().expect("id");
    let session = {
        let _gate = owner.core.management_gate().await;
        owner.core.open_session(id).await.expect("GUI session")
    };
    let (status, error, _) = owner
        .cli(
            &["connection", "delete", "--id", id, "--yes", "--json"],
            None,
        )
        .await;
    assert_eq!(status, 5);
    assert_eq!(error["code"], "CONNECTION_IN_USE");
    assert!(
        owner
            .core
            .store(|s| s.connection_exists(id))
            .expect("exists")
    );
    owner
        .core
        .age_for_test(&session.session_id, std::time::Duration::from_secs(120));
    owner.core.upkeep().await;
    assert!(owner.core.is_dormant(&session.session_id));
    let (status, error, _) = owner
        .cli(
            &["connection", "delete", "--id", id, "--yes", "--json"],
            None,
        )
        .await;
    assert_eq!(status, 5);
    assert_eq!(error["code"], "CONNECTION_IN_USE");
    let gate = owner.core.management_gate().await;
    let mut reconnect = Box::pin(owner.core.reconnect(&session.session_id));
    assert!(
        tokio::time::timeout(std::time::Duration::from_millis(40), &mut reconnect)
            .await
            .is_err()
    );
    drop(gate);
    reconnect
        .await
        .expect("background reconnect after write gate released");
    owner
        .core
        .close_session(&session.session_id)
        .expect("disconnect");
    let (status, result, _) = owner
        .cli(
            &["connection", "delete", "--id", id, "--yes", "--json"],
            None,
        )
        .await;
    assert_eq!(status, 0, "{result}");
}
fn create_empty_sqlite(path: &Path) {
    // SQLite accepts an empty file as an empty database; the real driver opens it.
    std::fs::File::create(path).expect("sqlite fixture");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[allow(
    clippy::too_many_lines,
    reason = "One online management and encrypted backup round-trip"
)]
async fn online_folders_workspaces_copy_and_encrypted_backup_share_all_secret_slots() {
    let owner = Owner::new();
    let fixture: Value = serde_json::from_str(include_str!(
        "../../../docs/examples/nicedb-cli/mysql-ssh-tls.json"
    ))
    .expect("fixture");
    let (status, created, text) = owner
        .cli(
            &["connection", "add", "--stdin", "--json"],
            Some(fixture.to_string()),
        )
        .await;
    assert_eq!(status, 0, "{created}");
    assert!(!text.contains("EXAMPLE_"));
    let id = created["data"]["id"].as_str().expect("id");
    let (_, folder, _) = owner
        .cli(
            &["folder", "create", "--name", "online-group", "--json"],
            None,
        )
        .await;
    let folder_id = folder["data"]["id"].as_str().expect("folder");
    let (status, copy, _) = owner
        .cli(
            &[
                "connection",
                "copy",
                "--id",
                id,
                "--name",
                "online-copy",
                "--folder",
                folder_id,
                "--json",
            ],
            None,
        )
        .await;
    assert_eq!(status, 0, "{copy}");
    let copy_id = copy["data"]["id"].as_str().expect("copy");
    for slot in ["password", "ssh", "proxy", "tls-key"] {
        assert_eq!(
            owner
                .secrets
                .get(&format!("{id}/{slot}"))
                .expect("original"),
            owner
                .secrets
                .get(&format!("{copy_id}/{slot}"))
                .expect("copy")
        );
    }
    let (status, result, _) = owner
        .cli(
            &[
                "folder", "rename", "--id", folder_id, "--name", "renamed", "--json",
            ],
            None,
        )
        .await;
    assert_eq!(status, 0, "{result}");
    let (_, workspace, _) = owner
        .cli(
            &[
                "workspace",
                "create",
                "--name",
                "online-workspace",
                "--folder",
                folder_id,
                "--id",
                copy_id,
                "--json",
            ],
            None,
        )
        .await;
    let workspace_id = workspace["data"]["id"].as_str().expect("workspace");
    let (status, result, _) = owner
        .cli(
            &[
                "workspace",
                "rename",
                "--id",
                workspace_id,
                "--name",
                "renamed-workspace",
                "--json",
            ],
            None,
        )
        .await;
    assert_eq!(status, 0, "{result}");
    let file = owner.home.path().join("online.nicedb");
    let file = file.to_str().expect("path");
    let (status, result, _) = owner
        .cli(
            &[
                "backup",
                "create",
                "--out",
                file,
                "--passphrase-stdin",
                "--json",
            ],
            Some("PACKAGE_TEST_SECRET\n".into()),
        )
        .await;
    assert_eq!(status, 0, "{result}");
    assert!(nd_pack::is_sealed(
        &std::fs::read(file).expect("encrypted file")
    ));
    let (status, result, _) = owner
        .cli(
            &[
                "backup",
                "restore",
                "--file",
                file,
                "--yes",
                "--dry-run",
                "--passphrase-stdin",
                "--json",
            ],
            Some("PACKAGE_TEST_SECRET\n".into()),
        )
        .await;
    assert_eq!(status, 0, "{result}");
    assert_eq!(result["data"]["dryRun"], true);
    let (status, result, text) = owner
        .cli(
            &[
                "backup",
                "restore",
                "--file",
                file,
                "--yes",
                "--passphrase-stdin",
                "--json",
            ],
            Some("PACKAGE_TEST_SECRET\n".into()),
        )
        .await;
    assert_eq!(status, 0, "{result}");
    assert!(!text.contains("PACKAGE_TEST_SECRET"));
    let (status, _, _) = owner
        .cli(
            &[
                "connection",
                "move",
                "--id",
                copy_id,
                "--folder",
                "root",
                "--json",
            ],
            None,
        )
        .await;
    assert_eq!(status, 0);
    let (status, result, _) = owner
        .cli(
            &["folder", "delete", "--id", folder_id, "--yes", "--json"],
            None,
        )
        .await;
    assert_eq!(status, 0, "{result}");
    let (status, result, _) = owner
        .cli(
            &["connection", "delete", "--id", copy_id, "--yes", "--json"],
            None,
        )
        .await;
    assert_eq!(status, 0, "{result}");
    assert!(
        owner
            .secrets
            .get(&format!("{copy_id}/password"))
            .expect("deleted")
            .is_none()
    );
    assert!(
        owner
            .secrets
            .get(&format!("{id}/password"))
            .expect("original retained")
            .is_some()
    );
}

struct PausedWrite {
    memory: Arc<Memory>,
    entered: std::sync::mpsc::Sender<()>,
    release: std::sync::Mutex<std::sync::mpsc::Receiver<()>>,
}
impl SecretStore for PausedWrite {
    fn get(&self, key: &str) -> nd_secrets::Result<Option<String>> {
        self.memory.get(key)
    }
    fn set(&self, key: &str, value: &str) -> nd_secrets::Result<()> {
        self.entered.send(()).expect("notify accepted write");
        self.release
            .lock()
            .expect("release mutex")
            .recv_timeout(std::time::Duration::from_secs(10))
            .expect("release accepted write");
        self.memory.set(key, value)
    }
    fn delete(&self, key: &str) -> nd_secrets::Result<()> {
        self.memory.delete(key)
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn accepted_write_finishes_even_when_cli_disconnects() {
    use tokio::{io::AsyncWriteExt, net::UnixStream};
    let memory = Arc::new(Memory::default());
    let (entered_tx, entered_rx) = std::sync::mpsc::channel();
    let (release_tx, release_rx) = std::sync::mpsc::channel();
    let backend = Arc::new(PausedWrite {
        memory: memory.clone(),
        entered: entered_tx,
        release: std::sync::Mutex::new(release_rx),
    });
    let owner = Owner::with_backend(memory, backend);
    let mut request = args(&[
        "connection",
        "add",
        "--driver",
        "mysql",
        "--name",
        "accepted",
        "--host",
        "192.0.2.1",
    ]);
    request.password = Some("ACCEPTED_TEST_PASSWORD".into());
    let mut stream = UnixStream::connect(owner.directory.join("management.sock"))
        .await
        .expect("connect");
    let bytes = serde_json::to_vec(&json!({"version":1,"args":request})).expect("frame");
    stream
        .write_u32(u32::try_from(bytes.len()).expect("length"))
        .await
        .expect("length");
    stream.write_all(&bytes).await.expect("request");
    // Kernel-buffered bytes are not acceptance. Wait until authenticated execution
    // has actually entered the credential/config transaction before disconnecting.
    tokio::task::spawn_blocking(move || {
        entered_rx
            .recv_timeout(std::time::Duration::from_secs(5))
            .expect("write accepted");
    })
    .await
    .expect("acceptance observer");
    drop(stream);
    release_tx
        .send(())
        .expect("finish transaction after disconnect");
    tokio::time::timeout(std::time::Duration::from_secs(5), async {
        while owner.core.external_revision() == 0 {
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("accepted write completed");
    let rows = owner.core.store(Store::connections).expect("read");
    assert_eq!(rows[0].name, "accepted");
    assert_eq!(
        owner
            .secrets
            .get(&format!("{}/password", rows[0].id))
            .expect("committed secret"),
        Some("ACCEPTED_TEST_PASSWORD".into())
    );
}
