//! Whitelisted contract bytecode verification for the event ingestion pipeline.
//!
//! Events emitted by malicious proxy contracts masquerading as a verified
//! instance could corrupt the telemetry index. Before an event is indexed,
//! its `contract_id` is checked against a whitelist of expected WASM
//! bytecode hashes fetched live from the ledger, so a proxy that reuses a
//! whitelisted address (or event shape) but not its bytecode is rejected.

use sha2::{Digest, Sha256};
use sqlx::SqlitePool;
use std::collections::HashMap;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use thiserror::Error;

/// The actor recorded on a whitelist audit event when a caller does not supply
/// one (e.g. startup seeding from `VERIFIED_CONTRACTS`).
pub const SYSTEM_ACTOR: &str = "system";

/// Action recorded when a contract is added to the whitelist.
pub const ACTION_WHITELIST_ADD: &str = "whitelist_add";
/// Action recorded when a contract is removed from the whitelist.
pub const ACTION_WHITELIST_REMOVE: &str = "whitelist_remove";

/// A structured audit event emitted for every whitelist mutation.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct WhitelistAuditEvent {
    /// Who performed the change (admin identity, or [`SYSTEM_ACTOR`]).
    pub actor: String,
    /// What happened: [`ACTION_WHITELIST_ADD`] or [`ACTION_WHITELIST_REMOVE`].
    pub action: String,
    /// The contract whose whitelist membership changed.
    pub contract_id: String,
    /// RFC 3339 UTC timestamp of the change.
    pub timestamp: String,
}

impl WhitelistAuditEvent {
    /// Build an event stamped with the current UTC time.
    pub fn new(actor: impl Into<String>, action: impl Into<String>, contract_id: impl Into<String>) -> Self {
        Self {
            actor: actor.into(),
            action: action.into(),
            contract_id: contract_id.into(),
            timestamp: chrono::Utc::now().to_rfc3339(),
        }
    }
}

/// Append-only sink for [`WhitelistAuditEvent`]s.
///
/// Events are serialized as one JSON object per line and appended to the
/// configured file. The file is opened in append mode on every write so the
/// sink never truncates or rewrites prior records.
#[derive(Debug, Clone)]
pub struct AuditLogSink {
    path: PathBuf,
    lock: Arc<Mutex<()>>,
}

impl AuditLogSink {
    /// Create a sink that appends JSON lines to `path`.
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self {
            path: path.into(),
            lock: Arc::new(Mutex::new(())),
        }
    }

    /// The file this sink appends to.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Append `event` as a single JSON line.
    pub fn append(&self, event: &WhitelistAuditEvent) -> Result<(), ContractRegistryError> {
        let line = serde_json::to_string(event)
            .map_err(|e| ContractRegistryError::Audit(e.to_string()))?;
        let _guard = self
            .lock
            .lock()
            .map_err(|_| ContractRegistryError::Audit("audit sink lock poisoned".to_string()))?;
        if let Some(parent) = self.path.parent() {
            if !parent.as_os_str().is_empty() {
                std::fs::create_dir_all(parent)
                    .map_err(|e| ContractRegistryError::Audit(e.to_string()))?;
            }
        }
        let mut file = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.path)
            .map_err(|e| ContractRegistryError::Audit(e.to_string()))?;
        writeln!(file, "{line}").map_err(|e| ContractRegistryError::Audit(e.to_string()))?;
        file.flush().map_err(|e| ContractRegistryError::Audit(e.to_string()))?;
        Ok(())
    }

    /// Read back every event currently stored in the sink (used by tests and
    /// compliance tooling).
    pub fn read_all(&self) -> Result<Vec<WhitelistAuditEvent>, ContractRegistryError> {
        let contents = match std::fs::read_to_string(&self.path) {
            Ok(c) => c,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(e) => return Err(ContractRegistryError::Audit(e.to_string())),
        };
        contents
            .lines()
            .filter(|l| !l.trim().is_empty())
            .map(|l| {
                serde_json::from_str(l).map_err(|e| ContractRegistryError::Audit(e.to_string()))
            })
            .collect()
    }
}

/// Emit a whitelist audit event to `tracing` and, when a sink is configured,
/// append it to the append-only audit log.
fn emit_audit_event(
    sink: Option<&AuditLogSink>,
    actor: &str,
    action: &str,
    contract_id: &str,
) -> Result<WhitelistAuditEvent, ContractRegistryError> {
    let event = WhitelistAuditEvent::new(actor, action, contract_id);
    tracing::info!(
        actor = %event.actor,
        action = %event.action,
        contract_id = %event.contract_id,
        timestamp = %event.timestamp,
        "contract whitelist changed"
    );
    if let Some(sink) = sink {
        sink.append(&event)?;
    }
    Ok(event)
}

/// A single whitelist entry: a known-good contract and the SHA-256 hash of
/// its deployed WASM bytecode (lowercase hex).
#[derive(Debug, Clone, serde::Deserialize)]
pub struct ContractRegisterEntry {
    pub contract_id: String,
    pub wasm_hash: String,
}

/// Whether a [`ContractRegister`] was explicitly configured.
///
/// This distinguishes "not configured" (the `VERIFIED_CONTRACTS` env var is
/// absent — permissive development mode) from "explicitly empty" (the env var
/// is present but empty — deny-all production mode). Without this distinction
/// an empty register would silently accept every contract.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RegisterMode {
    /// No whitelist was configured; verification is permissive (dev mode).
    Unconfigured,
    /// A whitelist was explicitly configured; only listed contracts pass.
    Configured,
}

/// Whitelist of `contract_id -> expected WASM bytecode hash` (lowercase hex).
#[derive(Debug, Clone)]
pub struct ContractRegister {
    entries: HashMap<String, String>,
    mode: RegisterMode,
    audit_sink: Option<AuditLogSink>,
}

impl Default for ContractRegister {
    fn default() -> Self {
        Self {
            entries: HashMap::new(),
            mode: RegisterMode::Unconfigured,
            audit_sink: None,
        }
    }
}

impl ContractRegister {
    pub fn new(entries: HashMap<String, String>) -> Self {
        Self {
            entries: entries
                .into_iter()
                .map(|(id, hash)| (id, hash.to_lowercase()))
                .collect(),
            mode: RegisterMode::Configured,
            audit_sink: None,
        }
    }

    /// Attach an append-only audit sink to this register. Every subsequent
    /// whitelist addition or removal is written to it.
    pub fn with_audit_sink(mut self, sink: AuditLogSink) -> Self {
        self.audit_sink = Some(sink);
        self
    }

    /// The configured audit sink, if any.
    pub fn audit_sink(&self) -> Option<&AuditLogSink> {
        self.audit_sink.as_ref()
    }

    /// The configuration mode of this register.
    pub fn mode(&self) -> RegisterMode {
        self.mode
    }

    /// Whether this register was explicitly configured (as opposed to being
    /// absent and therefore running in permissive development mode).
    pub fn is_configured(&self) -> bool {
        self.mode == RegisterMode::Configured
    }

    /// Register a single contract in the whitelist, rejecting a duplicate
    /// `contract_id` with a [`ContractRegistryError::Conflict`] instead of
    /// silently overwriting the prior entry.
    ///
    /// This is the in-memory analogue of `INSERT ... ON CONFLICT DO NOTHING
    /// RETURNING id`: registration is idempotent-safe for new ids and reports
    /// an explicit conflict when the same contract id is registered twice.
    pub fn register(
        &mut self,
        contract_id: impl Into<String>,
        wasm_hash: impl Into<String>,
    ) -> Result<(), ContractRegistryError> {
        self.register_as(SYSTEM_ACTOR, contract_id, wasm_hash)
    }

    /// Register a single contract in the whitelist on behalf of `actor`,
    /// emitting a structured audit event for the addition.
    pub fn register_as(
        &mut self,
        actor: impl Into<String>,
        contract_id: impl Into<String>,
        wasm_hash: impl Into<String>,
    ) -> Result<(), ContractRegistryError> {
        let contract_id = contract_id.into();

        if contract_id.trim().is_empty() {
            return Err(ContractRegistryError::InvalidContractId(contract_id));
        }

        if self.entries.contains_key(&contract_id) {
            return Err(ContractRegistryError::Conflict {
                contract_id: contract_id.clone(),
                existing_hash: self.entries.get(&contract_id).cloned().unwrap_or_default(),
            });
        }
        self.entries
            .insert(contract_id.clone(), wasm_hash.into().to_lowercase());
        emit_audit_event(
            self.audit_sink.as_ref(),
            &actor.into(),
            ACTION_WHITELIST_ADD,
            &contract_id,
        )?;
        Ok(())
    }

    /// Remove a contract from the whitelist on behalf of `actor`, emitting a
    /// structured audit event for the removal. Returns the removed hash, or
    /// `None` if the contract was not whitelisted.
    pub fn remove_as(
        &mut self,
        actor: impl Into<String>,
        contract_id: &str,
    ) -> Result<Option<String>, ContractRegistryError> {
        let removed = self.entries.remove(contract_id);
        if removed.is_some() {
            emit_audit_event(
                self.audit_sink.as_ref(),
                &actor.into(),
                ACTION_WHITELIST_REMOVE,
                contract_id,
            )?;
        }
        Ok(removed)
    }

    /// Remove a contract from the whitelist, attributing the change to
    /// [`SYSTEM_ACTOR`].
    pub fn remove(&mut self, contract_id: &str) -> Result<Option<String>, ContractRegistryError> {
        self.remove_as(SYSTEM_ACTOR, contract_id)
    }

    /// Parse a whitelist from a JSON array of `{"contract_id", "wasm_hash"}`
    /// entries, e.g. the `VERIFIED_CONTRACTS` environment variable.
    ///
    /// An explicitly empty value yields an empty **deny-all** register: every
    /// contract is rejected by [`verify_bytecode`]. Use
    /// [`ContractRegister::unconfigured`] for the permissive development mode
    /// where the env var is absent.
    ///
    /// A `contract_id` appearing more than once is rejected with a
    /// [`ContractRegistryError::Conflict`] rather than silently keeping the
    /// last entry.
    pub fn from_json(json: &str) -> Result<Self, ContractRegistryError> {
        let trimmed = json.trim();
        if trimmed.is_empty() {
            // Explicitly empty: deny-all, never permissive.
            return Ok(Self {
                entries: HashMap::new(),
                mode: RegisterMode::Configured,
            });
        }

        let entries: Vec<ContractRegisterEntry> = serde_json::from_str(trimmed)
            .map_err(|e| ContractRegistryError::InvalidWhitelist(e.to_string()))?;

        let mut register = Self {
            entries: HashMap::new(),
            mode: RegisterMode::Configured,
            audit_sink: None,
        };
        for entry in entries {
            register.register(entry.contract_id, entry.wasm_hash)?;
        }
        Ok(register)
    }

    /// Build a register for the case where no whitelist was configured at all
    /// (the `VERIFIED_CONTRACTS` env var is absent). This is permissive
    /// development mode: [`verify_bytecode`] accepts every contract.
    pub fn unconfigured() -> Self {
        Self::default()
    }

    /// Parse the `VERIFIED_CONTRACTS` environment variable.
    ///
    /// * `None` (absent) → permissive development mode.
    /// * `Some("")` (present but empty) → deny-all production mode.
    ///
    /// A startup warning is logged when the resulting register is empty.
    pub fn from_env_value(value: Option<&str>) -> Result<Self, ContractRegistryError> {
        let register = match value {
            None => Self::unconfigured(),
            Some(json) => Self::from_json(json)?,
        };
        register.warn_if_empty();
        Ok(register)
    }

    /// Log a startup warning when the register is empty, since an empty
    /// configured register denies every contract and an unconfigured one
    /// accepts every contract.
    pub fn warn_if_empty(&self) {
        if !self.is_empty() {
            return;
        }
        match self.mode {
            RegisterMode::Configured => tracing::warn!(
                "VERIFIED_CONTRACTS is explicitly empty: contract whitelist is in deny-all mode \
                 and every event will be rejected"
            ),
            RegisterMode::Unconfigured => tracing::warn!(
                "VERIFIED_CONTRACTS is not set: contract whitelist is empty and running in \
                 permissive development mode — every contract will be accepted"
            ),
        }
    }

    pub fn expected_hash(&self, contract_id: &str) -> Option<&str> {
        if contract_id.trim().is_empty() {
            return None;
        }
        self.entries.get(contract_id).map(String::as_str)
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }
}

/// A [`ContractRegister`] whose contents are persisted to SQLite.
///
/// The static whitelist (`VERIFIED_CONTRACTS`) is passed in as `seeds` and the
/// entries previously stored in the `contract_whitelist` table are layered on
/// top when the register is opened at startup, so dynamic registrations survive
/// a process restart. Every [`register`](Self::register) call is written
/// through: the in-memory conflict check runs first, then the entry is
/// persisted.
///
/// The table lives in the same database as the fee store; pass the same
/// [`SqlitePool`] (see `migrations/004_create_contract_whitelist.sql`).
pub struct PersistentContractRegister {
    register: ContractRegister,
    pool: SqlitePool,
    audit_sink: Option<AuditLogSink>,
}

impl PersistentContractRegister {
    /// Open a persistent register on an existing pool, ensuring the whitelist
    /// table exists and loading any persisted entries on top of `seeds`.
    ///
    /// A persisted `contract_id` that is already present in `seeds` is skipped,
    /// so the static whitelist keeps precedence over the stored copy.
    pub async fn new(
        pool: SqlitePool,
        seeds: ContractRegister,
    ) -> Result<Self, ContractRegistryError> {
        let audit_sink = seeds.audit_sink.clone();
        let mut this = Self {
            register: seeds,
            pool,
            audit_sink,
        };
        this.ensure_schema().await?;

        let persisted = sqlx::query_as::<_, (String, String)>(
            r#"
            SELECT contract_id, wasm_hash
            FROM contract_whitelist
            "#,
        )
        .fetch_all(&this.pool)
        .await
        .map_err(Self::persistence_error)?;

        for (contract_id, wasm_hash) in persisted {
            if this.register.expected_hash(&contract_id).is_none() {
                this.register.register(contract_id, wasm_hash)?;
            }
        }

        Ok(this)
    }

    /// Attach an append-only audit sink to this register. Every subsequent
    /// whitelist addition or removal is written to it.
    pub fn with_audit_sink(mut self, sink: AuditLogSink) -> Self {
        self.audit_sink = Some(sink.clone());
        self.register = self.register.with_audit_sink(sink);
        self
    }

    /// The configured audit sink, if any.
    pub fn audit_sink(&self) -> Option<&AuditLogSink> {
        self.audit_sink.as_ref()
    }

    /// Connect to `database_url` (creating the database file if missing) and
    /// open a persistent register seeded with the static whitelist.
    pub async fn connect(
        database_url: &str,
        seeds: ContractRegister,
    ) -> Result<Self, ContractRegistryError> {
        let pool = SqlitePool::connect(database_url)
            .await
            .map_err(Self::persistence_error)?;
        Self::new(pool, seeds).await
    }

    /// Register `contract_id` write-through. The in-memory conflict check runs
    /// first — a duplicate id is rejected without touching the database — then
    /// the entry is persisted so it survives a restart.
    pub async fn register(
        &mut self,
        contract_id: impl Into<String>,
        wasm_hash: impl Into<String>,
    ) -> Result<(), ContractRegistryError> {
        self.register_as(SYSTEM_ACTOR, contract_id, wasm_hash).await
    }

    /// Register `contract_id` write-through on behalf of `actor`, emitting a
    /// structured audit event for the addition.
    pub async fn register_as(
        &mut self,
        actor: impl Into<String>,
        contract_id: impl Into<String>,
        wasm_hash: impl Into<String>,
    ) -> Result<(), ContractRegistryError> {
        let actor = actor.into();
        let contract_id = contract_id.into();
        let wasm_hash = wasm_hash.into().to_lowercase();

        // Reuse the in-memory register's conflict semantics.
        self.register
            .register_as(actor.clone(), contract_id.clone(), wasm_hash.clone())?;

        sqlx::query(
            r#"
            INSERT INTO contract_whitelist (contract_id, wasm_hash)
            VALUES (?1, ?2)
            ON CONFLICT(contract_id) DO NOTHING
            "#,
        )
        .bind(&contract_id)
        .bind(&wasm_hash)
        .execute(&self.pool)
        .await
        .map_err(Self::persistence_error)?;

        // The in-memory register already emitted the event when it had a sink;
        // emit here too when the sink lives only on the persistent wrapper.
        if self.register.audit_sink().is_none() {
            emit_audit_event(
                self.audit_sink.as_ref(),
                &actor,
                ACTION_WHITELIST_ADD,
                &contract_id,
            )?;
        }

        Ok(())
    }

    /// Remove `contract_id` from the whitelist on behalf of `actor`, deleting
    /// the persisted row and emitting a structured audit event.
    pub async fn remove_as(
        &mut self,
        actor: impl Into<String>,
        contract_id: &str,
    ) -> Result<Option<String>, ContractRegistryError> {
        let actor = actor.into();
        let removed = self.register.remove_as(actor.clone(), contract_id)?;

        sqlx::query(
            r#"
            DELETE FROM contract_whitelist
            WHERE contract_id = ?1
            "#,
        )
        .bind(contract_id)
        .execute(&self.pool)
        .await
        .map_err(Self::persistence_error)?;

        if removed.is_some() && self.register.audit_sink().is_none() {
            emit_audit_event(
                self.audit_sink.as_ref(),
                &actor,
                ACTION_WHITELIST_REMOVE,
                contract_id,
            )?;
        }

        Ok(removed)
    }

    /// Remove `contract_id` from the whitelist, attributing the change to
    /// [`SYSTEM_ACTOR`].
    pub async fn remove(
        &mut self,
        contract_id: &str,
    ) -> Result<Option<String>, ContractRegistryError> {
        self.remove_as(SYSTEM_ACTOR, contract_id).await
    }

    /// The underlying in-memory whitelist, e.g. to pass to [`verify_bytecode`].
    pub fn registry(&self) -> &ContractRegister {
        &self.register
    }

    pub fn expected_hash(&self, contract_id: &str) -> Option<&str> {
        self.register.expected_hash(contract_id)
    }

    pub fn is_empty(&self) -> bool {
        self.register.is_empty()
    }

    pub fn len(&self) -> usize {
        self.register.len()
    }

    async fn ensure_schema(&self) -> Result<(), ContractRegistryError> {
        sqlx::query(
            r#"
            CREATE TABLE IF NOT EXISTS contract_whitelist (
                contract_id TEXT PRIMARY KEY,
                wasm_hash TEXT NOT NULL,
                registered_at TIMESTAMP NOT NULL DEFAULT CURRENT_TIMESTAMP
            )
            "#,
        )
        .execute(&self.pool)
        .await
        .map_err(Self::persistence_error)?;
        Ok(())
    }

    fn persistence_error(err: sqlx::Error) -> ContractRegistryError {
        ContractRegistryError::Persistence(err.to_string())
    }
}

#[derive(Debug, Error)]
pub enum ContractRegistryError {
    #[error("invalid contract whitelist configuration: {0}")]
    InvalidWhitelist(String),
    #[error("contract {0} is not present in the verified contract register")]
    NotWhitelisted(String),
    /// The supplied `contract_id` was empty or whitespace-only. HTTP callers
    /// should surface this as `400 Bad Request`.
    #[error("invalid contract id: {0:?}")]
    InvalidContractId(String),
    #[error(
        "bytecode hash mismatch for contract {contract_id}: expected {expected}, found {actual} \
         — possible spoofed proxy contract"
    )]
    HashMismatch {
        contract_id: String,
        expected: String,
        actual: String,
    },
    /// The contract id was already present in the register when a duplicate
    /// registration was attempted. HTTP callers should surface this as
    /// `409 Conflict`.
    #[error("conflict: contract {contract_id} is already registered with hash {existing_hash}")]
    Conflict {
        contract_id: String,
        existing_hash: String,
    },
    #[error("failed to fetch contract bytecode: {0}")]
    Source(String),
    /// A read or write against the SQLite-backed whitelist failed.
    #[error("contract registry persistence failed: {0}")]
    Persistence(String),
    /// Writing to the append-only audit log sink failed.
    #[error("contract registry audit log failed: {0}")]
    Audit(String),
}

/// Fetches a contract's live WASM bytecode so it can be hashed and compared
/// against the whitelist. Implemented for [`crate::simulation::SimulationEngine`]
/// in production; tests inject a fake to avoid live RPC calls.
pub trait ContractBytecodeSource {
    fn fetch_wasm(
        &self,
        contract_id: &str,
    ) -> impl std::future::Future<Output = Result<Vec<u8>, String>> + Send;
}

impl ContractBytecodeSource for crate::simulation::SimulationEngine {
    async fn fetch_wasm(&self, contract_id: &str) -> Result<Vec<u8>, String> {
        self.get_contract_wasm(contract_id)
            .await
            .map_err(|e| e.to_string())
    }
}

/// Verify that `contract_id`'s on-ledger WASM bytecode hash matches the
/// whitelist before the caller is allowed to index/dispatch its events.
pub async fn verify_bytecode<S: ContractBytecodeSource>(
    source: &S,
    registry: &ContractRegister,
    contract_id: &str,
) -> Result<(), ContractRegistryError> {
    // Reject empty/whitespace-only ids up front: an empty id would otherwise
    // miss the whitelist lookup and, in permissive mode, be accepted.
    if contract_id.trim().is_empty() {
        return Err(ContractRegistryError::InvalidContractId(
            contract_id.to_string(),
        ));
    }

    let expected = match registry.expected_hash(contract_id) {
        Some(hash) => hash.to_string(),
        None => {
            // An unconfigured register runs in permissive development mode;
            // an explicitly configured (possibly empty) register denies all.
            if registry.is_configured() {
                return Err(ContractRegistryError::NotWhitelisted(
                    contract_id.to_string(),
                ));
            }
            return Ok(());
        }
    };

    let wasm_bytes = source
        .fetch_wasm(contract_id)
        .await
        .map_err(ContractRegistryError::Source)?;
    let actual = hex::encode(Sha256::digest(&wasm_bytes));

    if actual == expected {
        Ok(())
    } else {
        Err(ContractRegistryError::HashMismatch {
            contract_id: contract_id.to_string(),
            expected,
            actual,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct FakeSource {
        wasm_by_contract: HashMap<String, Vec<u8>>,
    }

    impl ContractBytecodeSource for FakeSource {
        async fn fetch_wasm(&self, contract_id: &str) -> Result<Vec<u8>, String> {
            self.wasm_by_contract
                .get(contract_id)
                .cloned()
                .ok_or_else(|| format!("no wasm registered for {contract_id}"))
        }
    }

    fn hash_hex(bytes: &[u8]) -> String {
        hex::encode(Sha256::digest(bytes))
    }

    #[tokio::test]
    async fn accepts_contract_whose_live_bytecode_matches_the_whitelist() {
        let wasm = b"legit-contract-wasm".to_vec();
        let source = FakeSource {
            wasm_by_contract: HashMap::from([("CGOOD".to_string(), wasm.clone())]),
        };
        let registry =
            ContractRegister::new(HashMap::from([("CGOOD".to_string(), hash_hex(&wasm))]));

        assert!(verify_bytecode(&source, &registry, "CGOOD").await.is_ok());
    }

    #[tokio::test]
    async fn rejects_contract_not_present_in_the_whitelist() {
        let source = FakeSource {
            wasm_by_contract: HashMap::new(),
        };
        let registry = ContractRegister::default();

        let err = verify_bytecode(&source, &registry, "CUNKNOWN")
            .await
            .unwrap_err();
        assert!(matches!(err, ContractRegistryError::NotWhitelisted(id) if id == "CUNKNOWN"));
    }

    #[tokio::test]
    async fn rejects_spoofed_proxy_contract_whose_bytecode_does_not_match() {
        let real_wasm = b"legit-contract-wasm".to_vec();
        let proxy_wasm = b"malicious-proxy-wasm".to_vec();
        let source = FakeSource {
            wasm_by_contract: HashMap::from([("CSPOOFED".to_string(), proxy_wasm)]),
        };
        let registry = ContractRegister::new(HashMap::from([(
            "CSPOOFED".to_string(),
            hash_hex(&real_wasm),
        )]));

        let err = verify_bytecode(&source, &registry, "CSPOOFED")
            .await
            .unwrap_err();
        assert!(matches!(err, ContractRegistryError::HashMismatch { .. }));
    }

    #[test]
    fn whitelist_hash_lookup_is_case_insensitive() {
        let registry = ContractRegister::new(HashMap::from([(
            "CMIXED".to_string(),
            "AABBCC".to_string(),
        )]));
        assert_eq!(registry.expected_hash("CMIXED"), Some("aabbcc"));
    }

    #[test]
    fn from_json_parses_a_whitelist_array() {
        let json = r#"[{"contract_id":"CABC","wasm_hash":"deadbeef"}]"#;
        let registry = ContractRegister::from_json(json).expect("valid whitelist json");
        assert_eq!(registry.len(), 1);
        assert_eq!(registry.expected_hash("CABC"), Some("deadbeef"));
    }

    #[test]
    fn from_json_empty_string_yields_empty_register() {
        let registry = ContractRegister::from_json("").expect("empty whitelist is valid");
        assert!(registry.is_empty());
        // An explicitly empty value is deny-all, not permissive.
        assert!(registry.is_configured());
        assert_eq!(registry.mode(), RegisterMode::Configured);
    }

    #[tokio::test]
    async fn explicitly_empty_register_denies_every_contract() {
        let wasm = b"legit-contract-wasm".to_vec();
        let source = FakeSource {
            wasm_by_contract: HashMap::from([("CGOOD".to_string(), wasm.clone())]),
        };
        let registry = ContractRegister::from_json("").expect("empty whitelist is valid");

        let err = verify_bytecode(&source, &registry, "CGOOD").await.unwrap_err();
        assert!(matches!(err, ContractRegistryError::NotWhitelisted(id) if id == "CGOOD"));
    }

    #[tokio::test]
    async fn rejects_empty_and_whitespace_contract_ids() {
        let source = FakeSource {
            wasm_by_contract: HashMap::new(),
        };
        let registry = ContractRegister::unconfigured();

        for bad_id in ["", "   ", "\t\n"] {
            let err = verify_bytecode(&source, &registry, bad_id)
                .await
                .unwrap_err();
            assert!(
                matches!(err, ContractRegistryError::InvalidContractId(_)),
                "expected InvalidContractId for {bad_id:?}, got {err}"
            );
        }
    }

    #[tokio::test]
    async fn unconfigured_register_is_permissive_in_development_mode() {
        let source = FakeSource {
            wasm_by_contract: HashMap::new(),
        };
        let registry = ContractRegister::unconfigured();
        assert!(!registry.is_configured());
        assert_eq!(registry.mode(), RegisterMode::Unconfigured);

        assert!(verify_bytecode(&source, &registry, "CANY").await.is_ok());
    }

    #[test]
    fn from_env_value_distinguishes_absent_from_empty() {
        let absent = ContractRegister::from_env_value(None).expect("absent is valid");
        assert!(!absent.is_configured());

        let empty = ContractRegister::from_env_value(Some("")).expect("empty is valid");
        assert!(empty.is_configured());
        assert!(empty.is_empty());
    }

    #[test]
    fn from_json_rejects_malformed_input() {
        assert!(ContractRegister::from_json("not json").is_err());
    }

    #[test]
    fn from_json_rejects_duplicate_contract_ids_with_a_conflict() {
        let json = r#"[
            {"contract_id":"CDUP","wasm_hash":"deadbeef"},
            {"contract_id":"CDUP","wasm_hash":"cafebabe"}
        ]"#;
        let err = ContractRegister::from_json(json).unwrap_err();
        assert!(
            matches!(
                &err,
                ContractRegistryError::Conflict {
                    contract_id,
                    existing_hash
                } if contract_id == "CDUP" && existing_hash == "deadbeef"
            ),
            "expected a conflict naming the duplicate contract id, got {err}"
        );
    }

    #[test]
    fn from_json_keeps_distinct_contract_ids() {
        let json = r#"[
            {"contract_id":"CA","wasm_hash":"deadbeef"},
            {"contract_id":"CB","wasm_hash":"cafebabe"}
        ]"#;
        let registry = ContractRegister::from_json(json).expect("distinct ids are valid");
        assert_eq!(registry.len(), 2);
        assert_eq!(registry.expected_hash("CA"), Some("deadbeef"));
        assert_eq!(registry.expected_hash("CB"), Some("cafebabe"));
    }

    #[test]
    fn register_rejects_a_duplicate_contract_id_with_a_conflict() {
        let mut registry =
            ContractRegister::new(HashMap::from([("C1".to_string(), "deadbeef".to_string())]));

        assert!(registry.register("C1", "cafebabe").is_err());
        // The original entry must not have been overwritten.
        assert_eq!(registry.expected_hash("C1"), Some("deadbeef"));
    }

    #[test]
    fn register_accepts_a_new_contract_and_lowercases_its_hash() {
        let mut registry = ContractRegister::default();
        registry
            .register("C2", "CAFEBABE")
            .expect("new contract id registers");
        assert_eq!(registry.len(), 1);
        assert_eq!(registry.expected_hash("C2"), Some("cafebabe"));
    }

    async fn in_memory_pool() -> SqlitePool {
        use sqlx::sqlite::SqlitePoolOptions;
        // A single connection keeps the `:memory:` database shared across the
        // two opens that simulate a restart.
        SqlitePoolOptions::new()
            .max_connections(1)
            .connect("sqlite::memory:")
            .await
            .expect("in-memory sqlite pool")
    }

    fn seeds() -> ContractRegister {
        ContractRegister::from_json(r#"[{"contract_id":"CSEED","wasm_hash":"aa"}]"#)
            .expect("valid seed whitelist")
    }

    #[tokio::test]
    async fn register_writes_dynamic_entries_through_to_sqlite() {
        let pool = in_memory_pool().await;
        let mut register = PersistentContractRegister::new(pool, seeds())
            .await
            .expect("open persistent register");

        register
            .register("CDYNAMIC", "DEADBEEF")
            .await
            .expect("dynamic registration persists");

        assert_eq!(register.expected_hash("CDYNAMIC"), Some("deadbeef"));
        assert_eq!(register.len(), 2);
    }

    #[tokio::test]
    async fn registrations_survive_a_restart() {
        let pool = in_memory_pool().await;
        let mut first = PersistentContractRegister::new(pool.clone(), seeds())
            .await
            .expect("open persistent register");
        first
            .register("CDYNAMIC", "CAFEBABE")
            .await
            .expect("dynamic registration persists");

        // Reopen from the same database with only the static seeds, simulating
        // a process restart.
        let reopened = PersistentContractRegister::new(pool, seeds())
            .await
            .expect("reopen persistent register");

        assert_eq!(reopened.expected_hash("CDYNAMIC"), Some("cafebabe"));
        // The static seed is preserved and not overwritten by persistence.
        assert_eq!(reopened.expected_hash("CSEED"), Some("aa"));
    }

    #[tokio::test]
    async fn write_through_rejects_a_duplicate_without_persisting_it() {
        let pool = in_memory_pool().await;
        let mut register = PersistentContractRegister::new(pool.clone(), seeds())
            .await
            .expect("open persistent register");

        register
            .register("CSEED", "cafebabe")
            .await
            .expect_err("duplicate contract id is a conflict");

        let reopened = PersistentContractRegister::new(pool, seeds())
            .await
            .expect("reopen persistent register");
        assert_eq!(reopened.expected_hash("CSEED"), Some("aa"));
    }

    fn temp_audit_path(name: &str) -> PathBuf {
        let mut path = std::env::temp_dir();
        path.push(format!(
            "contract_registry_audit_{name}_{}_{}.jsonl",
            std::process::id(),
            chrono::Utc::now().timestamp_nanos_opt().unwrap_or_default()
        ));
        path
    }

    #[test]
    fn register_and_remove_emit_audit_events_to_the_sink() {
        let path = temp_audit_path("in_memory");
        let sink = AuditLogSink::new(&path);
        let mut registry = ContractRegister::default().with_audit_sink(sink.clone());

        registry
            .register_as("admin-1", "CAUDIT", "DEADBEEF")
            .expect("registration succeeds");
        registry
            .remove_as("admin-2", "CAUDIT")
            .expect("removal succeeds");

        let events = sink.read_all().expect("audit log readable");
        assert_eq!(events.len(), 2);
        assert_eq!(events[0].actor, "admin-1");
        assert_eq!(events[0].action, ACTION_WHITELIST_ADD);
        assert_eq!(events[0].contract_id, "CAUDIT");
        assert!(!events[0].timestamp.is_empty());
        assert_eq!(events[1].actor, "admin-2");
        assert_eq!(events[1].action, ACTION_WHITELIST_REMOVE);
        assert_eq!(events[1].contract_id, "CAUDIT");

        let _ = std::fs::remove_file(&path);
    }

    #[tokio::test]
    async fn persistent_register_emits_audit_events_for_add_and_remove() {
        let pool = in_memory_pool().await;
        let path = temp_audit_path("persistent");
        let sink = AuditLogSink::new(&path);
        let mut register = PersistentContractRegister::new(pool, seeds())
            .await
            .expect("open persistent register")
            .with_audit_sink(sink.clone());

        register
            .register_as("admin-1", "CDYNAMIC", "CAFEBABE")
            .await
            .expect("dynamic registration persists");
        register
            .remove_as("admin-1", "CDYNAMIC")
            .await
            .expect("removal succeeds");

        assert_eq!(register.expected_hash("CDYNAMIC"), None);

        let events = sink.read_all().expect("audit log readable");
        assert_eq!(events.len(), 2);
        assert_eq!(events[0].action, ACTION_WHITELIST_ADD);
        assert_eq!(events[0].actor, "admin-1");
        assert_eq!(events[1].action, ACTION_WHITELIST_REMOVE);
        assert_eq!(events[1].contract_id, "CDYNAMIC");

        let _ = std::fs::remove_file(&path);
    }
}
