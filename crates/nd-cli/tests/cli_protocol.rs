use serde_json::{Value, json};
use std::io::Write;
use std::process::{Command, Output, Stdio};
fn cli(args: &[&str], input: Option<&str>) -> Output {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_nicedb-cli"));
    cmd.args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = cmd.spawn().expect("start");
    if let Some(input) = input {
        child
            .stdin
            .take()
            .expect("stdin")
            .write_all(input.as_bytes())
            .expect("write");
    } else {
        drop(child.stdin.take());
    }
    child.wait_with_output().expect("output")
}
#[test]
fn help_version_paths_and_drivers_are_json() {
    for args in [
        vec!["help", "--json"],
        vec!["--version", "--json"],
        vec!["config", "path", "--json"],
        vec!["driver", "list", "--json"],
    ] {
        let out = cli(&args, None);
        assert!(out.status.success());
        assert!(out.stderr.is_empty());
        let v: Value = serde_json::from_slice(&out.stdout).expect("JSON");
        assert_eq!(v["protocolVersion"], 1);
        assert_eq!(v["success"], true);
    }
}
#[test]
fn malformed_argv_has_one_sanitized_error_envelope() {
    let out = cli(
        &[
            "connection",
            "add",
            "--password",
            "DO_NOT_ECHO_THIS",
            "--json",
        ],
        None,
    );
    assert_eq!(out.status.code(), Some(2));
    assert!(out.stderr.is_empty());
    let v: Value = serde_json::from_slice(&out.stdout).expect("JSON");
    assert_eq!(v["code"], "INVALID_INPUT");
    assert!(!String::from_utf8_lossy(&out.stdout).contains("DO_NOT_ECHO_THIS"));
}
#[test]
fn parsed_password_is_never_returned() {
    let out = cli(
        &["connection", "parse", "--stdin", "--json"],
        Some("mysql\nname\ndb/x\nu\nDO_NOT_ECHO_THIS"),
    );
    assert!(out.status.success());
    assert!(out.stderr.is_empty());
    let v: Value = serde_json::from_slice(&out.stdout).expect("JSON");
    assert_eq!(v["data"]["connections"][0]["passwordSupplied"], true);
    assert!(!String::from_utf8_lossy(&out.stdout).contains("DO_NOT_ECHO_THIS"));
}
#[test]
fn jsonl_terminal_error_is_a_protocol_event() {
    let out = cli(
        &["connection", "parse", "--stdin", "--jsonl"],
        Some("not-a-valid-record SECRET"),
    );
    assert_eq!(out.status.code(), Some(2));
    let value: Value = serde_json::from_slice(&out.stdout).expect("JSONL single event");
    assert_eq!(value["event"], "completed");
    assert_eq!(value["success"], false);
    assert!(!String::from_utf8_lossy(&out.stdout).contains("SECRET"));
}
#[test]
fn invalid_command_specific_option_fails_before_opening_store() {
    let out = cli(
        &[
            "connection",
            "delete",
            "--id",
            "missing",
            "--password-stdin",
            "--json",
        ],
        Some("SECRET"),
    );
    assert_eq!(out.status.code(), Some(2));
    assert!(!String::from_utf8_lossy(&out.stdout).contains("SECRET"));
}
#[test]
fn ambiguous_input_has_sanitized_error() {
    let input = json!({"driver":"mysql","type":"postgres","password":"SECRET"}).to_string();
    let out = cli(&["connection", "parse", "--stdin", "--json"], Some(&input));
    assert_eq!(out.status.code(), Some(2));
    assert!(!String::from_utf8_lossy(&out.stdout).contains("SECRET"));
}

#[test]
#[allow(
    clippy::too_many_lines,
    reason = "One isolated end-to-end process lifecycle scenario"
)]
fn isolated_real_binary_management_and_jsonl() {
    let dir = tempfile::tempdir().expect("isolated home");
    let run = |args: &[&str], input: Option<&str>| {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_nicedb-cli"));
        cmd.env("HOME", dir.path())
            .env("XDG_DATA_HOME", dir.path().join("data"));
        cmd.args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let mut child = cmd.spawn().expect("start");
        if let Some(input) = input {
            child
                .stdin
                .take()
                .expect("stdin")
                .write_all(input.as_bytes())
                .expect("write");
        } else {
            drop(child.stdin.take());
        }
        child.wait_with_output().expect("output")
    };
    let value = |out: Output| -> Value {
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stdout)
        );
        assert!(out.stderr.is_empty());
        serde_json::from_slice(&out.stdout).expect("JSON")
    };
    let path = value(run(&["config", "path", "--json"], None));
    let db = std::path::Path::new(path["data"]["database"].as_str().expect("database path"));
    assert!(
        db.starts_with(dir.path()),
        "refuse to mutate a non-isolated profile"
    );
    let f = value(run(
        &["folder", "create", "--name", "group", "--json"],
        None,
    ));
    let folder = f["data"]["id"].as_str().expect("folder ID");
    let data_file = dir.path().join("user.sqlite");
    std::fs::File::create(&data_file).expect("database file");
    let payload=json!([
        {"name":"sqlite","folder":folder,"target":{"driver":"sqlite","path":data_file,"read_only":false}},
        {"name":"sqlite","folder":folder,"target":{"driver":"sqlite","path":data_file,"read_only":false}}
    ]).to_string();
    let out = run(
        &["connection", "import", "--stdin", "--jsonl"],
        Some(&payload),
    );
    assert!(out.status.success());
    assert!(out.stderr.is_empty());
    let events: Vec<Value> = String::from_utf8(out.stdout)
        .expect("UTF8")
        .lines()
        .map(|line| serde_json::from_str(line).expect("JSONL"))
        .collect();
    assert_eq!(events.first().expect("started")["event"], "started");
    assert_eq!(events.last().expect("completed")["event"], "completed");
    assert_eq!(events.last().expect("completed")["data"]["created"], 1);
    assert_eq!(events.last().expect("completed")["data"]["skipped"], 1);
    let completed = events.last().expect("completed");
    assert_eq!(
        completed["data"]["results"][0]["connection"]["id"],
        completed["data"]["results"][1]["connection"]["id"]
    );
    let list = value(run(&["connection", "list", "--json"], None));
    let id = list["data"][0]["id"].as_str().expect("connection ID");
    assert_eq!(
        run(&["connection", "delete", "--id", id, "--json"], None)
            .status
            .code(),
        Some(6)
    );
    value(run(
        &[
            "connection",
            "update",
            "--id",
            id,
            "--name",
            "updated",
            "--json",
        ],
        None,
    ));
    assert_eq!(
        value(run(&["connection", "get", "--id", id, "--json"], None))["data"]["name"],
        "updated"
    );
    value(run(
        &["connection", "test", "--all", "--timeout", "1", "--json"],
        None,
    ));
    assert_eq!(
        run(
            &["folder", "delete", "--id", folder, "--yes", "--json"],
            None
        )
        .status
        .code(),
        Some(4)
    );
    value(run(
        &[
            "connection",
            "move",
            "--id",
            id,
            "--folder",
            "root",
            "--json",
        ],
        None,
    ));
    value(run(
        &["folder", "delete", "--id", folder, "--yes", "--json"],
        None,
    ));
    let w = value(run(
        &[
            "workspace",
            "create",
            "--name",
            "space",
            "--id",
            id,
            "--json",
        ],
        None,
    ));
    let workspace = w["data"]["id"].as_str().expect("workspace ID");
    value(run(
        &[
            "workspace",
            "rename",
            "--id",
            workspace,
            "--name",
            "renamed",
            "--json",
        ],
        None,
    ));
    assert_eq!(
        value(run(&["workspace", "list", "--json"], None))["data"][0]["connections"][0],
        id
    );
    value(run(&["doctor", "--json"], None));
    let store = nd_store::Store::open(db).expect("hold external GUI Store");
    let busy = run(&["connection", "list", "--json"], None);
    assert_eq!(busy.status.code(), Some(5));
    assert_eq!(
        serde_json::from_slice::<Value>(&busy.stdout).expect("JSON")["code"],
        "CONFIG_BUSY"
    );
    drop(store);
    value(run(&["connection", "list", "--json"], None));
    // Older GUI data can contain duplicate names. A foreign package must not guess a match.
    let store = nd_store::Store::open(db).expect("seed legacy duplicates");
    let mut duplicate = store.connections().expect("connections").remove(0);
    duplicate.id = uuid::Uuid::new_v4().to_string();
    store.save_connection(&duplicate).expect("GUI duplicate");
    drop(store);
    duplicate.id = uuid::Uuid::new_v4().to_string();
    let package = nd_store::Package {
        format: Some(nd_store::PLAIN_FORMAT.into()),
        version: nd_store::PACKAGE_VERSION,
        connections: vec![duplicate],
        ..nd_store::Package::default()
    };
    let package_file = dir.path().join("foreign.json");
    std::fs::write(
        &package_file,
        serde_json::to_vec(&package).expect("package"),
    )
    .expect("file");
    let conflict = run(
        &[
            "connection",
            "import",
            "--file",
            package_file.to_str().expect("path"),
            "--json",
        ],
        None,
    );
    assert_eq!(conflict.status.code(), Some(4));
    let store = nd_store::Store::open(db).expect("legacy unsafe profile");
    let mut legacy = store.connections().expect("profiles").remove(0);
    legacy.id = uuid::Uuid::new_v4().to_string();
    legacy.name = "legacy-unsafe".into();
    legacy.target=serde_json::from_value(json!({"driver":"mysql","host":"mysql://u:DO_NOT_ECHO_THIS@example.invalid","port":3306,"database":"","user":"u","tls":"verify","ca_file":null,"ssh":null})).expect("legacy target");
    store.save_connection(&legacy).expect("seed legacy");
    drop(store);
    let out = run(&["connection", "get", "--id", &legacy.id, "--json"], None);
    assert!(out.status.success());
    assert!(!String::from_utf8_lossy(&out.stdout).contains("DO_NOT_ECHO_THIS"));
    assert_eq!(
        run(
            &[
                "connection",
                "copy",
                "--id",
                &legacy.id,
                "--name",
                "unsafe-copy",
                "--json"
            ],
            None
        )
        .status
        .code(),
        Some(2)
    );
    let unsafe_vars = json!({"format":nd_store::PLAIN_FORMAT,"version":nd_store::PACKAGE_VERSION,"workspaces":[{"id":uuid::Uuid::new_v4().to_string(),"name":"unsafe-vars","folders":[],"connections":[],"session":{},"vars":{"DB_PASSWORD":"DO_NOT_ECHO_THIS"}}]});
    std::fs::write(
        &package_file,
        serde_json::to_vec(&unsafe_vars).expect("package"),
    )
    .expect("file");
    let rejected = run(
        &[
            "connection",
            "import",
            "--file",
            package_file.to_str().expect("path"),
            "--json",
        ],
        None,
    );
    assert_eq!(rejected.status.code(), Some(2));
    assert!(!String::from_utf8_lossy(&rejected.stdout).contains("DO_NOT_ECHO_THIS"));
}

#[test]
fn temporary_connection_test_does_not_persist_configuration() {
    let dir = tempfile::tempdir().expect("isolated home");
    let run = |args: &[&str], input: Option<&str>| {
        let mut child = Command::new(env!("CARGO_BIN_EXE_nicedb-cli"))
            .env("HOME", dir.path())
            .env("XDG_DATA_HOME", dir.path().join("data"))
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("start");
        if let Some(input) = input {
            child
                .stdin
                .take()
                .expect("stdin")
                .write_all(input.as_bytes())
                .expect("write");
        } else {
            drop(child.stdin.take());
        }
        child.wait_with_output().expect("output")
    };
    let path = run(&["config", "path", "--json"], None);
    let path: Value = serde_json::from_slice(&path.stdout).expect("config path");
    let db = std::path::Path::new(path["data"]["database"].as_str().expect("database"));
    assert!(db.starts_with(dir.path()));
    assert!(!db.exists());

    let data_file = dir.path().join("temporary.sqlite");
    std::fs::File::create(&data_file).expect("database file");
    let payload = json!({
        "target": {"driver":"sqlite","path":data_file,"read_only":true}
    })
    .to_string();
    let output = run(&["connection", "test", "--stdin", "--json"], Some(&payload));
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stdout)
    );
    let result: Value = serde_json::from_slice(&output.stdout).expect("test result");
    assert_eq!(result["data"]["total"], 1);
    assert_eq!(result["data"]["results"][0]["success"], true);
    assert!(!db.exists());

    // A real loopback connection cannot authenticate: the listener never speaks MySQL.
    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("listener");
    let port = listener.local_addr().expect("address").port().to_string();
    let output = run(
        &[
            "connection",
            "test",
            "--driver",
            "mysql",
            "--host",
            "127.0.0.1",
            "--port",
            &port,
            "--user",
            "test",
            "--tls",
            "disable",
            "--timeout",
            "1",
            "--password-stdin",
            "--json",
        ],
        Some("DO_NOT_ECHO_THIS"),
    );
    assert_eq!(output.status.code(), Some(7));
    let result: Value = serde_json::from_slice(&output.stdout).expect("test result");
    assert_eq!(result["code"], "TEST_FAILED");
    assert_eq!(result["data"]["failed"], 1);
    assert!(!String::from_utf8_lossy(&output.stdout).contains("DO_NOT_ECHO_THIS"));
    assert!(!String::from_utf8_lossy(&output.stderr).contains("DO_NOT_ECHO_THIS"));
    assert!(!db.exists());

    let output = run(
        &["connection", "test", "--all", "--driver", "mysql", "--json"],
        None,
    );
    assert_eq!(output.status.code(), Some(2));
    let multiple = format!("[{payload},{payload}]");
    let output = run(
        &["connection", "test", "--stdin", "--json"],
        Some(&multiple),
    );
    assert_eq!(output.status.code(), Some(2));
    assert!(!db.exists());
}
