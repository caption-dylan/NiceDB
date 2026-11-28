//! Shared credential/config writes. No credential values leave this module.
use crate::session::{secret_key, secret_names};
use crate::{Core, CoreError, Result, Secrets};
use nd_secrets::SecretStore;
use nd_store::ConnectionProfile;
use std::sync::Arc;
use zeroize::Zeroizing;

type Undo = Vec<(String, Option<Zeroizing<String>>)>;

pub(crate) fn compensate(store: &dyn SecretStore, undo: &Undo) -> Result<()> {
    let mut failed = false;
    for (key, value) in undo.iter().rev() {
        let result = match value {
            Some(v) => store.set(key, v),
            None => store.delete(key),
        };
        failed |= result.is_err();
    }
    if failed {
        Err(CoreError::Compensation)
    } else {
        Ok(())
    }
}

pub(crate) fn write_secrets(
    store: &dyn SecretStore,
    writes: &[(String, Option<String>)],
    undo: &mut Undo,
) -> Result<()> {
    // Read every old value before the first change.
    let mut snapshot = Vec::new();
    for (key, _) in writes {
        snapshot.push((key.clone(), store.get(key)?.map(Zeroizing::new)));
    }
    undo.extend(snapshot);
    for (key, value) in writes {
        match value {
            Some(v) if !v.is_empty() => store.set(key, v)?,
            _ => store.delete(key)?,
        }
    }
    Ok(())
}

impl Core {
    pub(crate) async fn save_consistent(
        &self,
        profile: &ConnectionProfile,
        secrets: Secrets,
    ) -> Result<()> {
        let profile = profile.clone();
        let store = Arc::clone(&self.store);
        let keychain = Arc::clone(&self.secrets);
        tokio::task::spawn_blocking(move || {
            let db = store.lock().map_err(|_| CoreError::Poisoned)?;
            let mut writes = Vec::new();
            for (what, value) in [
                ("password", secrets.password),
                ("ssh", secrets.ssh),
                ("proxy", secrets.proxy),
                ("tls-key", secrets.tls_key),
            ] {
                if let Some(v) = value {
                    writes.push((secret_key(&profile.id, what), Some(v)));
                }
            }
            for (i, value) in secrets.jumps.into_iter().take(crate::MAX_JUMPS).enumerate() {
                if let Some(v) = value {
                    writes.push((secret_key(&profile.id, &format!("ssh-jump-{i}")), Some(v)));
                }
            }
            let mut undo = Vec::new();
            let result = write_secrets(keychain.as_ref(), &writes, &mut undo)
                .and_then(|()| db.save_connection(&profile).map_err(Into::into));
            if result.is_err() {
                compensate(keychain.as_ref(), &undo)?;
            }
            result
        })
        .await
        .map_err(|_| CoreError::Poisoned)?
    }

    pub(crate) async fn delete_consistent(&self, id: &str) -> Result<()> {
        let id = id.to_owned();
        let store = Arc::clone(&self.store);
        let keychain = Arc::clone(&self.secrets);
        tokio::task::spawn_blocking(move || {
            let db = store.lock().map_err(|_| CoreError::Poisoned)?;
            let writes: Vec<_> = secret_names()
                .iter()
                .map(|n| (secret_key(&id, n), None))
                .collect();
            let mut undo = Vec::new();
            let result = write_secrets(keychain.as_ref(), &writes, &mut undo)
                .and_then(|()| db.delete_connection(&id).map(|_| ()).map_err(Into::into));
            if result.is_err() {
                compensate(keychain.as_ref(), &undo)?;
            }
            result
        })
        .await
        .map_err(|_| CoreError::Poisoned)?
    }

    /// Copy all credential slots using the same keys as GUI sessions. Never expose them.
    pub async fn copy_connection(&self, source: &str, profile: &ConnectionProfile) -> Result<()> {
        if self.store(|s| s.connection_exists(&profile.id))? {
            return Err(CoreError::Busy);
        }
        let keychain = Arc::clone(&self.secrets);
        let source = source.to_owned();
        let secrets = tokio::task::spawn_blocking(move || -> Result<Secrets> {
            Ok(Secrets {
                password: keychain.get(&secret_key(&source, "password"))?,
                ssh: keychain.get(&secret_key(&source, "ssh"))?,
                proxy: keychain.get(&secret_key(&source, "proxy"))?,
                tls_key: keychain.get(&secret_key(&source, "tls-key"))?,
                jumps: (0..crate::MAX_JUMPS)
                    .map(|i| keychain.get(&secret_key(&source, &format!("ssh-jump-{i}"))))
                    .collect::<nd_secrets::Result<_>>()?,
            })
        })
        .await
        .map_err(|_| CoreError::Poisoned)??;
        self.save_connection(profile, secrets).await
    }
}
