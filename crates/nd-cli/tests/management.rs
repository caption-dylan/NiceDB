use nd_cli::{
    manage::{self, Policy},
    parser::parse,
};
use nd_core::{Core, Secrets};
use nd_net::KnownHosts;
use nd_secrets::{Memory, SecretStore};
use nd_store::{ExportSelection, ImportChoice, Resolution, Store};
use serde_json::json;
use std::sync::{Arc, Mutex};

fn core(secrets: Arc<dyn SecretStore>) -> Core {
    Core::new(
        Store::open_in_memory().expect("store"),
        secrets,
        KnownHosts { files: vec![] },
    )
}
fn draft(name: &str) -> nd_cli::parser::Draft {
    parse(&format!("mysql\n{name}\ndb/{name}\nu\n secret "))
        .expect("parse")
        .remove(0)
}

#[tokio::test]
async fn gui_cli_read_update_copy_delete_share_store_and_keychain() {
    let secrets = Arc::new(Memory::default());
    let core = core(secrets.clone());
    let d = draft("a");
    let p = d.build(None).expect("profile");
    core.save_connection(&p, d.secrets).await.expect("GUI save");
    assert_eq!(manage::exact(&core, &p.id).expect("CLI read"), p);
    let d = parse(r#"{"name":"renamed"}"#).expect("patch").remove(0);
    manage::update(&core, &p.id, d, None)
        .await
        .expect("CLI update");
    assert_eq!(
        secrets
            .get(&format!("{}/password", p.id))
            .expect("secret")
            .as_deref(),
        Some(" secret ")
    );
    let after = core
        .store(|s| s.connection(&p.id))
        .expect("GUI read")
        .expect("exists");
    assert_eq!(after.target, p.target);
    let mut copy = after.clone();
    copy.id = uuid::Uuid::new_v4().to_string();
    copy.name = "copy".into();
    core.copy_connection(&p.id, &copy).await.expect("copy");
    assert_eq!(
        secrets
            .get(&format!("{}/password", copy.id))
            .expect("secret")
            .as_deref(),
        Some(" secret ")
    );
    core.delete_connection(&p.id).await.expect("delete");
    assert!(core.store(|s| s.connection(&p.id)).expect("read").is_none());
    assert!(
        secrets
            .get(&format!("{}/password", p.id))
            .expect("secret")
            .is_none()
    );
    assert!(
        core.store(|s| s.connection(&copy.id))
            .expect("read")
            .is_some()
    );
}

#[tokio::test]
async fn dry_run_skip_update_rename_and_error() {
    let secrets = Arc::new(Memory::default());
    let core = core(secrets.clone());
    let a = manage::import(
        &core,
        vec![draft("a"), draft("a")],
        Policy::Skip,
        true,
        false,
        Some("group"),
        None,
    )
    .await
    .expect("preview");
    assert_eq!(a["created"], 1);
    assert_eq!(a["skipped"], 1);
    assert!(
        core.store(Store::connections)
            .expect("connections")
            .is_empty()
    );
    assert!(core.store(Store::folders).expect("folders").is_empty());
    let a = manage::import(
        &core,
        vec![draft("a"), draft("a")],
        Policy::Skip,
        false,
        false,
        Some("group"),
        None,
    )
    .await
    .expect("import");
    assert_eq!(a["created"], 1);
    assert_eq!(a["skipped"], 1);
    assert_eq!(
        a["results"][0]["connection"]["id"], a["results"][1]["connection"]["id"],
        "skip must return the existing persisted ID"
    );
    let id = core.store(Store::connections).expect("connections")[0]
        .id
        .clone();
    let update =
        parse(&json!({"id":id,"name":"renamed","host":"updated"}).to_string()).expect("parse");
    let a = manage::import(&core, update, Policy::Update, false, false, None, None)
        .await
        .expect("update");
    assert_eq!(a["updated"], 1);
    assert_eq!(
        manage::exact(&core, &id).expect("get").target.remote(),
        Some(("updated", 3306))
    );
    assert_eq!(
        secrets
            .get(&format!("{id}/password"))
            .expect("secret")
            .as_deref(),
        Some(" secret ")
    );
    let a = manage::import(
        &core,
        vec![draft("a")],
        Policy::Rename,
        false,
        false,
        None,
        None,
    )
    .await
    .expect("rename");
    assert_eq!(a["created"], 1);
    assert!(
        manage::import(
            &core,
            vec![draft("a")],
            Policy::Error,
            false,
            false,
            None,
            None
        )
        .await
        .is_err()
    );
}

#[tokio::test]
async fn ambiguous_name_update_is_rejected() {
    let core = core(Arc::new(Memory::default()));
    for _ in 0..2 {
        let d = draft("same");
        core.save_connection(&d.build(None).expect("profile"), d.secrets)
            .await
            .expect("GUI save");
    }
    assert!(
        manage::import(
            &core,
            vec![draft("same")],
            Policy::Update,
            false,
            false,
            None,
            None
        )
        .await
        .is_err()
    );
    assert_eq!(
        core.store(Store::connections).expect("connections").len(),
        2
    );
}

/// Fail exactly one chosen credential operation, allowing compensation to succeed.
#[derive(Default)]
struct Failing {
    memory: Memory,
    fail: Mutex<Option<String>>,
}
impl Failing {
    fn fail(&self, key: &str) {
        *self.fail.lock().expect("mutex") = Some(key.into());
    }
}
impl SecretStore for Failing {
    fn get(&self, key: &str) -> nd_secrets::Result<Option<String>> {
        self.memory.get(key)
    }
    fn set(&self, key: &str, value: &str) -> nd_secrets::Result<()> {
        let mut fail = self.fail.lock().expect("mutex");
        if fail.as_deref() == Some(key) {
            *fail = None;
            return Err(nd_secrets::Error::Other("injected failure".into()));
        }
        self.memory.set(key, value)
    }
    fn delete(&self, key: &str) -> nd_secrets::Result<()> {
        let mut fail = self.fail.lock().expect("mutex");
        if fail.as_deref() == Some(key) {
            *fail = None;
            return Err(nd_secrets::Error::Other("injected failure".into()));
        }
        self.memory.delete(key)
    }
}
#[tokio::test]
async fn save_and_delete_failures_compensate() {
    let secrets = Arc::new(Failing::default());
    let core = core(secrets.clone());
    let d = draft("a");
    let mut p = d.build(None).expect("profile");
    core.save_connection(&p, d.secrets).await.expect("save");
    let password = format!("{}/password", p.id);
    let ssh = format!("{}/ssh", p.id);
    secrets.fail(&ssh);
    p.name = "changed".into();
    assert!(
        core.save_connection(
            &p,
            Secrets {
                password: Some("new".into()),
                ssh: Some("new-ssh".into()),
                ..Default::default()
            }
        )
        .await
        .is_err()
    );
    assert_eq!(manage::exact(&core, &p.id).expect("profile").name, "a");
    assert_eq!(
        secrets.get(&password).expect("secret").as_deref(),
        Some(" secret ")
    );
    secrets.fail(&ssh);
    assert!(core.delete_connection(&p.id).await.is_err());
    assert!(core.store(|s| s.connection(&p.id)).expect("read").is_some());
    assert_eq!(
        secrets.get(&password).expect("secret").as_deref(),
        Some(" secret ")
    );
}
#[tokio::test]
async fn sqlite_failure_compensates_keychain() {
    let secrets = Arc::new(Memory::default());
    let core = core(secrets.clone());
    let d = draft("a");
    let mut p = d.build(None).expect("profile");
    p.folder = Some("missing-foreign-key".into());
    assert!(core.save_connection(&p, d.secrets).await.is_err());
    assert!(core.store(Store::connections).expect("read").is_empty());
    assert!(
        secrets
            .get(&format!("{}/password", p.id))
            .expect("secret")
            .is_none()
    );
}
#[tokio::test]
async fn batch_failure_cleans_created_group() {
    let secrets = Arc::new(Failing::default());
    let core = core(secrets.clone());
    let mut d = draft("a");
    let id = uuid::Uuid::new_v4().to_string();
    d.fields.insert("id".into(), json!(id));
    secrets.fail(&format!("{id}/password"));
    assert!(
        manage::import(
            &core,
            vec![d],
            Policy::Skip,
            false,
            false,
            Some("new-group"),
            None
        )
        .await
        .is_err()
    );
    assert!(core.store(Store::connections).expect("read").is_empty());
    assert!(core.store(Store::folders).expect("folders").is_empty());
}
#[tokio::test]
async fn production_downgrade_uses_existing_guard() {
    let core = core(Arc::new(Memory::default()));
    let d = draft("prod");
    let p = d.build(None).expect("profile");
    core.save_connection(&p, d.secrets).await.expect("save");
    let patch = parse(r#"{"environment":"development"}"#)
        .expect("patch")
        .remove(0);
    assert_eq!(
        manage::update(&core, &p.id, patch.clone(), None)
            .await
            .expect_err("guard")
            .code,
        "CONFIRMATION_REQUIRED"
    );
    manage::update(&core, &p.id, patch, Some("prod"))
        .await
        .expect("confirmed");
}
#[tokio::test]
async fn official_encrypted_roundtrip_includes_all_credential_slots() {
    let secrets = Arc::new(Memory::default());
    let core = core(secrets.clone());
    let d = draft("a");
    let p = d.build(None).expect("profile");
    core.save_connection(
        &p,
        Secrets {
            password: Some("db-secret".into()),
            ssh: Some("ssh-secret".into()),
            proxy: Some("proxy-secret".into()),
            tls_key: Some("tls-secret".into()),
            jumps: vec![Some("jump-secret".into())],
        },
    )
    .await
    .expect("save");
    let dir = tempfile::tempdir().expect("directory");
    let path = dir.path().join("backup.nicedb");
    core.export_package(
        path.clone(),
        ExportSelection {
            connections: vec![p.id.clone()],
            secrets: true,
            ..Default::default()
        },
        nd_core::ExportFormat::Sealed {
            passphrase: "passphrase".into(),
        },
    )
    .await
    .expect("export");
    let bytes = std::fs::read(&path).expect("bytes");
    for needle in [
        "db-secret",
        "ssh-secret",
        "proxy-secret",
        "tls-secret",
        "jump-secret",
    ] {
        assert!(!String::from_utf8_lossy(&bytes).contains(needle));
    }
    let (package, _) = nd_core::decode_package(&bytes, Some("passphrase")).expect("decode");
    let keychain = Arc::new(Memory::default());
    let dest = Core::new(
        Store::open_in_memory().expect("store"),
        keychain.clone(),
        KnownHosts { files: vec![] },
    );
    dest.apply_package(package, vec![]).await.expect("restore");
    assert_eq!(dest.store(Store::connections).expect("read")[0], p);
    for (slot, value) in [
        ("password", "db-secret"),
        ("ssh", "ssh-secret"),
        ("proxy", "proxy-secret"),
        ("tls-key", "tls-secret"),
        ("ssh-jump-0", "jump-secret"),
    ] {
        assert_eq!(
            keychain
                .get(&format!("{}/{slot}", p.id))
                .expect("get")
                .as_deref(),
            Some(value)
        );
    }
}
#[tokio::test]
async fn official_import_failure_rolls_back_sqlite_and_credentials() {
    let source = core(Arc::new(Memory::default()));
    let d = draft("a");
    let p = d.build(None).expect("profile");
    source.save_connection(&p, d.secrets).await.expect("save");
    let mut package = source
        .store(|s| {
            s.snapshot(&ExportSelection {
                connections: vec![p.id.clone()],
                ..Default::default()
            })
        })
        .expect("snapshot");
    let mut packed = nd_store::PackedSecret::default();
    packed.connection_id = p.id.clone();
    packed.password = Some("new".into());
    packed.ssh = Some("ssh".into());
    package.secrets.push(packed);
    let secrets = Arc::new(Failing::default());
    let dest = core(secrets.clone());
    secrets.fail(&format!("{}/ssh", p.id));
    assert!(dest.apply_package(package, vec![]).await.is_err());
    assert!(
        dest.store(Store::connections)
            .expect("connections")
            .is_empty()
    );
    assert!(
        secrets
            .get(&format!("{}/password", p.id))
            .expect("secret")
            .is_none()
    );
}
#[tokio::test]
async fn skipped_official_connection_does_not_write_credentials() {
    let secrets = Arc::new(Memory::default());
    let core = core(secrets.clone());
    let d = draft("a");
    let p = d.build(None).expect("profile");
    core.save_connection(&p, d.secrets).await.expect("save");
    let mut package = core
        .store(|s| {
            s.snapshot(&ExportSelection {
                connections: vec![p.id.clone()],
                ..Default::default()
            })
        })
        .expect("snapshot");
    let mut packed = nd_store::PackedSecret::default();
    packed.connection_id = p.id.clone();
    packed.password = Some("overwrite".into());
    package.secrets.push(packed);
    core.apply_package(
        package,
        vec![ImportChoice {
            kind: nd_store::ItemKind::Connection,
            id: p.id.clone(),
            resolution: Resolution::Skip,
        }],
    )
    .await
    .expect("skip");
    assert_eq!(
        secrets
            .get(&format!("{}/password", p.id))
            .expect("secret")
            .as_deref(),
        Some(" secret ")
    );
}
#[tokio::test]
async fn real_sqlite_driver_test_uses_shared_core() {
    let core = core(Arc::new(Memory::default()));
    let file = tempfile::NamedTempFile::new().expect("database file");
    let p = parse(
        &json!({"name":"local","target":{"driver":"sqlite","path":file.path(),"read_only":false}})
            .to_string(),
    )
    .expect("parse")[0]
        .build(None)
        .expect("profile");
    core.test_connection(&p, Secrets::default())
        .await
        .expect("SQLite connection");
}

#[tokio::test]
async fn batch_testing_limits_concurrency_and_times_out_hanging_servers() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use tokio::io::AsyncReadExt;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("loopback listener");
    let port = listener.local_addr().expect("address").port();
    let accepted = Arc::new(AtomicUsize::new(0));
    let counter = accepted.clone();
    let server = tokio::spawn(async move {
        loop {
            let (mut socket, _) = listener.accept().await.expect("accept");
            counter.fetch_add(1, Ordering::SeqCst);
            tokio::spawn(async move {
                let mut buf = [0u8; 64];
                let _ = socket.read(&mut buf).await;
            });
        }
    });
    let core = Arc::new(core(Arc::new(Memory::default())));
    let profiles = (0..4)
        .map(|i| {
            parse(&format!(
                r#"{{"driver":"mysql","name":"hang-{i}","host":"127.0.0.1","port":{port},"user":"test","tls":"disable"}}"#
            ))
            .expect("parse")[0]
                .build(None)
                .expect("profile")
        })
        .collect();
    let worker =
        tokio::spawn(async move { manage::test_connections(&core, profiles, 2, 1, false).await });
    tokio::time::sleep(std::time::Duration::from_millis(250)).await;
    assert_eq!(
        accepted.load(Ordering::SeqCst),
        2,
        "only two dials before first timeout"
    );
    let e = worker.await.expect("worker").expect_err("timeouts");
    assert_eq!(e.exit, 7);
    assert_eq!(e.data["failed"], 4);
    assert_eq!(accepted.load(Ordering::SeqCst), 4);
    for item in e.data["results"].as_array().expect("results") {
        assert_eq!(item["code"], "TIMEOUT");
    }
    server.abort();
}

#[tokio::test]
async fn separate_gui_cli_lifetimes_reopen_the_same_persisted_database() {
    let dir = tempfile::tempdir().expect("temp");
    let path = dir.path().join("nicedb.sqlite");
    let data_file = dir.path().join("user.sqlite");
    std::fs::File::create(&data_file).expect("database file");
    let secrets = Arc::new(Memory::default());
    let id;
    {
        let gui = Core::new(
            Store::open(&path).expect("GUI store"),
            secrets.clone(),
            KnownHosts { files: vec![] },
        );
        let d = draft("from-gui");
        let p = d.build(None).expect("profile");
        id = p.id.clone();
        gui.save_connection(&p, d.secrets).await.expect("GUI save");
    }
    {
        let cli = Core::new(
            Store::open(&path).expect("CLI store"),
            secrets.clone(),
            KnownHosts { files: vec![] },
        );
        assert_eq!(manage::exact(&cli, &id).expect("CLI read").name, "from-gui");
        manage::update(
            &cli,
            &id,
            parse(r#"{"name":"from-cli"}"#).expect("patch").remove(0),
            None,
        )
        .await
        .expect("CLI update");
        let d=parse(&json!({"name":"cli-sqlite","target":{"driver":"sqlite","path":data_file,"read_only":false}}).to_string()).expect("parse").remove(0);
        let p = d.build(None).expect("profile");
        cli.save_connection(&p, d.secrets).await.expect("CLI add");
    }
    let gui = Core::new(
        Store::open(&path).expect("reopened GUI"),
        secrets,
        KnownHosts { files: vec![] },
    );
    assert_eq!(
        gui.store(|s| s.connection(&id))
            .expect("read")
            .expect("exists")
            .name,
        "from-cli"
    );
    let p = gui
        .store(Store::connections)
        .expect("connections")
        .into_iter()
        .find(|p| p.name == "cli-sqlite")
        .expect("CLI created");
    gui.test_connection(&p, Secrets::default())
        .await
        .expect("GUI business layer connects to CLI created profile");
}

#[tokio::test]
async fn compensation_failure_is_explicit_and_preserves_old_config() {
    struct Broken(Memory);
    impl SecretStore for Broken {
        fn get(&self, k: &str) -> nd_secrets::Result<Option<String>> {
            self.0.get(k)
        }
        fn set(&self, k: &str, v: &str) -> nd_secrets::Result<()> {
            if k.ends_with("/ssh") || v == "old" {
                return Err(nd_secrets::Error::Other("injected failure".into()));
            }
            self.0.set(k, v)
        }
        fn delete(&self, k: &str) -> nd_secrets::Result<()> {
            self.0.delete(k)
        }
    }
    let memory = Memory::default();
    let p = draft("a").build(None).expect("profile");
    memory
        .set(&format!("{}/password", p.id), "old")
        .expect("seed");
    let secrets = Arc::new(Broken(memory));
    let core = core(secrets);
    core.store(|s| s.save_connection(&p)).expect("seed config");
    let patch = parse(r#"{"name":"changed","secrets":{"password":"new","ssh":"ssh-value"}}"#)
        .expect("parse")
        .remove(0);
    let e = manage::update(&core, &p.id, patch, None)
        .await
        .expect_err("compensation failed");
    assert_eq!(e.exit, 8);
    assert_eq!(e.code, "RECOVERY_REQUIRED");
    assert_eq!(manage::exact(&core, &p.id).expect("config").name, "a");
    assert!(!e.message.contains("ssh-value"));
}

#[tokio::test]
async fn rename_policy_creates_distinct_ids_names_and_credentials() {
    let secrets = Arc::new(Memory::default());
    let core = core(secrets.clone());
    let result = manage::import(
        &core,
        vec![draft("same"), draft("same")],
        Policy::Rename,
        false,
        false,
        None,
        None,
    )
    .await
    .expect("rename import");
    assert_eq!(result["created"], 2);
    let all = core.store(Store::connections).expect("connections");
    assert_ne!(all[0].id, all[1].id);
    assert!(all.iter().any(|p| p.name == "same (2)"));
    for p in all {
        assert_eq!(
            secrets
                .get(&format!("{}/password", p.id))
                .expect("credential")
                .as_deref(),
            Some(" secret ")
        );
    }
}

#[tokio::test]
async fn template_inheritance_never_silently_discards_updates() {
    let core = core(Arc::new(Memory::default()));
    let mut model = draft("model").build(None).expect("model");
    model.template = nd_store::Template::Model;
    core.save_connection(&model, Secrets::default())
        .await
        .expect("model save");
    let mut follower = draft("follower").build(None).expect("follower");
    follower.template = nd_store::Template::Follows {
        id: model.id.clone(),
        overrides: vec![],
    };
    core.save_connection(&follower, Secrets::default())
        .await
        .expect("follower save");
    let inherited = manage::exact(&core, &follower.id).expect("follower");
    for input in [
        r#"{"host":"other"}"#,
        r#"{"session":{"keepalive_secs":42}}"#,
    ] {
        let error = manage::update(
            &core,
            &follower.id,
            parse(input).expect("patch").remove(0),
            None,
        )
        .await
        .expect_err("inherited field");
        assert_eq!(error.exit, 2);
        assert_eq!(
            manage::exact(&core, &follower.id)
                .expect("unchanged")
                .target,
            inherited.target
        );
    }
    let batch = parse(
        &json!([{"id":model.id,"host":"new-model"},{"id":follower.id,"name":"renamed"}])
            .to_string(),
    )
    .expect("batch");
    assert!(
        manage::import(
            &core,
            batch.clone(),
            Policy::Update,
            true,
            false,
            None,
            None
        )
        .await
        .is_err()
    );
    assert_eq!(
        manage::exact(&core, &model.id)
            .expect("dry unchanged")
            .target,
        model.target
    );
    let result = manage::import(&core, batch, Policy::Update, false, false, None, None)
        .await
        .expect("model and follower");
    assert_eq!(result["results"][1]["connection"]["host"], "new-model");
    let mut follower = manage::exact(&core, &follower.id).expect("current follower");
    follower.template = nd_store::Template::Follows {
        id: model.id,
        overrides: vec!["host".into(), "session.keepalive_secs".into()],
    };
    core.save_connection(&follower, Secrets::default())
        .await
        .expect("GUI declares overrides");
    manage::update(
        &core,
        &follower.id,
        parse(r#"{"host":"own","session":{"keepalive_secs":42}}"#)
            .expect("patch")
            .remove(0),
        None,
    )
    .await
    .expect("explicit overrides");
    let saved = manage::exact(&core, &follower.id).expect("saved");
    assert_eq!(saved.target.remote(), Some(("own", 3306)));
    assert_eq!(saved.session.keepalive_secs, 42);
}
