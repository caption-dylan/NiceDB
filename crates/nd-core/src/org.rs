use std::path::{Path, PathBuf};

use nd_store::{
    ExportSelection, ImportChoice, ImportOutcome, ImportPreview, PACKAGE_VERSION, PLAIN_FORMAT,
    Package, PackedSecret,
};
use serde::{Deserialize, Serialize};
use zeroize::{Zeroize, Zeroizing};

use crate::session::{secret_key, secret_names};
use crate::{Core, CoreError, Result};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, specta::Type)]
#[serde(rename_all = "snake_case")]
pub enum PackageFault {
    NeedsPassphrase,
    WrongPassphrase,
    Malformed,
    Unsupported,
    WrongExtension,
}

impl From<nd_pack::Error> for CoreError {
    fn from(e: nd_pack::Error) -> Self {
        Self::Package(match e {
            nd_pack::Error::Decrypt => PackageFault::WrongPassphrase,
            nd_pack::Error::EmptyPassphrase => PackageFault::NeedsPassphrase,
            nd_pack::Error::Unsupported | nd_pack::Error::Cost => PackageFault::Unsupported,
            nd_pack::Error::Malformed | nd_pack::Error::Random => PackageFault::Malformed,
        })
    }
}

#[derive(Deserialize, specta::Type)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ExportFormat {
    Sealed { passphrase: String },
    Plain,
}

impl Drop for ExportFormat {
    fn drop(&mut self) {
        if let Self::Sealed { passphrase } = self {
            passphrase.zeroize();
        }
    }
}

fn extension_is(path: &Path, ext: &str) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case(ext))
}

fn io(e: impl std::fmt::Display) -> CoreError {
    CoreError::Io(e.to_string())
}

async fn blocking<T: Send + 'static>(f: impl FnOnce() -> Result<T> + Send + 'static) -> Result<T> {
    tokio::task::spawn_blocking(f).await.map_err(io)?
}

pub fn decode_package(bytes: &[u8], passphrase: Option<&str>) -> Result<(Package, bool)> {
    let (package, sealed) = if nd_pack::is_sealed(bytes) {
        let passphrase = passphrase
            .filter(|p| !p.is_empty())
            .ok_or(CoreError::Package(PackageFault::NeedsPassphrase))?;
        let plain = nd_pack::open(bytes, passphrase)?;
        let package: Package = serde_json::from_slice(&plain)
            .map_err(|_| CoreError::Package(PackageFault::Malformed))?;
        (package, true)
    } else {
        let package: Package = serde_json::from_slice(bytes)
            .map_err(|_| CoreError::Package(PackageFault::Malformed))?;
        if package.format.as_deref() != Some(PLAIN_FORMAT) {
            return Err(CoreError::Package(PackageFault::Malformed));
        }
        (package, false)
    };
    if package.version > PACKAGE_VERSION {
        return Err(CoreError::Package(PackageFault::Unsupported));
    }
    Ok((package, sealed))
}

impl Core {
    async fn read_package(
        &self,
        path: PathBuf,
        passphrase: Option<String>,
    ) -> Result<(Package, bool)> {
        let passphrase = passphrase.map(Zeroizing::new);
        blocking(move || {
            let bytes = std::fs::read(&path).map_err(io)?;
            decode_package(&bytes, passphrase.as_deref().map(String::as_str))
        })
        .await
    }

    pub async fn export_package(
        &self,
        path: PathBuf,
        selection: ExportSelection,
        format: ExportFormat,
    ) -> Result<()> {
        let sealed = matches!(format, ExportFormat::Sealed { .. });
        if !extension_is(&path, if sealed { "nicedb" } else { "json" }) {
            return Err(CoreError::Package(PackageFault::WrongExtension));
        }
        let selection = if sealed {
            selection
        } else {
            ExportSelection {
                folders: selection.folders,
                connections: selection.connections,
                ..ExportSelection::default()
            }
        };
        let mut package = self.store(|s| s.snapshot(&selection))?;
        if sealed && selection.secrets {
            let store = self.secrets.clone();
            let ids: Vec<String> = package.connections.iter().map(|c| c.id.clone()).collect();
            package.secrets = blocking(move || {
                let mut out = Vec::new();
                for id in ids {
                    let mut packed = PackedSecret {
                        connection_id: id.clone(),
                        password: None,
                        ssh: None,
                        extra: std::collections::BTreeMap::new(),
                    };
                    for name in secret_names() {
                        if let Some(value) = store.get(&secret_key(&id, &name))? {
                            match name.as_str() {
                                "password" => packed.password = Some(value),
                                "ssh" => packed.ssh = Some(value),
                                _ => {
                                    packed.extra.insert(name, value);
                                }
                            }
                        }
                    }
                    out.push(packed);
                }
                Ok(out)
            })
            .await?;
        }
        let passphrase = match &format {
            ExportFormat::Sealed { passphrase } => Some(Zeroizing::new(passphrase.clone())),
            ExportFormat::Plain => None,
        };
        blocking(move || {
            let bytes = if let Some(p) = passphrase {
                let json = Zeroizing::new(serde_json::to_vec(&package).map_err(io)?);
                nd_pack::seal(&json, &p)?
            } else {
                package.format = Some(PLAIN_FORMAT.into());
                serde_json::to_vec_pretty(&package).map_err(io)?
            };
            std::fs::write(&path, bytes).map_err(io)
        })
        .await
    }

    pub async fn import_preview(
        &self,
        path: PathBuf,
        passphrase: Option<String>,
    ) -> Result<ImportPreview> {
        let (package, sealed) = self.read_package(path, passphrase).await?;
        let mut preview = self.store(|s| s.preview_import(&package))?;
        preview.sealed = sealed;
        Ok(preview)
    }

    pub async fn import_apply(
        &self,
        path: PathBuf,
        passphrase: Option<String>,
        choices: Vec<ImportChoice>,
    ) -> Result<ImportOutcome> {
        let (package, _) = self.read_package(path, passphrase).await?;
        self.apply_package(package, choices).await
    }

    /// Applies an already decoded immutable package, avoiding file changes between preview and apply.
    pub async fn apply_package(
        &self,
        package: Package,
        choices: Vec<ImportChoice>,
    ) -> Result<ImportOutcome> {
        let db = self.store.clone();
        let secrets = self.secrets.clone();
        blocking(move || {
            let db = db.lock().map_err(|_| CoreError::Poisoned)?;
            let mut undo = Vec::new();
            let mut credential_error = None;
            let result = db.apply_import_with(&package, &choices, |applied| {
                let mut writes = Vec::new();
                for packed in &package.secrets {
                    if let Some(id) = applied.connections.get(&packed.connection_id) {
                        for (name, value) in [
                            ("password", packed.password.as_ref()),
                            ("ssh", packed.ssh.as_ref()),
                        ] {
                            if let Some(v) = value {
                                writes.push((secret_key(id, name), Some(v.clone())));
                            }
                        }
                        for (name, value) in &packed.extra {
                            if secret_names().contains(name) {
                                writes.push((secret_key(id, name), Some(value.clone())));
                            }
                        }
                    }
                }
                if let Err(e) =
                    crate::management::write_secrets(secrets.as_ref(), &writes, &mut undo)
                {
                    credential_error = Some(e);
                    return Err(nd_store::Error::Missing("credential write failed".into()));
                }
                Ok(())
            });
            match result {
                Ok(applied) => Ok(applied.outcome),
                Err(e) => {
                    crate::management::compensate(secrets.as_ref(), &undo)?;
                    Err(credential_error.unwrap_or_else(|| e.into()))
                }
            }
        })
        .await
    }
}
