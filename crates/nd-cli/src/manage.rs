use crate::{
    parser::Draft,
    protocol::{self, Error, Result},
};
use nd_core::Core;
use nd_store::{ConnectionProfile, Folder, Store};
use serde_json::{Value, json};

pub fn summary(p: &ConnectionProfile) -> Value {
    let target = serde_json::to_value(&p.target).unwrap_or_default();
    let mut out = json!({"id":p.id,"name":p.name,"folder":p.folder,"environment":p.environment,
        "driver":target["driver"],"tls":target.get("tls"),"ssh":p.target.ssh().is_some(),
        "proxy":p.target.proxy().is_some(),"clientCertificate":p.target.client_cert().is_some()});
    for key in ["host", "port", "database", "user", "path", "read_only"] {
        if let Some(v) = target.get(key) {
            out[key] = if key == "host"
                && v.as_str()
                    .is_some_and(|s| s.contains("://") || s.contains('@'))
            {
                json!("[redacted invalid host]")
            } else {
                v.clone()
            };
        }
    }
    out
}
pub fn exact(core: &Core, id: &str) -> Result<ConnectionProfile> {
    core.store(|s| s.connection(id))?.ok_or_else(Error::missing)
}
pub fn folder(core: &Core, id: &str) -> Result<Folder> {
    core.store(Store::folders)?
        .into_iter()
        .find(|f| f.id == id)
        .ok_or_else(Error::missing)
}
pub fn check_folder(core: &Core, id: Option<&str>) -> Result<()> {
    if let Some(id) = id {
        folder(core, id)?;
    }
    Ok(())
}
fn folded(s: &str) -> String {
    s.trim().to_lowercase()
}
fn endpoint(p: &ConnectionProfile) -> Value {
    let t = serde_json::to_value(&p.target).unwrap_or_default();
    json!([
        t["driver"],
        t["host"],
        t["port"],
        t["database"],
        t["user"],
        t["path"],
        t["url"],
        t["region"],
        t["endpoint"],
        t["dsn"]
    ])
}
fn duplicate(p: &ConnectionProfile, c: &ConnectionProfile) -> bool {
    p.id == c.id || folded(&p.name) == folded(&c.name) || endpoint(p) == endpoint(c)
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Policy {
    Skip,
    Error,
    Update,
    Rename,
}
impl Policy {
    pub fn parse(s: &str) -> Result<Self> {
        Ok(match s {
            "skip" => Self::Skip,
            "error" => Self::Error,
            "update" => Self::Update,
            "rename" => Self::Rename,
            _ => return Err(Error::input("invalid conflict policy")),
        })
    }
}
fn unique(name: &str, all: &[ConnectionProfile]) -> Result<String> {
    for n in 2..100_000 {
        let name = format!("{name} ({n})");
        if all.iter().all(|p| folded(&p.name) != folded(&name)) {
            return Ok(name);
        }
    }
    Err(Error::conflict())
}

#[allow(
    clippy::too_many_lines,
    reason = "Keep per-record compensation and result emission in one auditable flow"
)]
pub async fn import(
    core: &Core,
    drafts: Vec<Draft>,
    policy: Policy,
    dry: bool,
    jsonl: bool,
    group: Option<&str>,
    confirm: Option<&str>,
) -> Result<Value> {
    let mut all = core.store(Store::connections)?;
    let total = drafts.len();
    let mut results = Vec::new();
    let (mut created, mut updated, mut skipped, mut failed) = (0, 0, 0, 0);
    let mut virtual_group: Option<String> = None;
    if jsonl {
        protocol::event("started", true, json!({"total":total,"dryRun":dry})).await?;
    }
    for (index, mut draft) in drafts.into_iter().enumerate() {
        let mut new_folder = None;
        let result: Result<(String, ConnectionProfile)> = async {
            if !dry { all=core.store(Store::connections)?; }
            if let Some(name) = group {
                if draft.fields.contains_key("folder") {
                    return Err(Error::input("choose input folder or --group"));
                }
                if name.trim().is_empty() {
                    return Err(Error::input("group name is empty"));
                }
                let folders = core.store(Store::folders)?;
                let matches: Vec<_> = folders
                    .iter()
                    .filter(|f| f.parent.is_none() && folded(&f.name) == folded(name))
                    .collect();
                let id = match matches.as_slice() {
                    [f] => f.id.clone(),
                    [] => virtual_group
                        .clone()
                        .unwrap_or_else(|| uuid::Uuid::new_v4().to_string()),
                    _ => return Err(Error::conflict()),
                };
                if matches.is_empty() {
                    new_folder = Some(Folder {
                        id: id.clone(),
                        name: name.into(),
                        parent: None,
                        tint: None,
                        mark: None,
                        collapsed: false,
                    });
                }
                draft.fields.insert("folder".into(), json!(id));
            }
            // ID takes precedence; names never silently select multiple connections.
            let selected = if let Some(id) = draft.fields.get("id").and_then(Value::as_str) {
                all.iter().find(|p| p.id == id).cloned()
            } else {
                let matches: Vec<_> = all
                    .iter()
                    .filter(|p| {
                        draft
                            .fields
                            .get("name")
                            .and_then(Value::as_str)
                            .is_some_and(|n| folded(n) == folded(&p.name))
                    })
                    .collect();
                match matches.as_slice() {
                    [one] => Some((*one).clone()),
                    [] => None,
                    _ if policy == Policy::Rename => None,
                    _ => return Err(Error::conflict()),
                }
            };
            let provisional = draft.build(if policy == Policy::Update {
                selected.as_ref()
            } else {
                None
            })?;
            let matches: Vec<_> = all.iter().filter(|p| duplicate(&provisional, p)).collect();
            let mut p = provisional;
            let mut action = "created";
            if !matches.is_empty() {
                match policy {
                    Policy::Skip => {
                        let existing = selected
                            .as_ref()
                            .or_else(|| matches.first().copied().filter(|_| matches.len() == 1))
                            .ok_or_else(Error::conflict)?;
                        return Ok(("skipped".into(), existing.clone()));
                    }
                    Policy::Error => return Err(Error::conflict()),
                    Policy::Rename => {
                        p.id = uuid::Uuid::new_v4().to_string();
                        if all.iter().any(|e| folded(&e.name) == folded(&p.name)) {
                            p.name = unique(&p.name, &all)?;
                        }
                    }
                    Policy::Update => {
                        let old = match selected.as_ref() {
                            Some(p) => p,
                            None => match matches.as_slice() {
                                [p] => p,
                                _ => return Err(Error::conflict()),
                            },
                        };
                        // A supplied ID may never redirect an update to another ID.
                        p = draft.build(Some(old))?;
                        action = "updated";
                    }
                }
            }
            if dry && p.template == nd_store::Template::Model
                && all.iter().find(|old| old.id == p.id).is_some_and(|old| old.target != p.target || old.session != p.session)
                && all.iter().any(|f| matches!(&f.template,nd_store::Template::Follows { id,.. } if id == &p.id)) {
                return Err(Error::input("dry-run of template propagation is not supported; review the model and followers in GUI"));
            }
            if new_folder.is_none() {
                check_folder(core, p.folder.as_deref())?;
            }
            if let Some(old) = all.iter().find(|old| old.id == p.id)
                && old.environment == nd_store::Environment::Production
                && p.environment != old.environment
                && confirm != Some(old.name.as_str())
            {
                return Err(Error::new(
                    6,
                    "CONFIRMATION_REQUIRED",
                    "production downgrade requires --confirm with the original connection name",
                ));
            }
            if !dry {
                if let Some(f) = &new_folder {
                    core.store(|s| s.save_folder(f))?;
                }
                if let Err(e) = core
                    .save_connection_confirmed(&p, draft.secrets, confirm)
                    .await
                {
                    if let Some(f) = &new_folder
                        && core.store(|s| s.delete_folder(&f.id)).is_err()
                    {
                        return Err(Error::new(
                            8,
                            "RECOVERY_REQUIRED",
                            "connection failed and group cleanup failed",
                        ));
                    }
                    let mut error = Error::from(e);
                    error.data = json!({"id":p.id});
                    return Err(error);
                }
                p=exact(core,&p.id)?;
            }
            if let Some(f) = &new_folder {
                virtual_group = Some(f.id.clone());
            }
            all.retain(|e| e.id != p.id);
            all.push(p.clone());
            Ok((action.into(), p))
        }
        .await;
        let item = match result {
            Ok((action, p)) => {
                match action.as_str() {
                    "created" => created += 1,
                    "updated" => updated += 1,
                    _ => skipped += 1,
                }
                let data =
                    json!({"index":index,"action":action,"connection":summary(&p),"dryRun":dry});
                if jsonl {
                    protocol::event(
                        match action.as_str() {
                            "created" => "connection_created",
                            "updated" => "connection_updated",
                            _ => "connection_skipped",
                        },
                        true,
                        data.clone(),
                    )
                    .await?;
                }
                data
            }
            Err(e) => {
                failed += 1;
                let data = json!({"index":index,"action":"failed","code":e.code,"message":e.message,"details":e.data});
                if jsonl {
                    protocol::event("connection_failed", false, data.clone()).await?;
                }
                if e.exit == 8 {
                    let mut e = e;
                    e.data = json!({"index":index,"affected":e.data,"created":created,"updated":updated,"skipped":skipped,"failed":failed});

                    return Err(e);
                }
                data
            }
        };
        results.push(item);
        if jsonl {
            protocol::event("progress", true, json!({"processed":index+1,"total":total})).await?;
        }
    }
    let data = json!({"total":total,"created":created,"updated":updated,"skipped":skipped,"failed":failed,"dryRun":dry,"results":results});

    if failed > 0 {
        let mut e = Error::new(9, "BATCH_FAILED", "one or more connections failed");
        e.data = data;
        return Err(e);
    }
    Ok(data)
}

pub fn folder_tree(
    folders: &[Folder],
    connections: &[ConnectionProfile],
    parent: Option<&str>,
    depth: usize,
) -> Result<Value> {
    if depth > folders.len() {
        return Err(Error::input("folder cycle detected"));
    }
    let mut nodes = Vec::new();
    for f in folders.iter().filter(|f| f.parent.as_deref() == parent) {
        nodes.push(json!({"kind":"folder","id":f.id,"name":f.name,"children":folder_tree(folders,connections,Some(&f.id),depth+1)?}));
    }
    for c in connections.iter().filter(|c| c.folder.as_deref() == parent) {
        nodes.push(json!({"kind":"connection","id":c.id,"name":c.name}));
    }
    Ok(json!(nodes))
}

pub async fn update(core: &Core, id: &str, draft: Draft, confirm: Option<&str>) -> Result<Value> {
    let old = exact(core, id)?;
    let p = draft.build(Some(&old))?;
    check_folder(core, p.folder.as_deref())?;
    core.save_connection_confirmed(&p, draft.secrets, confirm)
        .await
        .map_err(|e| {
            let mut e = Error::from(e);
            e.data = json!({"id":id});
            e
        })?;
    Ok(summary(&exact(core, id)?))
}

pub async fn test_connections(
    core: &Core,
    profiles: Vec<ConnectionProfile>,
    concurrency: usize,
    timeout: u64,
    jsonl: bool,
) -> Result<Value> {
    test_connections_with_secrets(
        core,
        profiles
            .into_iter()
            .map(|p| (p, nd_core::Secrets::default()))
            .collect(),
        concurrency,
        timeout,
        jsonl,
    )
    .await
}

pub(crate) async fn test_connections_with_secrets(
    core: &Core,
    profiles: Vec<(ConnectionProfile, nd_core::Secrets)>,
    concurrency: usize,
    timeout: u64,
    jsonl: bool,
) -> Result<Value> {
    use futures_util::{StreamExt, stream};
    use std::time::Duration;
    if !(1..=64).contains(&concurrency) || !(1..=3600).contains(&timeout) {
        return Err(Error::input("invalid concurrency or timeout"));
    }
    let total = profiles.len();
    if jsonl {
        protocol::event("started", true, json!({"total":total})).await?;
    }
    let mut stream = stream::iter(profiles).map(|(p, secrets)| async move {
        let result = tokio::time::timeout(Duration::from_secs(timeout),core.test_connection(&p,secrets)).await;
        let error = match result {
            Ok(Ok(_)) => None, Ok(Err(e)) => Some(Error::from(e)),
            Err(_) => Some(Error::new(7,"TIMEOUT","connection test deadline exceeded")),
        };
        json!({"id":p.id,"success":error.is_none(),"code":error.as_ref().map_or("OK",|e|e.code.as_str()),"message":error.as_ref().map_or("connection succeeded",|e|e.message.as_ref())})
    }).buffer_unordered(concurrency);
    let mut results = Vec::new();
    let mut failed = 0;
    while let Some(result) = stream.next().await {
        if result["success"] != true {
            failed += 1;
        }
        if jsonl {
            protocol::event(
                if result["success"] == true {
                    "connection_tested"
                } else {
                    "connection_failed"
                },
                result["success"] == true,
                result.clone(),
            )
            .await?;
            protocol::event(
                "progress",
                true,
                json!({"processed":results.len()+1,"total":total}),
            )
            .await?;
        }
        results.push(result);
    }
    let data = json!({"total":total,"failed":failed,"results":results});

    if failed > 0 {
        let mut e = Error::new(7, "TEST_FAILED", "one or more connection tests failed");
        e.data = data;
        return Err(e);
    }
    Ok(data)
}
