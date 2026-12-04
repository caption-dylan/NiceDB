use crate::{
    args::{Args, HELP},
    manage::{self, Policy},
    parser::{self, Draft},
    protocol::{self, Error, Result},
};
use nd_core::{Core, ExportFormat};
use nd_net::KnownHosts;
use nd_store::{ExportSelection, Folder, ImportChoice, Resolution, Store, Workspace};
use serde_json::{Value, json};
use std::{
    io::{self, IsTerminal, Read},
    path::PathBuf,
    sync::Arc,
};
use zeroize::Zeroizing;

const INPUT_VALUES: &[&str] = &[
    "file",
    "driver",
    "name",
    "host",
    "port",
    "database",
    "user",
    "environment",
    "folder",
];
const INPUT_FLAGS: &[&str] = &["stdin", "password-prompt", "password-stdin"];

fn input(args: &Args) -> Result<Option<Zeroizing<String>>> {
    args.input
        .as_ref()
        .map(|bytes| {
            String::from_utf8(bytes.clone())
                .map(Zeroizing::new)
                .map_err(|_| Error::input("input must be UTF-8"))
        })
        .transpose()
}
fn read_limited(reader: impl Read) -> Result<Zeroizing<String>> {
    let mut out = Zeroizing::new(String::new());
    reader
        .take(16 * 1024 * 1024 + 1)
        .read_to_string(&mut out)
        .map_err(|_| Error::io())?;
    if out.len() > 16 * 1024 * 1024 {
        return Err(Error::input("input exceeds 16 MiB limit"));
    }
    Ok(out)
}
fn read_stdin() -> Result<Zeroizing<String>> {
    read_limited(io::stdin().lock())
}
fn read_secret(args: &Args, kind: &str, required: bool) -> Result<Option<String>> {
    let stdin = format!("{kind}-stdin");
    let prompt = format!("{kind}-prompt");
    if args.has(&stdin) {
        let mut s = read_stdin()?;
        if s.ends_with('\n') {
            s.pop();
            if s.ends_with('\r') {
                s.pop();
            }
        }
        return Ok(Some(s.to_string()));
    }
    if args.has(&prompt) || required {
        if !io::stdin().is_terminal() {
            return Err(Error::input(
                "secure prompt needs a terminal; use a dedicated STDIN stream",
            ));
        }
        return rpassword::prompt_password(if kind == "password" {
            "Database password: "
        } else {
            "Package passphrase: "
        })
        .map(Some)
        .map_err(|_| Error::io());
    }
    Ok(None)
}
/// Resolve files, terminal input and secrets in the calling CLI, never in the GUI.
pub fn prepare(mut args: Args) -> Result<Args> {
    validate(&args)?;
    args.cwd = Some(std::env::current_dir().map_err(|_| Error::io())?);
    if args.has("stdin") {
        args.input = Some(read_stdin()?.as_bytes().to_vec());
    } else if let Some(path) = args.get("file") {
        let file = std::fs::File::open(path).map_err(|_| Error::io())?;
        let mut bytes = Vec::new();
        file.take(32 * 1024 * 1024 + 1)
            .read_to_end(&mut bytes)
            .map_err(|_| Error::io())?;
        if bytes.len() > 32 * 1024 * 1024 {
            return Err(Error::input("input file is too large for local management"));
        }
        args.input = Some(bytes);
    }
    let package = args.input.as_deref().is_some_and(is_package);
    if !package
        && args
            .input
            .as_ref()
            .is_some_and(|b| b.len() > 16 * 1024 * 1024)
    {
        return Err(Error::input("input exceeds 16 MiB limit"));
    }
    args.password = read_secret(&args, "password", false)?;
    let export = matches!(
        args.command
            .iter()
            .map(String::as_str)
            .collect::<Vec<_>>()
            .as_slice(),
        ["connection", "export"] | ["backup", "create"]
    );
    let importing = matches!(
        args.command
            .iter()
            .map(String::as_str)
            .collect::<Vec<_>>()
            .as_slice(),
        ["connection", "import"] | ["backup", "restore"]
    );
    let sealed = importing && args.input.as_deref().is_some_and(nd_pack::is_sealed);
    args.passphrase = read_secret(&args, "passphrase", export || sealed)?;
    if let Some(out) = args.options.get_mut("out") {
        let path = PathBuf::from(&*out);
        if path.is_relative() {
            std::env::current_dir()
                .map_err(|_| Error::io())?
                .join(path)
                .to_str()
                .ok_or_else(Error::io)?
                .clone_into(out);
        }
    }
    Ok(args)
}

fn is_package(bytes: &[u8]) -> bool {
    nd_pack::is_sealed(bytes)
        || serde_json::from_slice::<Value>(bytes)
            .is_ok_and(|v| v["format"] == nd_store::PLAIN_FORMAT)
}

fn drafts(args: &Args) -> Result<Vec<Draft>> {
    let mut out = if let Some(input) = input(args)? {
        parser::parse(&input)?
    } else {
        vec![Draft::default()]
    };
    for d in &mut out {
        for key in INPUT_VALUES
            .iter()
            .copied()
            .chain(["tls"])
            .filter(|k| *k != "file")
        {
            if let Some(value) = args.get(key) {
                let value = if key == "driver" {
                    json!(parser::driver(value)?)
                } else if key == "port" {
                    json!(
                        value
                            .parse::<u16>()
                            .map_err(|_| Error::input("invalid port"))?
                    )
                } else {
                    json!(value)
                };
                if d.fields.get(key).is_some_and(|v| v != &value) {
                    return Err(Error::input("option conflicts with input field"));
                }
                d.fields.insert(key.into(), value);
            }
        }
    }
    if let Some(cwd) = args.cwd.as_deref() {
        for draft in &mut out {
            if let Some(path) = draft.fields.get_mut("path") {
                absolute_path(path, cwd)?;
            }
            if let Some(target) = draft.fields.get_mut("target") {
                normalize_paths(target, cwd)?;
            }
        }
    }
    if let Some(password) = args.password.clone() {
        if out.len() != 1 {
            return Err(Error::input(
                "password prompt/STDIN requires one connection",
            ));
        }
        if out[0]
            .secrets
            .password
            .as_ref()
            .is_some_and(|p| p != &password)
        {
            return Err(Error::input("conflicting passwords"));
        }
        out[0].secrets.password = Some(password);
    }
    Ok(out)
}
fn absolute_path(value: &mut Value, cwd: &std::path::Path) -> Result<()> {
    if let Some(path) = value.as_str().filter(|p| !p.is_empty())
        && std::path::Path::new(path).is_relative()
    {
        *value = json!(cwd.join(path).to_str().ok_or_else(Error::io)?);
    }
    Ok(())
}
fn normalize_paths(value: &mut Value, cwd: &std::path::Path) -> Result<()> {
    match value {
        Value::Object(map) => {
            for (key, value) in map {
                if ["path", "ca_file", "cert", "key", "driver_path"].contains(&key.as_str()) {
                    absolute_path(value, cwd)?;
                } else {
                    normalize_paths(value, cwd)?;
                }
            }
        }
        Value::Array(values) => {
            for value in values {
                normalize_paths(value, cwd)?;
            }
        }
        _ => {}
    }
    Ok(())
}

fn one(mut drafts: Vec<Draft>) -> Result<Draft> {
    if drafts.len() != 1 {
        return Err(Error::input("command requires exactly one connection"));
    }
    Ok(drafts.remove(0))
}
fn confirmed(args: &Args) -> Result<()> {
    if !args.has("yes") {
        return Err(Error::new(
            6,
            "CONFIRMATION_REQUIRED",
            "operation requires --yes",
        ));
    }
    Ok(())
}
pub fn open() -> Result<Core> {
    let dir = nd_store::data_dir().ok_or_else(Error::io)?;
    std::fs::create_dir_all(&dir).map_err(|_| Error::io())?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700))
            .map_err(|_| Error::io())?;
    }
    let store = Store::open(&dir.join("nicedb.sqlite"))?;
    let mut files = vec![dir.join("known_hosts")];
    if let Some(home) = dirs::home_dir() {
        files.insert(0, home.join(".ssh/known_hosts"));
    }
    Ok(Core::new(
        store,
        Arc::new(nd_secrets::Keychain::new(&dir)),
        KnownHosts { files },
    ))
}
fn workspace_summary(w: &Workspace) -> Value {
    json!({"id":w.id,"name":w.name,"folders":w.folders,"connections":w.connections})
}
async fn export(core: &Core, args: &Args, backup: bool) -> Result<Value> {
    let out = PathBuf::from(args.need("out")?);
    if out.extension().is_none_or(|s| s != "nicedb") {
        return Err(Error::input("encrypted export needs .nicedb extension"));
    }
    let passphrase = args
        .passphrase
        .clone()
        .ok_or_else(|| Error::input("passphrase required"))?;
    if passphrase.is_empty() {
        return Err(Error::input("passphrase cannot be empty"));
    }
    let mut selection = ExportSelection {
        secrets: true,
        ..Default::default()
    };
    if backup {
        selection.folders = core
            .store(Store::folders)?
            .into_iter()
            .map(|f| f.id)
            .collect();
        selection.connections = core
            .store(Store::connections)?
            .into_iter()
            .map(|c| c.id)
            .collect();
        selection.workspaces = core
            .store(Store::workspaces)?
            .list
            .into_iter()
            .map(|w| w.id)
            .collect();
        selection.history = true;
        selection.settings = true;
        selection.library = true;
    } else if let Some(id) = args.get("id") {
        manage::exact(core, id)?;
        selection.connections.push(id.into());
    } else {
        selection.connections = core
            .store(Store::connections)?
            .into_iter()
            .map(|c| c.id)
            .collect();
        selection.folders = core
            .store(Store::folders)?
            .into_iter()
            .map(|f| f.id)
            .collect();
    }
    // Refuse overwrite and create restrictive permissions before Core writes encrypted bytes.
    let mut opts = std::fs::OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let file = opts.open(&out).map_err(|_| {
        Error::new(
            1,
            "OUTPUT_UNAVAILABLE",
            "destination already exists or cannot be created",
        )
    })?;
    if let Err(e) = core
        .export_package(out, selection, ExportFormat::Sealed { passphrase })
        .await
    {
        drop(file);
        return Err(e.into());
    }
    Ok(
        json!({"format":"nicedb-package","encrypted":true,"scope":if backup {"official logical backup"} else {"connections"},"completeFilesystemBackup":false}),
    )
}
fn check_package_ambiguity(
    core: &Core,
    preview: &nd_store::ImportPreview,
    policy: Policy,
) -> Result<()> {
    if policy == Policy::Rename {
        return Ok(());
    }
    let connections = core.store(Store::connections)?;
    let folders = core.store(Store::folders)?;
    let workspaces = core.store(Store::workspaces)?;
    let same = |a: &str, b: &str| a.trim().to_lowercase() == b.trim().to_lowercase();
    for item in &preview.items {
        if let Some(nd_store::Conflict::SameName { existing }) = &item.conflict {
            let count =
                match item.kind {
                    nd_store::ItemKind::Connection => connections
                        .iter()
                        .filter(|p| same(&p.name, &item.name))
                        .count(),
                    nd_store::ItemKind::Workspace => workspaces
                        .list
                        .iter()
                        .filter(|w| same(&w.name, &item.name))
                        .count(),
                    nd_store::ItemKind::Folder => folders
                        .iter()
                        .find(|f| &f.id == existing)
                        .map_or(0, |matched| {
                            folders
                                .iter()
                                .filter(|f| {
                                    f.parent == matched.parent && same(&f.name, &matched.name)
                                })
                                .count()
                        }),
                    nd_store::ItemKind::Settings => 0,
                };
            if count > 1 {
                return Err(Error::conflict());
            }
        }
    }
    Ok(())
}

async fn package_import(core: &Core, args: &Args, restore: bool) -> Result<Value> {
    if restore {
        confirmed(args)?;
    }
    args.need("file")?;
    let bytes = args.input.as_deref().ok_or_else(Error::io)?;
    let sealed = nd_pack::is_sealed(bytes);
    let passphrase = args.passphrase.clone();
    let (package, _) = nd_core::decode_package(bytes, passphrase.as_deref())?;
    for p in &package.connections {
        parser::validate_persistence(p)?;
    }
    // Reuse the same public variable predicates enforced by GUI workspace_save.
    for workspace in &package.workspaces {
        if workspace
            .vars
            .keys()
            .any(|name| !nd_store::valid_name(name) || nd_store::secret_like(name))
        {
            return Err(Error::input(
                "package contains invalid or secret-like workspace variables",
            ));
        }
    }
    let policy = Policy::parse(args.get("conflict").unwrap_or("skip"))?;
    if policy == Policy::Update {
        return Err(Error::input(
            "official packages are full snapshots; field-preserving update requires text/JSON input",
        ));
    }
    let preview = core.store(|s| s.preview_import(&package))?;
    check_package_ambiguity(core, &preview, policy)?;
    if args.has("jsonl") {
        protocol::event(
            "started",
            true,
            json!({"total":preview.items.len(),"officialPackage":true,"dryRun":args.has("dry-run")}),
        ).await?;
    }
    if policy == Policy::Error && preview.items.iter().any(|i| i.conflict.is_some()) {
        return Err(Error::conflict());
    }
    if args.has("dry-run") {
        return Ok(
            json!({"dryRun":true,"sealed":sealed,"items":preview.items.iter().map(|i| json!({"kind":i.kind,"id":i.id,"name":i.name,"conflict":i.conflict})).collect::<Vec<_>>()}),
        );
    }
    let choices: Vec<_> = preview
        .items
        .iter()
        .map(|i| ImportChoice {
            kind: i.kind,
            id: i.id.clone(),
            resolution: if policy == Policy::Rename {
                Resolution::KeepBoth
            } else {
                Resolution::Skip
            },
        })
        .collect();
    // Settings are never replaced implicitly. Official restore merges selected logical objects.
    let total = preview.items.len();
    let outcome = core.apply_package(package, choices).await?;
    if args.has("jsonl") {
        protocol::event("progress", true, json!({"processed":total,"total":total})).await?;
    }
    serde_json::to_value(outcome).map_err(|_| Error::io())
}

fn temporary_test(args: &Args) -> bool {
    args.command
        .iter()
        .map(String::as_str)
        .eq(["connection", "test"])
        && !args.has("all")
        && args.get("id").is_none()
}

/// A temporary test never opens the on-disk configuration or the system Keychain.
fn temporary_core() -> Result<Core> {
    let mut files = Vec::new();
    if let Some(home) = dirs::home_dir() {
        files.push(home.join(".ssh/known_hosts"));
    }
    if let Some(dir) = nd_store::data_dir() {
        files.push(dir.join("known_hosts"));
    }
    Ok(Core::new(
        Store::open_in_memory()?,
        Arc::new(nd_secrets::Memory::default()),
        KnownHosts { files },
    ))
}

async fn tests(core: &Core, args: &Args) -> Result<Value> {
    let concurrency = args
        .get("concurrency")
        .unwrap_or("4")
        .parse::<usize>()
        .ok()
        .filter(|n| (1..=64).contains(n))
        .ok_or_else(|| Error::input("concurrency must be 1..64"))?;
    let timeout = args
        .get("timeout")
        .unwrap_or("15")
        .parse::<u64>()
        .ok()
        .filter(|n| (1..=3600).contains(n))
        .ok_or_else(|| Error::input("timeout must be 1..3600 seconds"))?;
    if temporary_test(args) {
        let mut draft = one(drafts(args)?)?;
        if ["id", "folder", "session"]
            .iter()
            .any(|key| draft.fields.contains_key(*key))
        {
            return Err(Error::input(
                "temporary tests do not accept saved IDs, folders or session initialization",
            ));
        }
        draft
            .fields
            .entry("name")
            .or_insert_with(|| json!("Temporary connection"));
        let profile = draft.build(None)?;
        return manage::test_connections_with_secrets(
            core,
            vec![(profile, draft.secrets)],
            concurrency,
            timeout,
            args.has("jsonl"),
        )
        .await;
    }
    let profiles = if let Some(id) = args.get("id") {
        vec![manage::exact(core, id)?]
    } else {
        core.store(Store::connections)?
    };
    manage::test_connections(core, profiles, concurrency, timeout, args.has("jsonl")).await
}

#[allow(
    clippy::too_many_lines,
    reason = "Keep the command schema and exhaustive dispatch table together"
)]
pub fn validate(args: &Args) -> Result<()> {
    let cmd: Vec<&str> = args.command.iter().map(String::as_str).collect();
    // Validate before reading credentials or creating a store.
    match cmd.as_slice() {
        ["help" | "version" | "doctor"]
        | ["config", "path"]
        | ["driver" | "connection" | "workspace", "list"]
        | ["folder", "list" | "tree"] => args.validate(&[], &[])?,
        ["connection", "get"] => args.validate(&["id"], &[])?,
        ["connection", "parse"] => args.validate(&["file"], &["stdin"])?,
        ["connection", "add" | "update"] => {
            let mut values = INPUT_VALUES.to_vec();
            values.extend(["id", "confirm"]);
            args.validate(&values, INPUT_FLAGS)?;
            if cmd[1] == "add" && args.get("id").is_some() {
                return Err(Error::input(
                    "new IDs are generated automatically; supply ID in input only for controlled imports",
                ));
            }
        }
        ["connection", "import"] => {
            let mut values = INPUT_VALUES.to_vec();
            values.extend(["group", "conflict", "confirm"]);
            let mut flags = INPUT_FLAGS.to_vec();
            flags.extend(["dry-run", "passphrase-prompt", "passphrase-stdin"]);
            args.validate(&values, &flags)?;
        }
        ["connection" | "folder", "delete"] => args.validate(&["id"], &["yes"])?,
        ["connection", "copy"] => args.validate(&["id", "name", "folder"], &[])?,
        ["connection", "move"] => args.validate(&["id", "folder"], &[])?,
        ["connection", "test"] => {
            if args.has("all") && args.get("id").is_some() {
                return Err(Error::input("choose --id or --all"));
            }
            if temporary_test(args) {
                args.validate(
                    &[
                        "driver",
                        "name",
                        "host",
                        "port",
                        "database",
                        "user",
                        "tls",
                        "file",
                        "concurrency",
                        "timeout",
                    ],
                    INPUT_FLAGS,
                )?;
                if args.get("driver").is_none() && args.get("file").is_none() && !args.has("stdin")
                {
                    return Err(Error::input(
                        "choose --id, --all, --driver, --stdin or --file",
                    ));
                }
            } else {
                args.validate(&["id", "concurrency", "timeout"], &["all"])?;
            }
        }
        ["folder", "create"] => args.validate(&["name", "parent"], &[])?,
        ["folder" | "workspace", "rename"] => args.validate(&["id", "name"], &[])?,
        ["workspace", "create"] => args.validate(&["name", "folder", "id"], &[])?,
        ["connection", "export"] => {
            args.validate(&["id", "out"], &["passphrase-prompt", "passphrase-stdin"])?;
        }
        ["backup", "create"] => {
            args.validate(&["out"], &["passphrase-prompt", "passphrase-stdin"])?;
        }
        ["backup", "restore"] => args.validate(
            &["file", "conflict"],
            &["yes", "dry-run", "passphrase-prompt", "passphrase-stdin"],
        )?,
        _ => return Err(Error::input("unknown command; see help")),
    }
    if matches!(
        cmd.as_slice(),
        ["connection" | "folder", "delete"] | ["backup", "restore"]
    ) {
        confirmed(args)?;
    }
    Ok(())
}

pub fn needs_store(args: &Args) -> bool {
    !temporary_test(args)
        && !matches!(
            args.command
                .iter()
                .map(String::as_str)
                .collect::<Vec<_>>()
                .as_slice(),
            ["help" | "version"]
                | ["config", "path"]
                | ["driver", "list"]
                | ["connection", "parse"]
        )
}

pub fn modifies(args: &Args) -> bool {
    !args.has("dry-run")
        && matches!(
            args.command
                .iter()
                .map(String::as_str)
                .collect::<Vec<_>>()
                .as_slice(),
            [
                "connection",
                "add" | "update" | "delete" | "copy" | "move" | "import"
            ] | ["folder", "create" | "rename" | "delete"]
                | ["workspace", "create" | "rename"]
                | ["backup", "restore"]
        )
}

/// Execute against the one owning Core; caller holds its management gate.
#[allow(clippy::too_many_lines, reason = "Exhaustive command dispatch")]
pub async fn execute(args: &Args, core: Option<&Core>) -> Result<Value> {
    validate(args)?;
    let cmd: Vec<&str> = args.command.iter().map(String::as_str).collect();
    match cmd.as_slice() {
        ["help"] => return Ok(json!({"help":HELP})),
        ["version"] => return Ok(json!({"version":env!("CARGO_PKG_VERSION"),"protocolVersion":1})),
        ["config", "path"] => {
            let dir = nd_store::data_dir().ok_or_else(Error::io)?;
            return Ok(
                json!({"directory":dir,"database":dir.join("nicedb.sqlite"),"lock":dir.join("nicedb.sqlite.lock"),"credentialService":"app.nicedb.desktop"}),
            );
        }
        ["driver", "list"] => {
            return Ok(
                json!({"drivers":parser::DRIVERS.iter().map(|(d,_)|json!({"id":d,"registered":true,"runtimeDependenciesChecked":false})).collect::<Vec<_>>()}),
            );
        }
        ["connection", "test"] if temporary_test(args) => {
            let core = temporary_core()?;
            return tests(&core, args).await;
        }
        ["connection", "parse"] => {
            let text = input(args)?.ok_or_else(|| Error::input("--stdin or --file is required"))?;
            let previews=parser::parse(&text)?.iter().map(|d| d.build(None).map(|p|json!({"connection":manage::summary(&p),"passwordSupplied":d.secrets.password.is_some()}))).collect::<Result<Vec<_>>>()?;
            return Ok(json!({"connections":previews}));
        }
        _ => {}
    }
    if matches!(
        cmd.as_slice(),
        ["connection" | "folder", "delete"] | ["backup", "restore"]
    ) {
        confirmed(args)?;
    }
    let core = core.ok_or_else(Error::io)?;
    match cmd.as_slice() {
        ["doctor"] => Ok(
            json!({"store":"ok","connections":core.store(Store::connections)?.len(),"exclusiveLock":"held","keychain":"not probed (no credential writes)","drivers":"compiled; use connection test for runtime checks","coordination":"single owner with authenticated local IPC"}),
        ),
        ["connection", "list"] => Ok(json!(
            core.store(Store::connections)?
                .iter()
                .map(manage::summary)
                .collect::<Vec<_>>()
        )),
        ["connection", "get"] => Ok(manage::summary(&manage::exact(core, args.need("id")?)?)),
        ["connection", "add"] => {
            let d = one(drafts(args)?)?;
            let p = d.build(None)?;
            if core
                .store(Store::connections)?
                .iter()
                .any(|c| c.id == p.id || c.name.trim().eq_ignore_ascii_case(p.name.trim()))
            {
                return Err(Error::conflict());
            }
            manage::check_folder(core, p.folder.as_deref())?;
            core.save_connection(&p, d.secrets).await.map_err(|e| {
                let mut e = Error::from(e);
                e.data = json!({"id":p.id});
                e
            })?;
            Ok(manage::summary(&p))
        }
        ["connection", "update"] => {
            manage::update(
                core,
                args.need("id")?,
                one(drafts(args)?)?,
                args.get("confirm"),
            )
            .await
        }
        ["connection", "delete"] => {
            confirmed(args)?;
            let id = args.need("id")?;
            manage::exact(core, id)?;
            if core.connection_in_use(id)? {
                return Err(Error::new(
                    5,
                    "CONNECTION_IN_USE",
                    "connection has open GUI sessions; disconnect it before deletion",
                ));
            }
            core.delete_connection(id).await?;
            Ok(json!({"id":id,"deleted":true}))
        }
        ["connection", "copy"] => {
            let source = args.need("id")?;
            let mut p = manage::exact(core, source)?;
            parser::validate_persistence(&p)?;
            p.id = uuid::Uuid::new_v4().to_string();
            p.name = args.need("name")?.trim().into();
            if p.name.is_empty() {
                return Err(Error::input("name is empty"));
            }
            if core
                .store(Store::connections)?
                .iter()
                .any(|c| c.name.trim().eq_ignore_ascii_case(&p.name))
            {
                return Err(Error::conflict());
            }
            if let Some(folder) = args.get("folder") {
                p.folder = if folder == "root" {
                    None
                } else {
                    Some(folder.into())
                };
            }
            manage::check_folder(core, p.folder.as_deref())?;
            core.copy_connection(source, &p).await?;
            Ok(manage::summary(&p))
        }
        ["connection", "move"] => {
            let id = args.need("id")?;
            manage::exact(core, id)?;
            let folder = args.need("folder")?;
            let parent = if folder == "root" { None } else { Some(folder) };
            manage::check_folder(core, parent)?;
            core.store(|s| {
                s.move_node(
                    &nd_store::TreeNode::Connection(id.into()),
                    parent,
                    usize::MAX,
                )
            })?;
            Ok(manage::summary(&manage::exact(core, id)?))
        }
        ["connection", "import"] => {
            if args.get("file").is_some() && args.input.as_deref().is_some_and(is_package) {
                if args.get("group").is_some()
                    || INPUT_VALUES
                        .iter()
                        .any(|k| *k != "file" && args.get(k).is_some())
                    || args.has("password-prompt")
                    || args.has("password-stdin")
                    || args.get("confirm").is_some()
                {
                    return Err(Error::input(
                        "official package import does not accept connection field overrides",
                    ));
                }
                let data = package_import(core, args, false).await?;
                return Ok(data);
            }
            if args.get("file").is_none() && !args.has("stdin") {
                return Err(Error::input("import requires --stdin or --file"));
            }
            manage::import(
                core,
                drafts(args)?,
                Policy::parse(args.get("conflict").unwrap_or("skip"))?,
                args.has("dry-run"),
                args.has("jsonl"),
                args.get("group"),
                args.get("confirm"),
            )
            .await
        }
        ["connection", "test"] => tests(core, args).await,
        ["connection", "export"] => export(core, args, false).await,
        ["backup", "create"] => export(core, args, true).await,
        ["backup", "restore"] => package_import(core, args, true).await,
        ["folder", "list"] => Ok(json!(core.store(Store::folders)?)),
        ["folder", "tree"] => manage::folder_tree(
            &core.store(Store::folders)?,
            &core.store(Store::connections)?,
            None,
            0,
        ),
        ["folder", "create"] => {
            let name = args.need("name")?.trim();
            if name.is_empty() {
                return Err(Error::input("name is empty"));
            }
            let parent = args.get("parent");
            manage::check_folder(core, parent)?;
            if core
                .store(Store::folders)?
                .iter()
                .any(|f| f.parent.as_deref() == parent && f.name.trim().eq_ignore_ascii_case(name))
            {
                return Err(Error::conflict());
            }
            let f = Folder {
                id: uuid::Uuid::new_v4().to_string(),
                name: name.into(),
                parent: parent.map(str::to_owned),
                tint: None,
                mark: None,
                collapsed: false,
            };
            core.store(|s| s.save_folder(&f))?;
            Ok(json!(f))
        }
        ["folder", "rename"] => {
            let mut f = manage::folder(core, args.need("id")?)?;
            let name = args.need("name")?.trim();
            if name.is_empty() {
                return Err(Error::input("name is empty"));
            }
            if core.store(Store::folders)?.iter().any(|o| {
                o.id != f.id && o.parent == f.parent && o.name.trim().eq_ignore_ascii_case(name)
            }) {
                return Err(Error::conflict());
            }
            f.name = name.into();
            core.store(|s| s.save_folder(&f))?;
            Ok(json!(f))
        }
        ["folder", "delete"] => {
            confirmed(args)?;
            let id = args.need("id")?;
            manage::folder(core, id)?;
            if core
                .store(Store::folders)?
                .iter()
                .any(|f| f.parent.as_deref() == Some(id))
                || core
                    .store(Store::connections)?
                    .iter()
                    .any(|c| c.folder.as_deref() == Some(id))
            {
                return Err(Error::new(
                    4,
                    "FOLDER_NOT_EMPTY",
                    "cannot delete a nonempty folder",
                ));
            }
            core.store(|s| s.delete_folder(id))?;
            Ok(json!({"id":id,"deleted":true}))
        }
        ["workspace", "list"] => Ok(json!(
            core.store(Store::workspaces)?
                .list
                .iter()
                .map(workspace_summary)
                .collect::<Vec<_>>()
        )),
        ["workspace", "create" | "rename"] => {
            let all = core.store(Store::workspaces)?;
            let name = args.need("name")?.trim();
            if name.is_empty() {
                return Err(Error::input("name is empty"));
            }
            let mut w = if cmd[1] == "rename" {
                all.list
                    .iter()
                    .find(|w| Some(w.id.as_str()) == args.get("id"))
                    .cloned()
                    .ok_or_else(Error::missing)?
            } else {
                Workspace {
                    id: uuid::Uuid::new_v4().to_string(),
                    name: String::new(),
                    folders: vec![],
                    connections: vec![],
                    session: nd_store::WorkspaceSession::default(),
                    vars: std::collections::BTreeMap::new(),
                }
            };
            if all
                .list
                .iter()
                .any(|o| o.id != w.id && o.name.trim().eq_ignore_ascii_case(name))
            {
                return Err(Error::conflict());
            }
            w.name = name.into();
            if cmd[1] == "create" {
                if let Some(id) = args.get("id") {
                    manage::exact(core, id)?;
                    w.connections.push(id.into());
                }
                if let Some(id) = args.get("folder") {
                    manage::folder(core, id)?;
                    w.folders.push(id.into());
                }
            }
            core.store(|s| s.save_workspace(&w))?;
            Ok(workspace_summary(&w))
        }
        _ => Err(Error::input("unknown command")),
    }
}
