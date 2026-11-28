//! Local, deterministic input recognition. Errors never include input values.
use crate::protocol::{Error, Result};
use nd_core::Secrets;
use nd_store::{ConnectionProfile, Environment};
use serde_json::{Map, Value, json};
use std::collections::BTreeMap;

#[derive(Clone, Default)]
pub struct Draft {
    pub fields: Map<String, Value>,
    pub secrets: Secrets,
}

impl std::fmt::Debug for Draft {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Draft")
            .field("fields", &self.fields.keys().collect::<Vec<_>>())
            .field("secrets", &self.secrets)
            .finish()
    }
}

pub fn alias(key: &str) -> Option<&'static str> {
    Some(match key.trim().to_lowercase().as_str() {
        "driver" | "type" | "dbtype" | "类型" | "数据库类型" => "driver",
        "name" | "名称" | "连接名" | "连接名称" => "name",
        "host" | "hostname" | "主机" | "主机地址" | "ip" => "host",
        "address" | "地址" | "连接地址" => "address",
        "port" | "端口" => "port",
        "database" | "dbname" | "数据库" | "库名" | "databasename" => "database",
        "user" | "username" | "用户名" | "账号" | "用户" => "user",
        "password" | "pwd" | "密码" => "password",
        "url" | "uri" | "jdbc" => "uri",
        "folder" | "group" | "分组" | "文件夹" => "folder",
        "environment" | "env" | "环境" => "environment",
        "id" => "id",
        "tls" => "tls",
        "path" => "path",
        "read_only" => "read_only",
        "target" => "target",
        "session" => "session",
        "color" => "color",
        "mark" => "mark",
        "secrets" => "secrets",
        _ => return None,
    })
}

pub fn driver(s: &str) -> Result<&'static str> {
    Ok(match s.trim().to_lowercase().as_str() {
        "mysql" | "mariadb" => "mysql",
        "postgres" | "postgresql" | "pgsql" => "postgres",
        "sqlite" | "sqlite3" => "sqlite",
        "mssql" | "sqlserver" => "sqlserver",
        "mongo" | "mongodb" => "mongodb",
        "redis" | "rediss" => "redis",
        "cockroach" | "cockroachdb" => "cockroach",
        "duckdb" => "duckdb",
        "libsql" => "libsql",
        "clickhouse" => "clickhouse",
        "cassandra" => "cassandra",
        "dynamodb" => "dynamodb",
        "elasticsearch" => "elasticsearch",
        "firebird" => "firebird",
        "oracle" => "oracle",
        "db2" => "db2",
        "hana" => "hana",
        "odbc" => "odbc",
        _ => return Err(Error::input("unrecognized database type")),
    })
}

pub const DRIVERS: &[(&str, Option<u16>)] = &[
    ("postgres", Some(5432)),
    ("sqlite", None),
    ("mysql", Some(3306)),
    ("sqlserver", Some(1433)),
    ("cockroach", Some(26257)),
    ("duckdb", None),
    ("libsql", None),
    ("mongodb", Some(27017)),
    ("clickhouse", Some(8443)),
    ("redis", Some(6379)),
    ("cassandra", Some(9042)),
    ("dynamodb", None),
    ("elasticsearch", Some(9200)),
    ("firebird", Some(3050)),
    ("oracle", Some(1521)),
    ("db2", Some(50000)),
    ("hana", Some(30015)),
    ("odbc", None),
];

fn insert(map: &mut Map<String, Value>, key: &str, value: Value) -> Result<()> {
    if let Some(old) = map.get(key)
        && old != &value
    {
        return Err(Error::input("conflicting field values"));
    }
    map.insert(key.into(), value);
    Ok(())
}
fn decoded(s: &str) -> Result<String> {
    percent_encoding::percent_decode_str(s)
        .decode_utf8()
        .map(std::borrow::Cow::into_owned)
        .map_err(|_| Error::input("invalid URI encoding"))
}
fn uri(s: &str) -> Result<Map<String, Value>> {
    let s = s.strip_prefix("jdbc:").unwrap_or(s);
    if s.chars().any(char::is_whitespace) {
        return Err(Error::input("URI whitespace must be percent encoded"));
    }
    // SQL Server JDBC properties have a different grammar from URI query strings.
    let (base, props) = if s.starts_with("sqlserver://") {
        s.split_once(';').map_or((s, None), |(a, b)| (a, Some(b)))
    } else {
        (s, None)
    };
    let url = url::Url::parse(base)
        .map_err(|_| Error::input("invalid or unsupported database URI/JDBC URL"))?;
    let mut out = Map::new();
    insert(&mut out, "driver", json!(driver(url.scheme())?))?;
    if url.fragment().is_some() {
        return Err(Error::input("URI fragments are not supported"));
    }
    if matches!(url.scheme(), "sqlite" | "duckdb") {
        if url.host_str().is_some_and(|h| !h.is_empty()) {
            return Err(Error::input("file URI must use an absolute path"));
        }
        insert(&mut out, "path", json!(decoded(url.path())?))?;
    } else {
        let host = url
            .host_str()
            .ok_or_else(|| Error::input("URI host is required"))?;
        insert(
            &mut out,
            "host",
            json!(host.trim_start_matches('[').trim_end_matches(']')),
        )?;
        if let Some(port) = url.port() {
            insert(&mut out, "port", json!(port))?;
        }
        if !url.username().is_empty() {
            insert(&mut out, "user", json!(decoded(url.username())?))?;
        }
        if let Some(password) = url.password() {
            insert(&mut out, "password", json!(decoded(password)?))?;
        }
        let db = url.path().strip_prefix('/').unwrap_or(url.path());
        if !db.is_empty() {
            insert(&mut out, "database", json!(decoded(db)?))?;
        }
    }
    if url.scheme() == "rediss" {
        insert(&mut out, "tls", json!("verify"))?;
    }
    for (k, v) in url.query_pairs() {
        let key = match k.as_ref() {
            "sslmode" => {
                let mode = match v.as_ref() {
                    "verify-full" | "verify-ca" => "verify",
                    "disable" => "disable",
                    _ => {
                        return Err(Error::input(
                            "unsupported TLS mode; select verify, disable or insecure explicitly",
                        ));
                    }
                };
                insert(&mut out, "tls", json!(mode))?;
                continue;
            }
            "ssl" | "tls" => {
                let mode = match v.as_ref() {
                    "true" | "verify" => "verify",
                    "false" | "disable" => "disable",
                    "insecure" => "insecure",
                    _ => return Err(Error::input("invalid TLS option")),
                };
                insert(&mut out, "tls", json!(mode))?;
                continue;
            }
            _ => alias(&k).ok_or_else(|| Error::input("unsupported URI option"))?,
        };
        if !matches!(key, "user" | "password" | "database") {
            return Err(Error::input("unsupported URI option"));
        }
        insert(&mut out, key, json!(v))?;
    }
    if let Some(props) = props {
        for prop in props.split(';').filter(|p| !p.is_empty()) {
            let (k, v) = prop
                .split_once('=')
                .ok_or_else(|| Error::input("invalid JDBC property"))?;
            let key = alias(k).ok_or_else(|| Error::input("unsupported JDBC property"))?;
            if !matches!(key, "user" | "password" | "database") {
                return Err(Error::input("unsupported JDBC property"));
            }
            insert(&mut out, key, json!(v))?;
        }
    }
    Ok(out)
}

fn address(value: &str, fields: &mut Map<String, Value>) -> Result<()> {
    // Use URL authority parsing to correctly distinguish bracketed IPv6 and ports.
    let u = url::Url::parse(&format!("tcp://{}", value.trim()))
        .map_err(|_| Error::input("invalid address"))?;
    if !u.username().is_empty()
        || u.password().is_some()
        || u.query().is_some()
        || u.fragment().is_some()
    {
        return Err(Error::input(
            "address cannot contain credentials or options; use URI input",
        ));
    }
    let host = u
        .host_str()
        .ok_or_else(|| Error::input("address host is required"))?;
    insert(
        fields,
        "host",
        json!(host.trim_start_matches('[').trim_end_matches(']')),
    )?;
    if let Some(port) = u.port() {
        insert(fields, "port", json!(port))?;
    }
    if let Some(db) = u.path().strip_prefix('/').filter(|p| !p.is_empty()) {
        insert(fields, "database", json!(decoded(db)?))?;
    }
    Ok(())
}

fn normalize(input: Map<String, Value>) -> Result<Draft> {
    let mut fields = Map::new();
    for (key, value) in input {
        let key = alias(&key).ok_or_else(|| Error::input("unknown input field"))?;
        insert(&mut fields, key, value)?;
    }
    if let Some(v) = fields.remove("uri") {
        for (k, v) in uri(v.as_str().ok_or_else(|| Error::input("URI must be text"))?)? {
            insert(&mut fields, &k, v)?;
        }
    }
    if let Some(v) = fields.remove("address") {
        address(
            v.as_str()
                .ok_or_else(|| Error::input("address must be text"))?,
            &mut fields,
        )?;
    }
    let mut secrets = if let Some(v) = fields.remove("secrets") {
        if v.as_object().is_none_or(|o| {
            o.keys()
                .any(|k| !["password", "ssh", "proxy", "tls_key", "jumps"].contains(&k.as_str()))
        }) {
            return Err(Error::input("invalid secrets object"));
        }
        serde_json::from_value::<Secrets>(v).map_err(|_| Error::input("invalid secrets object"))?
    } else {
        Secrets::default()
    };
    if let Some(v) = fields.remove("password") {
        let p = v
            .as_str()
            .ok_or_else(|| Error::input("password must be text"))?
            .to_owned();
        if secrets.password.as_ref().is_some_and(|s| s != &p) {
            return Err(Error::input("conflicting passwords"));
        }
        secrets.password = Some(p);
    }
    if let Some(v) = fields.get_mut("port") {
        let port = if let Some(p) = v.as_str() {
            p.parse::<u16>().ok()
        } else {
            v.as_u64().and_then(|p| u16::try_from(p).ok())
        }
        .filter(|p| *p != 0)
        .ok_or_else(|| Error::input("invalid port"))?;
        *v = json!(port);
    }
    if let Some(v) = fields.get_mut("driver") {
        *v = json!(driver(
            v.as_str()
                .ok_or_else(|| Error::input("type must be text"))?
        )?);
    }
    if let Some(v) = fields.get_mut("read_only")
        && let Some(s) = v.as_str()
    {
        *v = json!(
            s.parse::<bool>()
                .map_err(|_| Error::input("invalid read_only"))?
        );
    }
    Ok(Draft { fields, secrets })
}

#[allow(
    clippy::too_many_lines,
    reason = "Keep deterministic format recognition and record boundaries together"
)]
pub fn parse(text: &str) -> Result<Vec<Draft>> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    if text.trim().is_empty() {
        return Err(Error::input("input is empty"));
    }
    if matches!(text.trim_start().chars().next(), Some('{' | '[')) {
        let value = parse_unique_json(text)?;
        let values = if let Value::Array(a) = value {
            a
        } else {
            vec![value]
        };
        if values.is_empty() {
            return Err(Error::input("input contains no connections"));
        }
        return values
            .into_iter()
            .map(|v| {
                normalize(
                    v.as_object()
                        .cloned()
                        .ok_or_else(|| Error::input("connection must be an object"))?,
                )
            })
            .collect();
    }
    let first = text.lines().next().unwrap_or_default();
    if first.contains(',')
        && first
            .split(',')
            .all(|k| alias(k.trim().trim_matches('"')).is_some())
    {
        let mut reader = csv::ReaderBuilder::new().from_reader(text.as_bytes());
        let headers = reader
            .headers()
            .map_err(|_| Error::input("invalid CSV header"))?
            .clone();
        let mut out = Vec::new();
        for row in reader.records() {
            let row = row.map_err(|_| Error::input("invalid CSV record"))?;
            let mut fields = Map::new();
            for (k, v) in headers.iter().zip(row.iter()) {
                insert(&mut fields, k, json!(v))?;
            }
            out.push(normalize(fields)?);
        }
        if out.is_empty() {
            return Err(Error::input("CSV contains no connections"));
        }
        return Ok(out);
    }
    let text = text.replace("\r\n", "\n");
    let lines: Vec<&str> = text.lines().collect();
    let mut out = Vec::new();
    let mut i = 0;
    while i < lines.len() {
        if lines[i].trim().is_empty() || lines[i].trim() == "---" {
            i += 1;
            continue;
        }
        let mut fields = Map::new();
        let line = lines[i];
        if line.trim_start().starts_with("jdbc:") || line.contains("://") {
            fields.insert("uri".into(), json!(line));
            i += 1;
        } else if driver(line).is_ok() {
            if lines.len() - i < 5 {
                return Err(Error::input(
                    "incomplete positional connection; use labelled fields",
                ));
            }
            for (key, value) in ["driver", "name", "address", "user", "password"]
                .into_iter()
                .zip(&lines[i..i + 5])
            {
                fields.insert(
                    key.into(),
                    json!(if key == "password" {
                        *value
                    } else {
                        value.trim()
                    }),
                );
            }
            i += 5;
        } else {
            while i < lines.len() && !lines[i].trim().is_empty() && lines[i].trim() != "---" {
                let line = lines[i];
                let pos = line.find([':', '：', '=']).ok_or_else(|| {
                    Error::input("unrecognized text; expected labelled fields or database URI")
                })?;
                let delimiter = line[pos..]
                    .chars()
                    .next()
                    .ok_or_else(|| Error::input("missing separator"))?;
                let key = alias(&line[..pos]).ok_or_else(|| Error::input("unknown field label"))?;
                if key == "driver" && fields.contains_key("driver") {
                    break;
                }
                let value = &line[pos + delimiter.len_utf8()..];
                insert(
                    &mut fields,
                    key,
                    json!(if key == "password" {
                        value
                    } else {
                        value.trim()
                    }),
                )?;
                i += 1;
            }
        }
        out.push(normalize(fields)?);
    }
    if out.is_empty() {
        return Err(Error::input("no connections recognized"));
    }
    Ok(out)
}

fn defaults(kind: &str) -> Result<Value> {
    let port = DRIVERS
        .iter()
        .find(|(k, _)| *k == kind)
        .and_then(|(_, p)| *p);
    if let Some(port) = port {
        let mut v = json!({"driver":kind,"host":"","port":port,"database":"","user":"","tls":"verify","ca_file":null,"ssh":null});
        if kind == "redis" {
            v["database"] = json!(0);
        }
        return Ok(v);
    }
    if matches!(kind, "sqlite" | "duckdb") {
        return Ok(json!({"driver":kind,"path":"","read_only":false}));
    }
    Err(Error::input(
        "this driver requires a complete native target object",
    ))
}

/// Validate supplied fields against the actual serialized Target schema.
fn merge_checked(base: &mut Value, patch: &Map<String, Value>) -> Result<()> {
    for (key, value) in patch {
        let slot = base
            .get_mut(key)
            .ok_or_else(|| Error::input("unknown field in native target/session"))?;
        if value.is_object() && slot.is_object() {
            merge_checked(
                slot,
                value
                    .as_object()
                    .ok_or_else(|| Error::input("invalid object"))?,
            )?;
        } else {
            *slot = value.clone();
        }
    }
    Ok(())
}

impl Draft {
    #[allow(
        clippy::too_many_lines,
        reason = "Keep field-preserving merge validation in one audited path"
    )]
    pub fn build(&self, old: Option<&ConnectionProfile>) -> Result<ConnectionProfile> {
        let mut p = if let Some(p) = old {
            p.clone()
        } else {
            let kind = self
                .fields
                .get("driver")
                .or_else(|| self.fields.get("target").and_then(|t| t.get("driver")))
                .and_then(Value::as_str)
                .ok_or_else(|| Error::input("database type is required"))?;
            let target = self
                .fields
                .get("target")
                .cloned()
                .map_or_else(|| defaults(kind), Ok)?;
            ConnectionProfile {
                id: uuid::Uuid::new_v4().to_string(),
                name: String::new(),
                folder: None,
                environment: Environment::Production,
                color: None,
                mark: None,
                target: serde_json::from_value(target)
                    .map_err(|_| Error::input("invalid/incomplete native target"))?,
                session: nd_store::SessionOptions::default(),
                template: nd_store::Template::default(),
                raw_fields: BTreeMap::new(),
            }
        };
        if old.is_some() && !p.raw_fields.is_empty() {
            // Variable expansion must not silently override a supplied literal.
            for k in self.fields.keys().filter(|k| {
                !matches!(
                    k.as_str(),
                    "name" | "folder" | "environment" | "id" | "color" | "mark"
                )
            }) {
                if k == "target"
                    || p.raw_fields
                        .keys()
                        .any(|r| r == k || r.starts_with(&format!("{k}.")))
                {
                    return Err(Error::input(
                        "field uses workspace variables; edit its raw field in GUI first",
                    ));
                }
            }
        }
        let original =
            serde_json::to_value(&p.target).map_err(|_| Error::input("invalid target"))?;
        let mut target = original.clone();
        // roundtrip supplies serde defaults so only actual fields can be patched.
        let top = [
            "id",
            "name",
            "folder",
            "environment",
            "color",
            "mark",
            "session",
            "target",
        ];
        let mut patch = Map::new();
        for (k, v) in &self.fields {
            if !top.contains(&k.as_str()) {
                patch.insert(k.clone(), v.clone());
            }
        }
        if let Some(native) = self.fields.get("target") {
            for (k, v) in native
                .as_object()
                .ok_or_else(|| Error::input("target must be an object"))?
            {
                insert(&mut patch, k, v.clone())?;
            }
        }
        if patch.get("database").and_then(Value::as_str).is_some() && target["driver"] == "redis" {
            let s = patch["database"].as_str().unwrap_or_default();
            patch.insert(
                "database".into(),
                json!(
                    s.parse::<u16>()
                        .map_err(|_| Error::input("invalid Redis database index"))?
                ),
            );
        }
        merge_checked(&mut target, &patch)?;
        if old.is_some() && target["driver"] != original["driver"] {
            return Err(Error::input(
                "changing driver on an existing connection is not supported",
            ));
        }
        p.target =
            serde_json::from_value(target).map_err(|_| Error::input("invalid target fields"))?;
        // Validate keys again after optional nested structs have been materialized.
        let mut checked =
            serde_json::to_value(&p.target).map_err(|_| Error::input("invalid target"))?;
        merge_checked(&mut checked, &patch)?;
        for (k, v) in &self.fields {
            match k.as_str() {
                "id" => {
                    let id = v.as_str().ok_or_else(|| Error::input("id must be text"))?;
                    if old.is_none() {
                        uuid::Uuid::parse_str(id).map_err(|_| Error::input("id must be a UUID"))?;
                        p.id = id.into();
                    } else if p.id != id {
                        return Err(Error::input("input ID does not match selected connection"));
                    }
                }
                "name" => {
                    p.name = v
                        .as_str()
                        .ok_or_else(|| Error::input("name must be text"))?
                        .trim()
                        .into();
                }
                "folder" => {
                    p.folder = if v.is_null() {
                        None
                    } else {
                        Some(
                            v.as_str()
                                .ok_or_else(|| Error::input("folder must be an ID"))?
                                .into(),
                        )
                    }
                }
                "environment" => {
                    p.environment = serde_json::from_value(v.clone())
                        .map_err(|_| Error::input("invalid environment"))?;
                }
                "color" => {
                    p.color = serde_json::from_value(v.clone())
                        .map_err(|_| Error::input("invalid color"))?;
                }
                "mark" => {
                    p.mark = serde_json::from_value(v.clone())
                        .map_err(|_| Error::input("invalid mark"))?;
                }
                "session" => {
                    let mut session = serde_json::to_value(&p.session)
                        .map_err(|_| Error::input("invalid session"))?;
                    merge_checked(
                        &mut session,
                        v.as_object()
                            .ok_or_else(|| Error::input("session must be an object"))?,
                    )?;
                    p.session = serde_json::from_value(session)
                        .map_err(|_| Error::input("invalid session"))?;
                }
                _ => {}
            }
        }
        if p.name.is_empty() {
            if let Some((host, _)) = p.target.remote() {
                p.name = host.into();
            } else {
                return Err(Error::input("connection name is required"));
            }
        }
        if p.target
            .remote()
            .is_some_and(|(h, p)| h.is_empty() || p == 0)
        {
            return Err(Error::input("valid host and port are required"));
        }
        if let Some(old) = old {
            validate_template_patch(old, &p)?;
        }
        if old.is_none() {
            validate_persistence(&p)?;
        } else {
            validate_value(&Value::Object(patch.clone()))?;
        }
        Ok(p)
    }
}

// Store::save_connection reapplies inherited target/session fields. Refuse changes
// it would discard rather than reporting a successful update that never persisted.
fn validate_template_patch(old: &ConnectionProfile, new: &ConnectionProfile) -> Result<()> {
    let nd_store::Template::Follows { overrides, .. } = &old.template else {
        return Ok(());
    };
    for (before, after, prefix) in [
        (
            serde_json::to_value(&old.target),
            serde_json::to_value(&new.target),
            "",
        ),
        (
            serde_json::to_value(&old.session),
            serde_json::to_value(&new.session),
            "session.",
        ),
    ] {
        let before = before.map_err(|_| Error::input("invalid template profile"))?;
        let after = after.map_err(|_| Error::input("invalid template profile"))?;
        for (field, value) in before
            .as_object()
            .ok_or_else(|| Error::input("invalid template profile"))?
        {
            if after.get(field) != Some(value) && !overrides.contains(&format!("{prefix}{field}")) {
                return Err(Error::input(
                    "field inherits a template; configure its override in GUI first",
                ));
            }
        }
    }
    Ok(())
}

/// For fields capable of carrying inline credentials, accept only structured safe inputs.
/// Existing opaque strings are never printed. CLI refuses to persist new opaque secrets.
pub fn validate_persistence(p: &ConnectionProfile) -> Result<()> {
    validate_value(&serde_json::to_value(&p.target).map_err(|_| Error::input("invalid target"))?)
}
fn validate_value(v: &Value) -> Result<()> {
    fn inspect(v: &Value) -> bool {
        match v {
            Value::Object(o) => o.iter().any(|(k, v)| {
                matches!(
                    k.as_str(),
                    "password" | "token" | "auth_token" | "passphrase"
                ) || (matches!(k.as_str(), "connect_string" | "options")
                    && v.as_str().is_some_and(|s| !s.is_empty()))
                    || (matches!(k.as_str(), "url" | "endpoint")
                        && v.as_str()
                            .filter(|s| k == "url" || !s.is_empty())
                            .is_some_and(|s| {
                                url::Url::parse(s).map_or(true, |u| {
                                    u.password().is_some()
                                        || !u.username().is_empty()
                                        || u.query().is_some()
                                })
                            }))
                    || (k == "host"
                        && v.as_str()
                            .is_some_and(|s| s.contains("://") || s.contains('@')))
                    || inspect(v)
            }),
            Value::Array(a) => a.iter().any(inspect),
            _ => false,
        }
    }
    if inspect(v) {
        return Err(Error::input(
            "opaque connection strings/options may contain credentials; use structured fields and Keychain secrets",
        ));
    }
    Ok(())
}

// serde_json::Value normally accepts duplicate object keys with last-value-wins.
// Reject them, including nested target/secret keys, before interpreting any fields.
struct UniqueValue(Value);
impl<'de> serde::Deserialize<'de> for UniqueValue {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> std::result::Result<Self, D::Error> {
        struct Visitor;
        impl<'de> serde::de::Visitor<'de> for Visitor {
            type Value = UniqueValue;
            fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("JSON without duplicate fields")
            }
            fn visit_bool<E: serde::de::Error>(
                self,
                v: bool,
            ) -> std::result::Result<Self::Value, E> {
                Ok(UniqueValue(json!(v)))
            }
            fn visit_i64<E: serde::de::Error>(self, v: i64) -> std::result::Result<Self::Value, E> {
                Ok(UniqueValue(json!(v)))
            }
            fn visit_u64<E: serde::de::Error>(self, v: u64) -> std::result::Result<Self::Value, E> {
                Ok(UniqueValue(json!(v)))
            }
            fn visit_f64<E: serde::de::Error>(self, v: f64) -> std::result::Result<Self::Value, E> {
                Ok(UniqueValue(json!(v)))
            }
            fn visit_str<E: serde::de::Error>(
                self,
                v: &str,
            ) -> std::result::Result<Self::Value, E> {
                Ok(UniqueValue(json!(v)))
            }
            fn visit_string<E: serde::de::Error>(
                self,
                v: String,
            ) -> std::result::Result<Self::Value, E> {
                Ok(UniqueValue(json!(v)))
            }
            fn visit_unit<E: serde::de::Error>(self) -> std::result::Result<Self::Value, E> {
                Ok(UniqueValue(Value::Null))
            }
            fn visit_none<E: serde::de::Error>(self) -> std::result::Result<Self::Value, E> {
                Ok(UniqueValue(Value::Null))
            }
            fn visit_seq<A: serde::de::SeqAccess<'de>>(
                self,
                mut a: A,
            ) -> std::result::Result<Self::Value, A::Error> {
                let mut v = Vec::new();
                while let Some(item) = a.next_element::<UniqueValue>()? {
                    v.push(item.0);
                }
                Ok(UniqueValue(Value::Array(v)))
            }
            fn visit_map<A: serde::de::MapAccess<'de>>(
                self,
                mut a: A,
            ) -> std::result::Result<Self::Value, A::Error> {
                let mut v = Map::new();
                while let Some(key) = a.next_key::<String>()? {
                    if v.contains_key(&key) {
                        return Err(serde::de::Error::custom("duplicate JSON field"));
                    }
                    v.insert(key, a.next_value::<UniqueValue>()?.0);
                }
                Ok(UniqueValue(Value::Object(v)))
            }
        }
        d.deserialize_any(Visitor)
    }
}
fn parse_unique_json(text: &str) -> Result<Value> {
    serde_json::from_str::<UniqueValue>(text)
        .map(|v| v.0)
        .map_err(|_| Error::input("invalid JSON or duplicate JSON field"))
}
