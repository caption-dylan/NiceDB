use nd_cli::{
    args::Args,
    parser::{Draft, parse},
    protocol,
};
use serde_json::json;
fn profile(input: &str) -> nd_store::ConnectionProfile {
    parse(input).expect("parse")[0].build(None).expect("build")
}
#[test]
fn five_lines_crlf_password_preserved() {
    let drafts =
        parse("mysql\r\n商城测试库\r\n192.168.1.100:53306/test\r\ntest_ro\r\n  p@ss:=：/#  \r\n")
            .expect("parse");
    assert_eq!(
        drafts[0].secrets.password.as_deref(),
        Some("  p@ss:=：/#  ")
    );
    let p = drafts[0].build(None).expect("build");
    assert_eq!(p.name, "商城测试库");
    assert_eq!(p.target.remote(), Some(("192.168.1.100", 53306)));
}
#[test]
fn bilingual_fields() {
    let p = profile("类型：postgresql\n名称=测试\n地址=example.com/db\n用户名=u\n密码= p  ");
    assert_eq!(p.target.remote(), Some(("example.com", 5432)));
}
#[test]
fn ipv6_uri_encoded_password() {
    let d = parse("postgresql://u:%20p%40%3A%2F%20@[2001:db8::1]:5544/db?sslmode=verify-full")
        .expect("parse");
    assert_eq!(d[0].secrets.password.as_deref(), Some(" p@:/ "));
    assert_eq!(
        d[0].build(None).expect("build").target.remote(),
        Some(("2001:db8::1", 5544))
    );
}
#[test]
fn ipv6_address() {
    assert_eq!(
        profile("mysql\nv6\n[::1]:3307/db\nu\np").target.remote(),
        Some(("::1", 3307))
    );
}
#[test]
fn jdbc_and_sqlserver() {
    assert_eq!(
        profile("jdbc:mysql://db.example.com/db").target.remote(),
        Some(("db.example.com", 3306))
    );
    assert_eq!(
        profile("jdbc:sqlserver://db.example.com:1444;databaseName=db;user=u;password=p")
            .target
            .remote(),
        Some(("db.example.com", 1444))
    );
}
#[test]
fn csv_quotes_and_multiline_password() {
    let d = parse("driver,name,host,user,password\nmysql,\"Name, A\",db,u,\" p\np,  \"\n")
        .expect("CSV");
    assert_eq!(d[0].secrets.password.as_deref(), Some(" p\np,  "));
    assert_eq!(d[0].build(None).expect("build").name, "Name, A");
}
#[test]
fn json_many() {
    assert_eq!(
        parse(
            r#"[{"driver":"mysql","host":"db","password":" a "},{"driver":"postgres","host":"pg"}]"#
        )
        .expect("JSON")
        .len(),
        2
    );
}
#[test]
fn mixed_batches() {
    assert_eq!(
        parse(
            "mysql\na\ndb/a\nu\np\n\npostgres://u:p@db2/b\n---\n类型=redis\n主机=cache\n名称=缓存\n"
        )
        .expect("batch")
        .len(),
        3
    );
}
#[test]
fn repeated_label_starts_next_record() {
    assert_eq!(
        parse("type=mysql\nhost=a\ntype=postgres\nhost=b\n")
            .expect("batch")
            .len(),
        2
    );
}
#[test]
fn conflicts_rejected() {
    assert!(parse("type=mysql\nuri=postgres://db/x").is_err());
    assert!(parse("type=mysql\nhost=a\nhost=b").is_err());
}
#[test]
fn ambiguous_and_unknown_rejected() {
    for input in [
        "db\nu\np",
        "postgres://db/x?sslmode=prefer",
        "mysql://db/x?unknown=secret",
        "jdbc:oracle:thin:@db:1521:x",
        "type=mysql\n密码=p\nunknown=x",
    ] {
        assert!(parse(input).is_err(), "input unexpectedly accepted");
    }
}
#[test]
fn password_debug_and_protocol_do_not_expose_secret() {
    let d = parse("mysql://u:needle_secret@db/x").expect("parse");
    assert!(!format!("{d:?}").contains("needle_secret"));
    let p = d[0].build(None).expect("build");
    assert!(
        !nd_cli::manage::summary(&p)
            .to_string()
            .contains("needle_secret")
    );
    let e = protocol::Error::from(nd_core::CoreError::Secrets("needle_secret".into()));
    assert!(!e.message.contains("needle_secret"));
}
#[test]
fn argv_credentials_rejected_without_echo() {
    let args = Args {
        command: vec![],
        options: std::collections::BTreeMap::new(),
        flags: std::collections::BTreeSet::new(),
        cwd: None,
        input: Some(b"needle_secret".to_vec()),
        password: Some("needle_secret".into()),
        passphrase: Some("needle_secret".into()),
    };
    assert!(!format!("{args:?}").contains("needle_secret"));
    let e = Args::parse(["connection", "add", "--password", "needle_secret"].map(String::from))
        .expect_err("reject password argv");
    assert!(!e.message.contains("needle_secret"));
}
#[test]
fn nested_plaintext_credentials_rejected() {
    let d=parse(r#"{"name":"bad","target":{"driver":"mysql","host":"db","port":3306,"database":"x","user":"u","tls":"verify","ca_file":null,"ssh":{"host":"jump","port":22,"user":"u","auth":{"method":"password"},"password":"hidden"}}}"#).expect("parse");
    assert!(d[0].build(None).is_err());
    for input in [
        r#"{"name":"unsafe-endpoint","target":{"driver":"dynamodb","region":"us-east-1","endpoint":"https://u:needle_secret@example.invalid"}}"#,
        r#"{"driver":"mysql","host":"mysql://u:needle_secret@example.invalid"}"#,
    ] {
        assert!(parse(input).expect("parse")[0].build(None).is_err());
    }
    let mut legacy = profile("mysql://db/x");
    let mut target = serde_json::to_value(&legacy.target).expect("target");
    target["host"] = json!("mysql://u:needle_secret@example.invalid");
    legacy.target = serde_json::from_value(target).expect("legacy target");
    assert!(
        !nd_cli::manage::summary(&legacy)
            .to_string()
            .contains("needle_secret")
    );
}
#[test]
fn update_only_changes_explicit_fields() {
    let mut old = profile("mysql\na\ndb/x\nu\np");
    old.target=serde_json::from_value(json!({"driver":"mysql","host":"db","port":3306,"database":"x","user":"u","tls":"verify","ca_file":"/ca.pem","ssh":{"host":"jump","port":22,"user":"u","auth":{"method":"agent"}},"proxy":{"kind":"socks5","host":"proxy","port":1080,"user":"u"}})).expect("target");
    let d = parse(r#"{"name":"renamed"}"#).expect("parse");
    let p = d[0].build(Some(&old)).expect("update");
    assert_eq!(p.target, old.target);
    assert_eq!(p.session, old.session);
    assert_eq!(p.name, "renamed");
    assert!(d[0].secrets.password.is_none());
}
#[test]
fn native_target_unknown_field_rejected() {
    let d = Draft {
        fields: json!({"driver":"mysql","host":"db","name":"n","target":{"typo":"x"}})
            .as_object()
            .expect("object")
            .clone(),
        ..Default::default()
    };
    assert!(d.build(None).is_err());
}
#[test]
fn default_is_production_and_verified_tls() {
    let p = profile("mysql://db/x");
    assert_eq!(p.environment, nd_store::Environment::Production);
    assert_eq!(
        serde_json::to_value(&p.target).expect("serialize")["tls"],
        "verify"
    );
}
#[test]
fn empty_and_invalid_port_rejected() {
    assert!(parse("").is_err());
    assert!(parse("type=mysql\nhost=a\nport=99999").is_err());
    assert!(parse("type=mysql\nhost=a\nport=0").is_err());
}
#[test]
fn json_protocol_has_stable_fields() {
    let v = protocol::envelope(false, "INVALID_INPUT", "invalid", json!({}));
    assert_eq!(v["protocolVersion"], 1);
    for key in ["success", "code", "message", "data"] {
        assert!(v.get(key).is_some());
    }
}

#[test]
fn duplicate_json_keys_are_never_last_value_wins() {
    assert!(parse(r#"{"driver":"mysql","host":"one","host":"two"}"#).is_err());
    assert!(
        parse(r#"{"driver":"mysql","host":"one","secrets":{"password":"one","password":"two"}}"#)
            .is_err()
    );
}
