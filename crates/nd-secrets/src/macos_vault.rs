//! macOS credential vault. Only the master key lives in a new Keychain item.
//! Legacy credentials are migrated lazily and kept until explicit deletion.
use std::collections::BTreeMap;
use std::fs::{File, OpenOptions};
use std::io::Write;
use std::os::unix::fs::OpenOptionsExt as _;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use ring::aead::{AES_256_GCM, Aad, LessSafeKey, Nonce, UnboundKey};
use ring::rand::{SecureRandom as _, SystemRandom};
use zeroize::{Zeroize as _, Zeroizing};

use crate::{Result, SecretStore, other};

const MASTER_SERVICE: &str = "app.nicedb.desktop.vault";
const MASTER_ACCOUNT: &str = "master-key-v1";
const HEADER: &[u8] = b"NiceDB-Vault\x01";
const NONCE_LEN: usize = 12;
const KEY_LEN: usize = 32;

struct NativeStore(&'static str);

impl NativeStore {
    fn entry(&self, key: &str) -> Result<keyring::Entry> {
        keyring::Entry::new(self.0, key).map_err(other)
    }
}

impl SecretStore for NativeStore {
    fn get(&self, key: &str) -> Result<Option<String>> {
        match self.entry(key)?.get_password() {
            Ok(value) => Ok(Some(value)),
            Err(keyring::Error::NoEntry) => Ok(None),
            Err(e) => Err(other(e)),
        }
    }

    fn set(&self, key: &str, value: &str) -> Result<()> {
        self.entry(key)?.set_password(value).map_err(other)
    }

    fn delete(&self, key: &str) -> Result<()> {
        match self.entry(key)?.delete_credential() {
            Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
            Err(e) => Err(other(e)),
        }
    }
}

// None is an authenticated tombstone, not permission to read the legacy item.
#[derive(Default)]
struct Records(BTreeMap<String, Option<String>>);

impl Drop for Records {
    fn drop(&mut self) {
        for value in self.0.values_mut().flatten() {
            value.zeroize();
        }
    }
}

impl Records {
    fn insert(&mut self, key: &str, value: Option<String>) {
        if let Some(Some(mut old)) = self.0.insert(key.to_owned(), value) {
            old.zeroize();
        }
    }
}

fn cipher(master: &[u8; KEY_LEN]) -> Result<LessSafeKey> {
    UnboundKey::new(&AES_256_GCM, master)
        .map(LessSafeKey::new)
        .map_err(|_| other("invalid vault encryption key"))
}

fn random<const N: usize>() -> Result<[u8; N]> {
    let mut bytes = [0; N];
    SystemRandom::new()
        .fill(&mut bytes)
        .map_err(|_| other("system randomness unavailable"))?;
    Ok(bytes)
}

fn seal(records: &Records, master: &[u8; KEY_LEN]) -> Result<Vec<u8>> {
    let nonce = random::<NONCE_LEN>()?;
    let mut body = Zeroizing::new(serde_json::to_vec(&records.0).map_err(other)?);
    cipher(master)?
        .seal_in_place_append_tag(
            Nonce::assume_unique_for_key(nonce),
            Aad::from(HEADER),
            &mut *body,
        )
        .map_err(|_| other("vault encryption failed"))?;
    let mut output = Vec::with_capacity(HEADER.len() + nonce.len() + body.len());
    output.extend_from_slice(HEADER);
    output.extend_from_slice(&nonce);
    output.extend_from_slice(&body);
    Ok(output)
}

fn open(bytes: &[u8], master: &[u8; KEY_LEN]) -> Result<Records> {
    let bytes = bytes
        .strip_prefix(HEADER)
        .ok_or_else(|| other("unsupported or damaged credential vault format"))?;
    let (nonce, body) = bytes
        .split_at_checked(NONCE_LEN)
        .ok_or_else(|| other("damaged credential vault"))?;
    let nonce: [u8; NONCE_LEN] = nonce.try_into().map_err(other)?;
    let mut body = Zeroizing::new(body.to_vec());
    let plain = cipher(master)?
        .open_in_place(
            Nonce::assume_unique_for_key(nonce),
            Aad::from(HEADER),
            &mut body,
        )
        .map_err(|_| other("credential vault authentication failed; original data preserved"))?;
    // Do not expose deserialization errors containing decrypted data.
    serde_json::from_slice(plain)
        .map(Records)
        .map_err(|_| other("invalid decrypted credential vault"))
}

fn save(path: &Path, records: &Records, master: &[u8; KEY_LEN]) -> Result<()> {
    let sealed = seal(records, master)?;
    let parent = path.parent().ok_or_else(|| other("invalid vault path"))?;
    // NamedTempFile creates a private 0600 file in the destination directory.
    let mut tmp = tempfile::NamedTempFile::new_in(parent).map_err(other)?;
    tmp.write_all(&sealed).map_err(other)?;
    tmp.as_file().sync_all().map_err(other)?;
    tmp.persist(path).map_err(|e| other(e.error))?;
    Ok(())
}

pub(crate) struct MacVault {
    path: PathBuf,
    lock_path: PathBuf,
    cached: Mutex<Option<Zeroizing<[u8; KEY_LEN]>>>,
    legacy: Box<dyn SecretStore>,
    master: Box<dyn SecretStore>,
}

impl MacVault {
    pub(crate) fn new(dir: &Path) -> Self {
        Self::with_stores(
            dir,
            Box::new(NativeStore(crate::SERVICE)),
            Box::new(NativeStore(MASTER_SERVICE)),
        )
    }

    fn with_stores(dir: &Path, legacy: Box<dyn SecretStore>, master: Box<dyn SecretStore>) -> Self {
        Self {
            path: dir.join("secrets.macos.v1.enc"),
            lock_path: dir.join("secrets.macos.v1.lock"),
            cached: Mutex::new(None),
            legacy,
            master,
        }
    }

    fn lock(&self) -> Result<File> {
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .mode(0o600)
            .open(&self.lock_path)
            .map_err(other)?;
        file.lock().map_err(other)?;
        Ok(file)
    }

    // Both the in-process mutex and the file lock must be held. If either the
    // vault or master is missing while the other exists, fail closed.
    fn load(&self, cached: &mut Option<Zeroizing<[u8; KEY_LEN]>>) -> Result<Records> {
        let bytes = match std::fs::read(&self.path) {
            Ok(bytes) => Some(bytes),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
            Err(e) => return Err(other(e)),
        };
        if let Some(master) = cached.as_ref() {
            let bytes =
                bytes.ok_or_else(|| other("credential vault missing; restore its backup"))?;
            return open(&bytes, master);
        }
        let stored = self.master.get(MASTER_ACCOUNT)?.map(Zeroizing::new);
        match (bytes, stored) {
            (Some(bytes), Some(stored)) => {
                let mut master = Zeroizing::new([0; KEY_LEN]);
                hex::decode_to_slice(stored.as_bytes(), &mut *master)
                    .map_err(|_| other("invalid Keychain vault master key"))?;
                let records = open(&bytes, &master)?;
                *cached = Some(master);
                Ok(records)
            }
            (None, None) => {
                let mut master = Zeroizing::new([0; KEY_LEN]);
                SystemRandom::new()
                    .fill(&mut *master)
                    .map_err(|_| other("system randomness unavailable"))?;
                let encoded = Zeroizing::new(hex::encode(&master[..]));
                self.master.set(MASTER_ACCOUNT, &encoded)?;
                let records = Records::default();
                // A failed initial write leaves the master intact; never
                // silently recreate an existing vault or replace its key.
                save(&self.path, &records, &master)?;
                *cached = Some(master);
                Ok(records)
            }
            (Some(_), None) => Err(other("vault master key missing; restore Keychain entry")),
            (None, Some(_)) => Err(other("credential vault missing; restore its backup")),
        }
    }

    fn access<T>(
        &self,
        operation: impl FnOnce(&mut Records, &[u8; KEY_LEN]) -> Result<T>,
    ) -> Result<T> {
        let mut cached = self
            .cached
            .lock()
            .map_err(|_| other("vault mutex poisoned"))?;
        let _lock = self.lock()?;
        let mut records = self.load(&mut cached)?;
        let master = cached
            .as_ref()
            .ok_or_else(|| other("vault master unavailable"))?;
        operation(&mut records, master)
    }

    pub(crate) fn get(&self, key: &str) -> Result<Option<String>> {
        self.access(|records, master| {
            if let Some(value) = records.0.get(key) {
                return Ok(value.clone());
            }
            let Some(value) = self.legacy.get(key)? else {
                return Ok(None);
            };
            let value = Zeroizing::new(value);
            records.insert(key, Some((*value).clone()));
            save(&self.path, records, master)?;
            // Migration never deletes or changes the original Keychain item.
            Ok(Some((*value).clone()))
        })
    }

    pub(crate) fn set(&self, key: &str, value: &str) -> Result<()> {
        self.access(|records, master| {
            records.insert(key, Some(value.to_owned()));
            save(&self.path, records, master)
        })
    }

    pub(crate) fn delete(&self, key: &str) -> Result<()> {
        self.access(|records, master| {
            // Explicit user deletion is different from migration. Persist a
            // tombstone first; if legacy deletion fails, report the error
            // without letting a later get resurrect the old secret.
            records.insert(key, None);
            save(&self.path, records, master)?;
            self.legacy.delete(key)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Memory;

    fn fixture() -> Result<(tempfile::TempDir, MacVault)> {
        let dir = tempfile::tempdir().map_err(other)?;
        let legacy = Memory::default();
        legacy.set("db", "old-secret")?;
        let vault =
            MacVault::with_stores(dir.path(), Box::new(legacy), Box::new(Memory::default()));
        Ok((dir, vault))
    }

    #[test]
    fn migration_preserves_legacy_and_reopens() -> Result<()> {
        let (_dir, vault) = fixture()?;
        assert_eq!(vault.get("db")?.as_deref(), Some("old-secret"));
        assert_eq!(vault.legacy.get("db")?.as_deref(), Some("old-secret"));
        vault.set("db", "new-secret")?;
        *vault.cached.lock().map_err(|_| other("poisoned"))? = None;
        assert_eq!(vault.get("db")?.as_deref(), Some("new-secret"));
        vault.delete("db")?;
        assert_eq!(vault.get("db")?, None);
        assert_eq!(vault.legacy.get("db")?, None);
        vault.legacy.set("db", "stale")?;
        assert_eq!(vault.get("db")?, None);
        Ok(())
    }

    #[test]
    fn authenticated_encryption_and_random_nonce() -> Result<()> {
        let (_dir, vault) = fixture()?;
        vault.set("db", "new-secret")?;
        let first = std::fs::read(&vault.path).map_err(other)?;
        vault.set("db", "new-secret")?;
        let second = std::fs::read(&vault.path).map_err(other)?;
        assert_ne!(first, second);
        assert!(
            !second
                .windows(b"new-secret".len())
                .any(|w| w == b"new-secret")
        );
        let mut damaged = second;
        if let Some(last) = damaged.last_mut() {
            *last ^= 1;
        }
        std::fs::write(&vault.path, &damaged).map_err(other)?;
        assert!(vault.get("db").is_err());
        assert!(vault.set("db", "replacement").is_err());
        assert_eq!(std::fs::read(&vault.path).map_err(other)?, damaged);
        Ok(())
    }

    struct Denied;

    impl SecretStore for Denied {
        fn get(&self, _: &str) -> Result<Option<String>> {
            Err(other("authorization denied"))
        }

        fn set(&self, _: &str, _: &str) -> Result<()> {
            Err(other("authorization denied"))
        }

        fn delete(&self, _: &str) -> Result<()> {
            Err(other("authorization denied"))
        }
    }

    #[test]
    fn denied_legacy_access_never_becomes_missing_or_plaintext() -> Result<()> {
        let dir = tempfile::tempdir().map_err(other)?;
        let vault =
            MacVault::with_stores(dir.path(), Box::new(Denied), Box::new(Memory::default()));
        assert!(vault.get("db").is_err());
        vault.set("db", "new-secret")?;
        assert_eq!(vault.get("db")?.as_deref(), Some("new-secret"));
        // A failed legacy delete still leaves a durable tombstone.
        assert!(vault.delete("db").is_err());
        assert_eq!(vault.get("db")?, None);
        Ok(())
    }

    #[test]
    fn missing_master_or_vault_does_not_reset() -> Result<()> {
        let (_dir, vault) = fixture()?;
        vault.set("db", "new-secret")?;
        *vault.cached.lock().map_err(|_| other("poisoned"))? = None;
        vault.master.delete(MASTER_ACCOUNT)?;
        assert!(vault.get("db").is_err());
        assert!(vault.master.get(MASTER_ACCOUNT)?.is_none());
        assert!(vault.path.exists());

        let (_dir, vault) = fixture()?;
        vault.set("db", "new-secret")?;
        std::fs::remove_file(&vault.path).map_err(other)?;
        assert!(vault.get("db").is_err());
        *vault.cached.lock().map_err(|_| other("poisoned"))? = None;
        assert!(vault.get("db").is_err());
        assert!(!vault.path.exists());
        Ok(())
    }
}
