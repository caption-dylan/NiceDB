use crate::protocol::{Error, Result};
use std::collections::{BTreeMap, BTreeSet};

pub const HELP: &str = "nicedb-cli — NiceDB connection management\n\nCommands:\n  connection list|get|add|update|delete|copy|move|parse|import|export|test\n  folder list|tree|create|rename|delete\n  workspace list|create|rename\n  driver list\n  config path\n  backup create|restore\n  doctor\n  help | version\n\nOptions:\n  --json, --jsonl                   Protocol v1 output (JSONL for batch work)\n  --id UUID                        Exact connection/folder/workspace ID\n  --stdin | --file PATH            Local structured/text input\n  --driver TYPE --name NAME --host HOST --port PORT --database DB --user USER\n  --environment local|development|staging|production\n  --folder UUID | --group NAME      Existing folder ID or create named root group\n  --parent UUID                    Parent folder for folder create\n  --password-prompt | --password-stdin  Secure password input; never argv\n  --passphrase-prompt | --passphrase-stdin  Encrypted package passphrase\n  --conflict skip|error|update|rename  Import policy (default skip)\n  --dry-run                        Validate and preview without writes\n  --yes                            Explicit delete/restore confirmation\n  --confirm NAME                   Confirm production environment downgrade\n  --all --concurrency N --timeout SECONDS  Batch tests (default 4 / 15)\n  connection test --driver TYPE --host HOST [--port PORT] [--database DB] [--user USER] [--tls verify|disable|insecure] [--password-stdin | --password-prompt]\n  connection test --stdin | --file PATH   Test one unsaved connection without saving credentials\n  --out PATH                       Encrypted .nicedb export/backup destination\n\nAll commands accept --json. JSONL emits started, progress and completed.\nInput details and limitations: docs/nicedb-cli.md\n";

#[derive(Default, serde::Serialize, serde::Deserialize)]
pub struct Args {
    pub command: Vec<String>,
    pub input: Option<Vec<u8>>,
    pub cwd: Option<std::path::PathBuf>,
    pub password: Option<String>,
    pub passphrase: Option<String>,
    pub options: BTreeMap<String, String>,
    pub flags: BTreeSet<String>,
}
const FLAGS: &[&str] = &[
    "json",
    "jsonl",
    "stdin",
    "dry-run",
    "yes",
    "all",
    "password-prompt",
    "password-stdin",
    "passphrase-prompt",
    "passphrase-stdin",
    "help",
    "version",
];
const VALUES: &[&str] = &[
    "id",
    "file",
    "driver",
    "name",
    "host",
    "port",
    "database",
    "user",
    "environment",
    "folder",
    "parent",
    "group",
    "conflict",
    "concurrency",
    "timeout",
    "tls",
    "out",
    "confirm",
];
impl Args {
    pub fn parse(args: impl IntoIterator<Item = String>) -> Result<Self> {
        let mut out = Self::default();
        let mut it = args.into_iter();
        while let Some(arg) = it.next() {
            if arg == "-h" {
                out.flags.insert("help".into());
                continue;
            }
            if arg == "-V" {
                out.flags.insert("version".into());
                continue;
            }
            if let Some(key) = arg.strip_prefix("--") {
                if FLAGS.contains(&key) {
                    if !out.flags.insert(key.into()) {
                        return Err(Error::input("option specified more than once"));
                    }
                } else if VALUES.contains(&key) {
                    let value = it
                        .next()
                        .filter(|v| !v.starts_with("--"))
                        .ok_or_else(|| Error::input("option needs a value"))?;
                    if out.options.insert(key.into(), value).is_some() {
                        return Err(Error::input("option specified more than once"));
                    }
                } else {
                    return Err(Error::input(
                        "unknown option; credentials must never be passed as arguments",
                    ));
                }
            } else {
                out.command.push(arg);
            }
        }
        if out.has("json") && out.has("jsonl") {
            return Err(Error::input("choose --json or --jsonl"));
        }
        if out.has("help") {
            out.command = vec!["help".into()];
        }
        if out.has("version") {
            out.command = vec!["version".into()];
        }
        if out.command.is_empty() {
            out.command.push("help".into());
        }
        Ok(out)
    }
    pub fn has(&self, k: &str) -> bool {
        self.flags.contains(k)
    }
    pub fn get(&self, k: &str) -> Option<&str> {
        self.options.get(k).map(String::as_str)
    }
    pub fn need(&self, k: &str) -> Result<&str> {
        self.get(k)
            .ok_or_else(|| Error::input("required option is missing; see help"))
    }
    pub fn validate(&self, values: &[&str], flags: &[&str]) -> Result<()> {
        if self.options.keys().any(|k| !values.contains(&k.as_str()))
            || self.flags.iter().any(|k| {
                !["json", "jsonl", "help", "version"].contains(&k.as_str())
                    && !flags.contains(&k.as_str())
            })
        {
            return Err(Error::input("option is not valid for this command"));
        }
        if self.has("stdin") && self.get("file").is_some() {
            return Err(Error::input("choose --stdin or --file"));
        }
        if self.has("password-prompt") && self.has("password-stdin") {
            return Err(Error::input("choose one password input"));
        }
        if self.has("passphrase-prompt") && self.has("passphrase-stdin") {
            return Err(Error::input("choose one passphrase input"));
        }
        if self.has("stdin") && (self.has("password-stdin") || self.has("passphrase-stdin")) {
            return Err(Error::input("STDIN can only supply one input stream"));
        }
        Ok(())
    }
}

impl Drop for Args {
    fn drop(&mut self) {
        use zeroize::Zeroize;
        self.input.zeroize();
        self.password.zeroize();
        self.passphrase.zeroize();
    }
}

impl std::fmt::Debug for Args {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Args")
            .field("command_words", &self.command.len())
            .field("option_count", &self.options.len())
            .field("input_supplied", &self.input.is_some())
            .field("password_supplied", &self.password.is_some())
            .field("passphrase_supplied", &self.passphrase.is_some())
            .finish_non_exhaustive()
    }
}
