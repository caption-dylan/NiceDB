mod data;
mod error;
mod explain;
mod guard;
mod impact;
mod keys;
mod management;
mod native;
mod offsets;
mod org;
mod params;
mod plan_history;
mod run;
mod session;
mod tools;
mod tx;
mod upkeep;

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use nd_net::KnownHosts;
use nd_secrets::SecretStore;
use nd_store::Store;

pub use data::{ApplyOutcome, ChangePreview, IdentityColumn, KeyMatch, Page, SummarySource};
pub use error::CoreError;
pub use explain::{EstimateReason, Execution, ExplainMode, ExplainRequest, PlanReport};
pub use guard::{UNLOCK_FOR, WriteAccess, statement_timeout};
pub use impact::{Referencing, Removing};
pub use nd_gen::{Check as GenCheck, ColumnGen, Gen, Shape as GenShape};
pub use nd_store::{ConfirmMode, UnlockMode};
pub use org::{ExportFormat, PackageFault, decode_package};
pub use params::{ParamSlot, ParamSpot, ParamsFound};
pub use plan_history::fingerprint;
pub use run::{MAX_ROWS, RiskFound, RunConfirm, RunEvent, RunRequest, RunScope};
pub use session::{InitFailure, LAZY_FROM, MAX_JUMPS, Secrets, SessionInfo, VarPreview};
pub use tools::*;
pub use tx::{CommitMode, PreviewKind, RowPreview, TxState};
pub use upkeep::SessionEvent;

pub type Result<T> = std::result::Result<T, CoreError>;

pub struct Core {
    store: Arc<Mutex<Store>>,
    management: tokio::sync::Mutex<()>,
    external_revision: std::sync::atomic::AtomicU64,
    secrets: Arc<dyn SecretStore>,
    known_hosts: Arc<KnownHosts>,
    sessions: Mutex<HashMap<String, Arc<session::Session>>>,
    runs: Mutex<HashMap<String, run::RunHandle>>,
    jobs: Mutex<HashMap<String, Arc<tools::Job>>>,
    kept_rows: Mutex<HashMap<String, Arc<tools::KeptRows>>>,
    tool_dirs: Mutex<HashMap<tools::ToolFamily, std::path::PathBuf>>,
    trashed: Mutex<HashMap<String, Option<String>>>,
    dormant: Mutex<HashMap<String, upkeep::Dormant>>,
    reconnecting: tokio::sync::Mutex<()>,
    pending_reason: Mutex<Option<String>>,
}

impl Core {
    pub fn new(store: Store, secrets: Arc<dyn SecretStore>, known_hosts: KnownHosts) -> Self {
        if let Ok(p) = store.preferences() {
            nd_secrets::allow_file_fallback(p.safety.windows_file_secrets);
        }
        Self {
            store: Arc::new(Mutex::new(store)),
            management: tokio::sync::Mutex::new(()),
            external_revision: std::sync::atomic::AtomicU64::new(0),
            secrets,
            known_hosts: Arc::new(known_hosts),
            sessions: Mutex::default(),
            runs: Mutex::default(),
            jobs: Mutex::default(),
            kept_rows: Mutex::default(),
            tool_dirs: Mutex::default(),
            trashed: Mutex::default(),
            dormant: Mutex::default(),
            reconnecting: tokio::sync::Mutex::new(()),
            pending_reason: Mutex::default(),
        }
    }

    /// Serialize complete management operations, including read/merge/Keychain/commit.
    pub async fn management_gate(&self) -> tokio::sync::MutexGuard<'_, ()> {
        self.management.lock().await
    }

    pub fn connection_in_use(&self, id: &str) -> Result<bool> {
        let sessions = Self::lock(&self.sessions)?;
        let dormant = Self::lock(&self.dormant)?;
        Ok(sessions.values().any(|s| s.connection_id == id)
            || dormant.values().any(|s| s.connection_id == id))
    }

    pub fn external_revision(&self) -> u64 {
        self.external_revision
            .load(std::sync::atomic::Ordering::Acquire)
    }

    pub fn mark_external_change(&self) -> u64 {
        if let Ok(live) = self.store(nd_store::Store::connections)
            && let Ok(mut trashed) = self.trashed.lock()
        {
            trashed.retain(|id, _| !live.iter().any(|p| &p.id == id));
        }
        self.external_revision
            .fetch_add(1, std::sync::atomic::Ordering::AcqRel)
            + 1
    }

    pub fn check_external_revision(&self, expected: u64) -> Result<()> {
        if expected == self.external_revision() {
            Ok(())
        } else {
            Err(CoreError::ConfigurationChanged)
        }
    }

    pub fn store<T>(&self, f: impl FnOnce(&Store) -> nd_store::Result<T>) -> Result<T> {
        let guard = self.store.lock().map_err(|_| CoreError::Poisoned)?;
        Ok(f(&guard)?)
    }

    pub fn trust_host_key(&self, host: &str, port: u16, key: &str) -> Result<()> {
        Ok(self.known_hosts.trust(host, port, key)?)
    }

    fn lock<T>(m: &Mutex<T>) -> Result<std::sync::MutexGuard<'_, T>> {
        m.lock().map_err(|_| CoreError::Poisoned)
    }
}
