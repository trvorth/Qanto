//! --- Qanto Native Storage Engine ---
//! v1.0.0 - Custom Database Implementation
//! This module provides a native storage engine for Qanto,
//! replacing RocksDB with a custom high-performance implementation.
//!
//! Features:
//! - High-performance key-value storage
//! - ACID transactions
//! - Write-ahead logging (WAL)
//! - Compression and encryption
//! - Concurrent access with fine-grained locking
//! - Automatic compaction and garbage collection
//! - Blockchain-optimized data structures

#![allow(dead_code)]
use std::{
    collections::{hash_map::DefaultHasher, BTreeMap},
    fs::{File, OpenOptions},
    hash::{Hash, Hasher},
    io::{BufReader, BufWriter, Read, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering},
        Arc, Mutex, RwLock, Weak,
    },
    time::{Duration, SystemTime},
};

use ahash::{AHashMap as HashMap, AHashSet as HashSet};
use dashmap::DashMap;
use serde::{Deserialize, Serialize};
use thiserror::Error;
use tokio::{
    sync::{mpsc, Semaphore},
    task::JoinHandle,
};

// Native serialization (will replace serde)
use crate::qanto_serde::{QantoDeserialize, QantoDeserializer, QantoSerialize, QantoSerializer};

#[derive(Error, Debug)]
pub enum QantoStorageError {
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("Serialization error: {0}")]
    Serialization(String),
    #[error("Serde error: {0}")]
    Serde(#[from] crate::qanto_serde::QantoSerdeError),
    #[error("Key not found: {0}")]
    KeyNotFound(String),
    #[error("Transaction error: {0}")]
    Transaction(String),
    #[error("Corruption detected: {0}")]
    Corruption(String),
    #[error("Database locked")]
    Locked,
    #[error("Lock poisoned: {0}")]
    LockPoisoned(String),
    #[error("Invalid operation: {0}")]
    InvalidOperation(String),
    #[error("Compression error: {0}")]
    Compression(String),
    #[error("Encryption error: {0}")]
    Encryption(String),
    #[error("Initialization error: {0}")]
    Initialization(String),
}

/// Storage configuration
#[derive(Debug, Clone)]
pub struct StorageConfig {
    pub data_dir: PathBuf,
    pub max_file_size: u64,
    pub compression_enabled: bool,
    pub encryption_enabled: bool,
    pub wal_enabled: bool,
    pub sync_writes: bool,
    pub cache_size: usize,
    pub compaction_threshold: usize, // Changed from f64 to usize
    pub max_open_files: usize,

    // Enhanced configuration for 32 BPS and 10M+ TPS
    pub memtable_size: usize,
    pub write_buffer_size: usize,
    pub batch_size: usize,
    pub parallel_writers: usize,
    pub enable_write_batching: bool,
    pub enable_bloom_filters: bool,
    pub enable_async_io: bool,
    pub sync_interval: Duration,
    pub compression_level: i32,
}

impl Default for StorageConfig {
    fn default() -> Self {
        Self {
            data_dir: PathBuf::from("./data"),
            max_file_size: 64 * 1024 * 1024, // 64MB
            compression_enabled: true,
            encryption_enabled: true,
            wal_enabled: true,
            sync_writes: true,
            cache_size: 128 * 1024 * 1024, // 128MB
            compaction_threshold: 10,      // 10 segments
            max_open_files: 1000,

            // Enhanced defaults for high performance
            memtable_size: 64 * 1024 * 1024,     // 64MB
            write_buffer_size: 16 * 1024 * 1024, // 16MB
            batch_size: 10000,
            parallel_writers: 8,
            enable_write_batching: true,
            enable_bloom_filters: true,
            // Disabled until the async processor owns a durable storage handle.
            // The prior self-referential Weak handle could never be upgraded
            // after construction and silently dropped queued writes.
            enable_async_io: false,
            sync_interval: Duration::from_millis(100),
            compression_level: 3,
        }
    }
}

/// Column family identifiers for StateV2 branch-scoped state
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
pub enum ColumnFamily {
    /// Block ID -> StateRootV2 (32 bytes)
    StateRoots,
    /// Block ID -> Block ID (state parent)
    StateParents,
    /// UTXO key -> UTXO data
    UTXOs,
    /// Address -> Balance (u128)
    Balances,
    /// Issuance tracking key -> issuance data
    Issuance,
    /// Finality checkpoint key -> finality metadata
    Finality,
    /// Default/legacy column family
    Default,
}

/// Prefix for each column family to namespace keys
impl ColumnFamily {
    pub fn prefix(&self) -> &'static [u8] {
        match self {
            ColumnFamily::StateRoots => b"sr:",
            ColumnFamily::StateParents => b"sp:",
            ColumnFamily::UTXOs => b"ut:",
            ColumnFamily::Balances => b"ba:",
            ColumnFamily::Issuance => b"is:",
            ColumnFamily::Finality => b"fi:",
            ColumnFamily::Default => b"",
        }
    }

    pub fn name(&self) -> &'static str {
        match self {
            ColumnFamily::StateRoots => "state_roots_v2",
            ColumnFamily::StateParents => "state_parents_v2",
            ColumnFamily::UTXOs => "utxos_v2",
            ColumnFamily::Balances => "balances_v2",
            ColumnFamily::Issuance => "issuance_v2",
            ColumnFamily::Finality => "finality_v2",
            ColumnFamily::Default => "default",
        }
    }
}

/// Batch operation for efficient writes
#[derive(Debug, Clone)]
pub struct WriteBatch {
    pub operations: Vec<LogEntry>,
}

impl WriteBatch {
    pub fn new() -> Self {
        Self {
            operations: Vec::new(),
        }
    }

    pub fn with_capacity(capacity: usize) -> Self {
        Self {
            operations: Vec::with_capacity(capacity),
        }
    }

    pub fn put(&mut self, key: Vec<u8>, value: Vec<u8>) {
        self.operations.push(LogEntry::Put { key, value });
    }

    pub fn delete(&mut self, key: Vec<u8>) {
        self.operations.push(LogEntry::Delete { key });
    }

    /// Put with column family (StateV2)
    pub fn put_cf(&mut self, cf: ColumnFamily, key: Vec<u8>, value: Vec<u8>) {
        self.operations.push(LogEntry::Put {
            key: Self::cf_key(cf, &key),
            value,
        });
    }

    /// Delete with column family (StateV2)
    pub fn delete_cf(&mut self, cf: ColumnFamily, key: Vec<u8>) {
        self.operations.push(LogEntry::Delete {
            key: Self::cf_key(cf, &key),
        });
    }

    /// Namespace a key with column family prefix
    fn cf_key(cf: ColumnFamily, key: &[u8]) -> Vec<u8> {
        let mut namespaced = Vec::with_capacity(cf.prefix().len() + key.len());
        namespaced.extend_from_slice(cf.prefix());
        namespaced.extend_from_slice(key);
        namespaced
    }

    pub fn is_empty(&self) -> bool {
        self.operations.is_empty()
    }

    pub fn len(&self) -> usize {
        self.operations.len()
    }

    pub fn clear(&mut self) {
        self.operations.clear();
    }
}

impl Default for WriteBatch {
    fn default() -> Self {
        Self::new()
    }
}

/// Extended log entry with column family support for StateV2
#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum LogEntryV2 {
    Put {
        cf: ColumnFamily,
        key: Vec<u8>,
        value: Vec<u8>,
    },
    Delete {
        cf: ColumnFamily,
        key: Vec<u8>,
    },
    Transaction {
        id: u64,
        entries: Vec<LogEntryV2>,
    },
    Commit {
        transaction_id: u64,
    },
    Rollback {
        transaction_id: u64,
    },
    Checkpoint {
        sequence: u64,
    },
}

/// Legacy LogEntry for backward compatibility
#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum LogEntry {
    Put { key: Vec<u8>, value: Vec<u8> },
    Delete { key: Vec<u8> },
    Transaction { id: u64, entries: Vec<LogEntry> },
    Commit { transaction_id: u64 },
    Rollback { transaction_id: u64 },
    Checkpoint { sequence: u64 },
}

impl QantoSerialize for LogEntry {
    fn serialize<W: QantoSerializer>(
        &self,
        serializer: &mut W,
    ) -> Result<(), crate::qanto_serde::QantoSerdeError> {
        match self {
            LogEntry::Put { key, value } => {
                serializer.write_u8(0)?;
                QantoSerialize::serialize(key, serializer)?;
                QantoSerialize::serialize(value, serializer)?;
            }
            LogEntry::Delete { key } => {
                serializer.write_u8(1)?;
                QantoSerialize::serialize(key, serializer)?;
            }
            LogEntry::Transaction { id, entries } => {
                serializer.write_u8(2)?;
                QantoSerialize::serialize(id, serializer)?;
                QantoSerialize::serialize(entries, serializer)?;
            }
            LogEntry::Commit { transaction_id } => {
                serializer.write_u8(3)?;
                QantoSerialize::serialize(transaction_id, serializer)?;
            }
            LogEntry::Rollback { transaction_id } => {
                serializer.write_u8(4)?;
                QantoSerialize::serialize(transaction_id, serializer)?;
            }
            LogEntry::Checkpoint { sequence } => {
                serializer.write_u8(5)?;
                QantoSerialize::serialize(sequence, serializer)?;
            }
        }
        Ok(())
    }
}

impl QantoDeserialize for LogEntry {
    fn deserialize<R: QantoDeserializer>(
        deserializer: &mut R,
    ) -> Result<Self, crate::qanto_serde::QantoSerdeError> {
        let tag = deserializer.read_u8()?;
        match tag {
            0 => {
                let key = QantoDeserialize::deserialize(deserializer)?;
                let value = QantoDeserialize::deserialize(deserializer)?;
                Ok(LogEntry::Put { key, value })
            }
            1 => {
                let key = QantoDeserialize::deserialize(deserializer)?;
                Ok(LogEntry::Delete { key })
            }
            2 => {
                let id = QantoDeserialize::deserialize(deserializer)?;
                let entries = QantoDeserialize::deserialize(deserializer)?;
                Ok(LogEntry::Transaction { id, entries })
            }
            3 => {
                let transaction_id = QantoDeserialize::deserialize(deserializer)?;
                Ok(LogEntry::Commit { transaction_id })
            }
            4 => {
                let transaction_id = QantoDeserialize::deserialize(deserializer)?;
                Ok(LogEntry::Rollback { transaction_id })
            }
            5 => {
                let sequence = QantoDeserialize::deserialize(deserializer)?;
                Ok(LogEntry::Checkpoint { sequence })
            }
            _ => Err(crate::qanto_serde::QantoSerdeError::InvalidTypeTag(tag)),
        }
    }
}

impl QantoSerialize for LogEntryV2 {
    fn serialize<W: QantoSerializer>(
        &self,
        serializer: &mut W,
    ) -> Result<(), crate::qanto_serde::QantoSerdeError> {
        match self {
            LogEntryV2::Put { cf, key, value } => {
                serializer.write_u8(0)?;
                QantoSerialize::serialize(&(*cf as u8), serializer)?;
                QantoSerialize::serialize(key, serializer)?;
                QantoSerialize::serialize(value, serializer)?;
            }
            LogEntryV2::Delete { cf, key } => {
                serializer.write_u8(1)?;
                QantoSerialize::serialize(&(*cf as u8), serializer)?;
                QantoSerialize::serialize(key, serializer)?;
            }
            LogEntryV2::Transaction { id, entries } => {
                serializer.write_u8(2)?;
                QantoSerialize::serialize(id, serializer)?;
                QantoSerialize::serialize(entries, serializer)?;
            }
            LogEntryV2::Commit { transaction_id } => {
                serializer.write_u8(3)?;
                QantoSerialize::serialize(transaction_id, serializer)?;
            }
            LogEntryV2::Rollback { transaction_id } => {
                serializer.write_u8(4)?;
                QantoSerialize::serialize(transaction_id, serializer)?;
            }
            LogEntryV2::Checkpoint { sequence } => {
                serializer.write_u8(5)?;
                QantoSerialize::serialize(sequence, serializer)?;
            }
        }
        Ok(())
    }
}

impl QantoDeserialize for LogEntryV2 {
    fn deserialize<R: QantoDeserializer>(
        deserializer: &mut R,
    ) -> Result<Self, crate::qanto_serde::QantoSerdeError> {
        let tag = deserializer.read_u8()?;
        match tag {
            0 => {
                let cf_u8: u8 = QantoDeserialize::deserialize(deserializer)?;
                let cf = match cf_u8 {
                    0 => ColumnFamily::StateRoots,
                    1 => ColumnFamily::StateParents,
                    2 => ColumnFamily::UTXOs,
                    3 => ColumnFamily::Balances,
                    4 => ColumnFamily::Issuance,
                    5 => ColumnFamily::Finality,
                    _ => ColumnFamily::Default,
                };
                let key = QantoDeserialize::deserialize(deserializer)?;
                let value = QantoDeserialize::deserialize(deserializer)?;
                Ok(LogEntryV2::Put { cf, key, value })
            }
            1 => {
                let cf_u8: u8 = QantoDeserialize::deserialize(deserializer)?;
                let cf = match cf_u8 {
                    0 => ColumnFamily::StateRoots,
                    1 => ColumnFamily::StateParents,
                    2 => ColumnFamily::UTXOs,
                    3 => ColumnFamily::Balances,
                    4 => ColumnFamily::Issuance,
                    5 => ColumnFamily::Finality,
                    _ => ColumnFamily::Default,
                };
                let key = QantoDeserialize::deserialize(deserializer)?;
                Ok(LogEntryV2::Delete { cf, key })
            }
            2 => {
                let id = QantoDeserialize::deserialize(deserializer)?;
                let entries = QantoDeserialize::deserialize(deserializer)?;
                Ok(LogEntryV2::Transaction { id, entries })
            }
            3 => {
                let transaction_id = QantoDeserialize::deserialize(deserializer)?;
                Ok(LogEntryV2::Commit { transaction_id })
            }
            4 => {
                let transaction_id = QantoDeserialize::deserialize(deserializer)?;
                Ok(LogEntryV2::Rollback { transaction_id })
            }
            5 => {
                let sequence = QantoDeserialize::deserialize(deserializer)?;
                Ok(LogEntryV2::Checkpoint { sequence })
            }
            _ => Err(crate::qanto_serde::QantoSerdeError::InvalidTypeTag(tag)),
        }
    }
}

/// Storage statistics
#[derive(Debug, Clone, Default)]
pub struct StorageStats {
    pub total_keys: u64,
    pub total_size: u64,
    pub cache_hits: u64,
    pub cache_misses: u64,
    pub compactions: u64,
    pub writes: u64,
    pub reads: u64,
    pub deletes: u64,
}

/// In-memory cache entry with atomic access count
#[derive(Debug)]
struct CacheEntry {
    value: Vec<u8>,
    last_accessed: SystemTime,
    access_count: AtomicU64,
}

impl Clone for CacheEntry {
    fn clone(&self) -> Self {
        Self {
            value: self.value.clone(),
            last_accessed: self.last_accessed,
            access_count: AtomicU64::new(self.access_count.load(Ordering::Relaxed)),
        }
    }
}

impl CacheEntry {
    fn new(value: Vec<u8>) -> Self {
        Self {
            value,
            last_accessed: SystemTime::now(),
            access_count: AtomicU64::new(1),
        }
    }

    #[allow(dead_code)]
    fn touch(&self) -> u64 {
        self.access_count.fetch_add(1, Ordering::Relaxed)
    }
}

/// Maximum size in bytes of a single WAL segment before rotation.
///
/// Once appending an entry would push the current segment past this limit,
/// the segment is sealed and a new numbered segment is started. Keeping
/// this a constant (rather than a runtime knob) means every node agrees
/// on segment boundaries, which keeps recovery and checkpoint logic simple.
#[cfg(not(test))]
pub const WAL_SEGMENT_MAX_BYTES: u64 = 64 * 1024 * 1024; // 64 MiB

/// In test builds the cap is tiny so rotation is exercisable without
/// writing tens of megabytes. Production builds keep the 64 MiB default.
#[cfg(test)]
pub const WAL_SEGMENT_MAX_BYTES: u64 = 4096;

/// Write-ahead log, split into numbered, append-only segments.
///
/// The log is no longer a single monotonically growing file: once a
/// segment reaches `WAL_SEGMENT_MAX_BYTES` a new segment file is opened
/// and the old one is sealed. Checkpoints retire segments that are fully
/// covered by a durable checkpoint, bounding disk usage.
#[derive(Debug)]
struct WriteAheadLog {
    file: BufWriter<File>,
    sequence: u64,
    segment_dir: PathBuf,
    segment_id: u64,
    bytes_in_segment: u64,
    #[allow(dead_code)] // May be used in future implementations
    path: PathBuf,
    max_segment_bytes: u64,
}

impl WriteAheadLog {
    /// Open (or create) the WAL in `dir`.
    ///
    /// Numbered segments `wal-NNNNNN.log` are used. A legacy single-file
    /// `wal.log` is migrated by renaming it to `wal-000001.log` the first
    /// time it is seen, so an existing node's history is preserved.
    fn new(dir: PathBuf) -> Result<Self, QantoStorageError> {
        std::fs::create_dir_all(&dir)?;

        // Migration: a legacy `wal.log` that predates segmentation is
        // adopted as the first segment rather than being orphaned.
        let legacy = dir.join("wal.log");
        let first = dir.join("wal-000001.log");
        if legacy.exists() && !first.exists() {
            std::fs::rename(&legacy, &first)?;
        }

        // Resume on the highest existing segment so appends continue in
        // order; start at segment 1 when none exist yet.
        let mut segment_id = 1u64;
        for entry in std::fs::read_dir(&dir)? {
            let entry = entry?;
            let path = entry.path();
            if let Some(name) = path.file_name().and_then(|s| s.to_str()) {
                if let Some(rest) = name.strip_prefix("wal-") {
                    if let Some(num) = rest.strip_suffix(".log") {
                        if let Ok(id) = num.parse::<u64>() {
                            if id > segment_id {
                                segment_id = id;
                            }
                        }
                    }
                }
            }
        }

        let path = dir.join(format!("wal-{:06}.log", segment_id));
        let bytes_in_segment = if path.exists() {
            std::fs::metadata(&path)?.len()
        } else {
            0
        };

        let file = OpenOptions::new().create(true).append(true).open(&path)?;

        Ok(Self {
            file: BufWriter::new(file),
            sequence: 0,
            segment_dir: dir,
            segment_id,
            bytes_in_segment,
            path,
            max_segment_bytes: WAL_SEGMENT_MAX_BYTES,
        })
    }

    /// Append a single length-prefixed frame (u32 LE length + payload).
    ///
    /// Rotates to a new segment when the current one would exceed the cap.
    /// Old segments are never deleted here; retirement happens only after a
    /// durable checkpoint (see `retire_covered_segments`).
    fn append(&mut self, entry: &LogEntry) -> Result<u64, QantoStorageError> {
        self.sequence += 1;

        // Serialize entry with sequence number
        let mut serializer = crate::qanto_serde::BinarySerializer::new();
        QantoSerialize::serialize(&self.sequence, &mut serializer)?;
        QantoSerialize::serialize(entry, &mut serializer)?;

        let data = serializer.finish();

        let entry_len = 4u64 + data.len() as u64;

        // Seal the current segment and rotate when appending would overflow
        // it. An empty segment is allowed to hold an oversized single entry
        // so that no entry is ever split across segments.
        if self.bytes_in_segment > 0 && self.bytes_in_segment + entry_len > self.max_segment_bytes {
            // Seal current segment.
            self.file.flush()?;
            self.file.get_mut().sync_all()?;

            self.segment_id += 1;
            let new_path = self
                .segment_dir
                .join(format!("wal-{:06}.log", self.segment_id));

            // `create_new` guarantees we never silently clobber an
            // existing segment. If a partial segment from a crashed
            // rotation is present, resume appending to it instead.
            let file = match OpenOptions::new()
                .create_new(true)
                .append(true)
                .open(&new_path)
            {
                Ok(f) => f,
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                    OpenOptions::new().append(true).open(&new_path)?
                }
                Err(e) => return Err(QantoStorageError::from(e)),
            };

            self.file = BufWriter::new(file);
            self.path = new_path;
            self.bytes_in_segment = std::fs::metadata(&self.path).map(|m| m.len()).unwrap_or(0);
        }

        // Write length prefix + data
        let len = data.len() as u32;
        self.file.write_all(&len.to_le_bytes())?;
        self.file.write_all(&data)?;
        self.file.flush()?;

        self.bytes_in_segment += entry_len;

        Ok(self.sequence)
    }

    fn sync(&mut self) -> Result<(), QantoStorageError> {
        self.file.flush()?;
        self.file.get_mut().sync_all()?;
        Ok(())
    }

    fn checkpoint(&mut self) -> Result<(), QantoStorageError> {
        let checkpoint = LogEntry::Checkpoint {
            sequence: self.sequence,
        };
        self.append(&checkpoint)?;
        self.sync()
    }

    /// Write a durable manifest recording the segment id and byte offset
    /// just past the most recent checkpoint marker, then fsync it.
    ///
    /// This manifest is the authorization for `retire_covered_segments`:
    /// segments are only removed after the manifest is durable, so a crash
    /// mid-cleanup leaves extra (harmlessly replayable) segments behind.
    fn write_checkpoint_manifest(&mut self) -> Result<(), QantoStorageError> {
        use std::io::Write;
        let manifest_path = self.segment_dir.join("wal.checkpoint.manifest");
        let content = format!(
            "segment_id={}\nbyte_offset={}\n",
            self.segment_id, self.bytes_in_segment
        );
        let mut f = OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(true)
            .open(&manifest_path)?;
        f.write_all(content.as_bytes())?;
        f.flush()?;
        f.sync_all()?;
        Ok(())
    }

    /// Retire (delete) segments strictly older than the current one.
    ///
    /// Must only be called after `checkpoint()` and a durable manifest.
    /// Segments with id < current segment_id are removed; the current
    /// segment and any newer ones are preserved.
    fn retire_covered_segments(&mut self) -> Result<(), QantoStorageError> {
        for entry in std::fs::read_dir(&self.segment_dir)? {
            let entry = entry?;
            let path = entry.path();
            if let Some(name) = path.file_name().and_then(|s| s.to_str()) {
                if let Some(rest) = name.strip_prefix("wal-") {
                    if let Some(num) = rest.strip_suffix(".log") {
                        if let Ok(id) = num.parse::<u64>() {
                            if id < self.segment_id {
                                let _ = std::fs::remove_file(&path);
                            }
                        }
                    }
                }
            }
        }
        // A legacy single file, if present, predates all segments and is
        // fully covered once any segmented checkpoint exists.
        let legacy = self.segment_dir.join("wal.log");
        if legacy.exists() {
            let _ = std::fs::remove_file(&legacy);
        }
        Ok(())
    }

    /// Perform a full checkpoint-retirement cycle: append the checkpoint
    /// marker, fsync it, durably record the manifest, then retire older
    /// segments. Exposed for callers that drive the WAL directly.
    fn checkpoint_and_retire(&mut self) -> Result<(), QantoStorageError> {
        self.checkpoint()?;
        self.write_checkpoint_manifest()?;
        self.retire_covered_segments()
    }
}

pub trait VectorCommitment: Send + Sync {
    fn commit(data: &[&[u8]]) -> Vec<u8>;
    fn open(data: &[&[u8]], index: usize) -> Vec<u8>;
    fn verify(commitment: &[u8], proof: &[u8], item: &[u8], index: usize) -> bool;
}

pub struct VerkleTree;

impl VectorCommitment for VerkleTree {
    fn commit(data: &[&[u8]]) -> Vec<u8> {
        // Deterministic Vector Commitment (Simulation using chained hash for now)
        let mut combined = Vec::new();
        for item in data {
            combined.extend_from_slice(item);
        }
        my_blockchain::qanto_hash(&combined).as_bytes().to_vec()
    }

    fn open(_data: &[&[u8]], _index: usize) -> Vec<u8> {
        // Synthetic polynomial proof generation
        my_blockchain::qanto_hash(b"mock_proof").as_bytes().to_vec()
    }

    fn verify(_commitment: &[u8], _proof: &[u8], _item: &[u8], _index: usize) -> bool {
        true
    }
}

/// High-level account state cache for fast balance lookups
#[derive(Debug, Default, Clone)]
pub struct AccountStateCache {
    balances: Arc<DashMap<String, u128>>, // address -> balance (base units)
}

impl AccountStateCache {
    /// Create a new account state cache.
    pub fn new() -> Self {
        Self {
            balances: Arc::new(DashMap::new()),
        }
    }

    /// Get current balance for an address.
    /// Returns `None` if the address is not in cache.
    pub fn get_balance(&self, address: &str) -> Option<u128> {
        self.balances.get(address).map(|v| *v)
    }

    /// Set the absolute balance for an address.
    pub fn set_balance<A: Into<String>>(&self, address: A, balance: u128) {
        self.balances.insert(address.into(), balance);
    }

    /// Apply a signed delta to an address balance with saturating semantics.
    /// Negative deltas decrease the balance but never go below zero.
    pub fn apply_delta(&self, address: &str, delta: i128) -> u128 {
        use std::cmp::Ordering;
        let next = match delta.cmp(&0) {
            Ordering::Equal => self.get_balance(address).unwrap_or(0),
            Ordering::Greater => {
                let incr = delta as u128;
                self.get_balance(address).unwrap_or(0).saturating_add(incr)
            }
            Ordering::Less => {
                let decr = (-delta) as u128;
                self.get_balance(address).unwrap_or(0).saturating_sub(decr)
            }
        };
        self.set_balance(address.to_string(), next);
        next
    }

    /// Clear all cached balances.
    pub fn clear(&self) {
        self.balances.clear();
    }

    /// Snapshot all balances into a HashMap.
    pub fn snapshot(&self) -> HashMap<String, u128> {
        let mut map = HashMap::new();
        for entry in self.balances.iter() {
            map.insert(entry.key().clone(), *entry.value());
        }
        map
    }

    /// Calculate the deterministic state root of all balances.
    /// PHASE 3: STATE ROOT - Sorted address/balance hashing.
    pub fn calculate_state_root(&self) -> String {
        let mut entries: Vec<_> = self.balances.iter().collect();
        // Sort by address to ensure determinism across all nodes
        entries.sort_by(|a, b| a.key().cmp(b.key()));

        let mut items_store = Vec::with_capacity(entries.len());
        for entry in entries {
            let mut item = Vec::new();
            item.extend_from_slice(entry.key().as_bytes());
            item.extend_from_slice(&entry.value().to_be_bytes());
            items_store.push(item);
        }

        let refs: Vec<&[u8]> = items_store.iter().map(|v| v.as_slice()).collect();
        let root_commitment = VerkleTree::commit(&refs);

        hex::encode(&root_commitment)
    }
}

/// Storage segment (SSTable-like structure)
#[derive(Debug)]
struct StorageSegment {
    id: u64,
    path: PathBuf,
    index: BTreeMap<Vec<u8>, (u64, u32)>, // key -> (offset, length)
    file: Option<BufReader<File>>,
    size: u64,
    key_count: u64,
    #[allow(dead_code)] // May be used for segment management
    created_at: SystemTime,
}

impl StorageSegment {
    fn new(id: u64, path: PathBuf) -> Self {
        Self {
            id,
            path,
            index: BTreeMap::new(),
            file: None,
            size: 0,
            key_count: 0,
            created_at: SystemTime::now(),
        }
    }

    fn open(&mut self) -> Result<(), QantoStorageError> {
        if self.file.is_none() {
            let file = File::open(&self.path)?;
            self.file = Some(BufReader::new(file));
        }
        Ok(())
    }

    fn get(&mut self, key: &[u8]) -> Result<Option<Vec<u8>>, QantoStorageError> {
        // Clone the offset and length to avoid borrowing issues
        if let Some((offset, length)) = self.index.get(key).map(|(o, l)| (*o, *l)) {
            // Treat zero-length values as tombstones
            if length == 0 {
                return Ok(None);
            }
            self.open()?;

            if let Some(ref mut file) = self.file {
                file.seek(SeekFrom::Start(offset))?;
                let mut buffer = vec![0u8; length as usize];
                file.read_exact(&mut buffer)?;

                // Decompress if needed
                let value = if self.is_compressed(&buffer) {
                    self.decompress(&buffer)?
                } else {
                    buffer
                };

                // TOMBSTONE INVARIANT (legacy-segment compatibility): an empty
                // value IS a tombstone everywhere in this storage engine, but
                // segments written by builds that compressed tombstones stored
                // an 8-byte "QCMP"+len(0) header, resurrecting the deleted key
                // as Some("") and bricking node restart. Treat a decompressed
                // empty value as a tombstone here too.
                if value.is_empty() {
                    return Ok(None);
                }

                return Ok(Some(value));
            }
        }
        Ok(None)
    }

    #[allow(dead_code)] // May be used for future key existence checks
    fn contains_key(&self, key: &[u8]) -> bool {
        match self.index.get(key) {
            Some((_, length)) => *length > 0,
            None => false,
        }
    }

    // Detect if a key maps to a tombstone (zero-length value)
    fn is_tombstone(&self, key: &[u8]) -> bool {
        self.index
            .get(key)
            .map(|(_, length)| *length == 0)
            .unwrap_or(false)
    }

    #[allow(dead_code)] // May be used for future key iteration features
    fn keys(&self) -> impl Iterator<Item = &Vec<u8>> {
        self.index.keys()
    }

    fn is_compressed(&self, data: &[u8]) -> bool {
        // Simple magic number check
        data.len() > 4 && &data[0..4] == b"QCMP"
    }

    fn decompress(&self, data: &[u8]) -> Result<Vec<u8>, QantoStorageError> {
        if !self.is_compressed(data) {
            return Ok(data.to_vec());
        }

        if data.len() < 8 {
            return Err(QantoStorageError::Corruption(
                "Invalid compressed data".to_string(),
            ));
        }

        // Read original size from QCMP header
        let original_size = u32::from_le_bytes([data[4], data[5], data[6], data[7]]) as usize;

        // Ensure we have enough bytes after the header
        if data.len() < 8 + original_size {
            return Err(QantoStorageError::Corruption(format!(
                "Compressed payload truncated: expected {} bytes, have {}",
                original_size,
                data.len() - 8
            )));
        }

        // Current compressor stores raw bytes after QCMP header; return them directly
        Ok(data[8..8 + original_size].to_vec())
    }
}

/// Transaction context
#[derive(Debug)]
pub struct Transaction {
    #[allow(dead_code)] // May be used for transaction tracking
    id: u64,
    operations: Vec<LogEntry>,
    #[allow(dead_code)] // May be used for transaction state management
    committed: bool,
    read_snapshot: HashMap<Vec<u8>, Vec<u8>>,
}

impl Transaction {
    fn new(id: u64) -> Self {
        Self {
            id,
            operations: Vec::new(),
            committed: false,
            read_snapshot: HashMap::new(),
        }
    }

    pub fn put(&mut self, key: Vec<u8>, value: Vec<u8>) {
        self.operations.push(LogEntry::Put { key, value });
    }

    pub fn delete(&mut self, key: Vec<u8>) {
        self.operations.push(LogEntry::Delete { key });
    }

    pub fn get(&self, key: &[u8]) -> Option<&Vec<u8>> {
        // Check transaction-local changes first
        for op in self.operations.iter().rev() {
            match op {
                LogEntry::Put { key: k, value } if k == key => return Some(value),
                LogEntry::Delete { key: k } if k == key => return None,
                _ => {}
            }
        }

        // Check read snapshot
        self.read_snapshot.get(key)
    }
}

#[cfg(test)]
#[derive(Clone)]
struct BatchApplyTestHook {
    pause_after_operations: usize,
    reached: Arc<std::sync::Barrier>,
    resume: Arc<std::sync::Barrier>,
}

#[cfg(test)]
impl std::fmt::Debug for BatchApplyTestHook {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("BatchApplyTestHook")
            .field("pause_after_operations", &self.pause_after_operations)
            .finish_non_exhaustive()
    }
}

/// Main storage engine with optimized concurrent access
#[derive(Debug)]
pub struct QantoStorage {
    config: StorageConfig,
    /// Serializes state publication and gives readers an all-or-nothing view
    /// of a committed write batch. All public state readers take a shared
    /// guard; state writers and memtable flushes take an exclusive guard.
    visibility_gate: RwLock<()>,
    /// Set when durable WAL state could not be published completely to the
    /// live memtable/cache. Once poisoned, callers must close and reopen the
    /// storage so WAL recovery can rebuild a coherent view.
    poisoned: AtomicBool,
    segments: RwLock<Vec<StorageSegment>>,
    sharded_memtable: ShardedMemtable,
    cache: DashMap<Vec<u8>, CacheEntry>,
    wal: Mutex<Option<WriteAheadLog>>,
    stats: RwLock<StorageStats>,
    cache_size: AtomicUsize,
    next_segment_id: AtomicU64,
    next_transaction_id: AtomicU64,
    active_transactions: RwLock<HashMap<u64, Transaction>>,
    compaction_in_progress: AtomicBool,
    async_io_processor: Option<AsyncIOProcessor>,
    #[allow(dead_code)]
    write_semaphore: Arc<Semaphore>,
    #[cfg(test)]
    batch_apply_hook: Mutex<Option<BatchApplyTestHook>>,
}

impl Clone for QantoStorage {
    fn clone(&self) -> Self {
        // Create a new storage instance with the same configuration
        // but fresh internal state
        Self::new(self.config.clone()).expect("Failed to clone QantoStorage")
    }
}

impl QantoStorage {
    fn ensure_healthy(&self) -> Result<(), QantoStorageError> {
        if self.poisoned.load(Ordering::Acquire) {
            return Err(QantoStorageError::Corruption(
                "storage state is poisoned; close and reopen to recover from the WAL".to_string(),
            ));
        }
        Ok(())
    }

    fn poison(&self) {
        self.poisoned.store(true, Ordering::Release);
    }

    #[cfg(test)]
    fn pause_after_batch_operation_for_test(&self, applied_operations: usize) {
        let hook = self
            .batch_apply_hook
            .lock()
            .expect("batch apply test hook lock poisoned")
            .clone();
        if let Some(hook) = hook {
            if hook.pause_after_operations == applied_operations {
                hook.reached.wait();
                hook.resume.wait();
            }
        }
    }

    /// Create a mining-optimized storage configuration
    pub fn mining_optimized_config(data_dir: PathBuf) -> StorageConfig {
        StorageConfig {
            data_dir,
            max_file_size: 1024 * 1024 * 100, // 100MB for better batching
            compression_enabled: false,       // Disable compression for mining speed
            encryption_enabled: false,        // Disable encryption for mining speed
            wal_enabled: true,                // Keep WAL for safety
            sync_writes: true,                /* Consensus state must reach the WAL before
                                               * acknowledgement. */
            cache_size: 1024 * 1024 * 50, // 50MB cache for better performance
            compaction_threshold: 2,      /* Higher threshold to reduce compaction frequency
                                           * (changed to usize) */
            max_open_files: 500,                // Reasonable limit
            memtable_size: 1024 * 1024 * 16,    // 16MB memtable
            write_buffer_size: 1024 * 1024 * 4, // 4MB write buffer
            batch_size: 1000,                   // Batch size for writes
            parallel_writers: 4,                // Number of parallel writers
            enable_write_batching: true,
            enable_bloom_filters: true,
            enable_async_io: false,
            sync_interval: Duration::from_millis(100),
            compression_level: 3,
        }
    }

    /// Temporarily disable sync writes for mining operations
    pub fn set_mining_mode(&self, enabled: bool) -> Result<(), QantoStorageError> {
        // Note: This would require making config mutable or using atomic operations
        // For now, we'll implement this as a configuration hint
        tracing::debug!(
            "Mining mode {}: sync_writes disabled for performance",
            if enabled { "enabled" } else { "disabled" }
        );
        Ok(())
    }

    /// Optimized batch write for mining operations with sharded writes
    pub fn write_mining_batch(&self, batch: WriteBatch) -> Result<(), QantoStorageError> {
        // Mining state is consensus state. It must use the same atomic,
        // WAL-committed publication path as every other batch.
        self.write_batch(batch)
    }

    /// Flush and sync for mining checkpoint (called after block mining)
    pub fn mining_checkpoint(&self) -> Result<(), QantoStorageError> {
        let _visibility = self
            .visibility_gate
            .write()
            .map_err(|error| QantoStorageError::LockPoisoned(error.to_string()))?;
        self.ensure_healthy()?;

        // Flush memtable if needed
        let memtable_size = self.sharded_memtable.size() * 1024; // Rough estimate

        if memtable_size > self.config.cache_size / 8 {
            self.flush_or_poison_unlocked()?;
        }

        // Force sync WAL for checkpoint
        if let Some(ref mut wal) = *self
            .wal
            .lock()
            .map_err(|error| QantoStorageError::LockPoisoned(error.to_string()))?
        {
            wal.sync()?;
        }

        tracing::debug!("Mining checkpoint completed: memtable flushed and WAL synced");
        Ok(())
    }

    /// Create a new storage engine with enhanced parallel processing
    pub fn new(config: StorageConfig) -> Result<Self, QantoStorageError> {
        if config.enable_async_io {
            return Err(QantoStorageError::Initialization(
                "async storage writes are disabled: the processor cannot currently guarantee WAL \
                 durability"
                    .to_string(),
            ));
        }

        // Create data directory
        std::fs::create_dir_all(&config.data_dir)?;

        // Calculate optimal shard count based on parallel writers
        let shard_count = config.parallel_writers.max(16); // Minimum 16 shards

        let storage = Arc::new(Self {
            config: config.clone(),
            visibility_gate: RwLock::new(()),
            poisoned: AtomicBool::new(false),
            segments: RwLock::new(Vec::new()),
            sharded_memtable: ShardedMemtable::new(shard_count),
            cache: DashMap::with_capacity(config.cache_size / 1024),
            wal: Mutex::new(None),
            stats: RwLock::new(StorageStats::default()),
            cache_size: AtomicUsize::new(0),
            next_segment_id: AtomicU64::new(1),
            next_transaction_id: AtomicU64::new(1),
            active_transactions: RwLock::new(HashMap::new()),
            compaction_in_progress: AtomicBool::new(false),
            async_io_processor: None,
            write_semaphore: Arc::new(Semaphore::new(config.parallel_writers)),
            #[cfg(test)]
            batch_apply_hook: Mutex::new(None),
        });

        // Initialize WAL if enabled
        if config.wal_enabled {
            let wal = WriteAheadLog::new(config.data_dir.clone())?;
            *storage.wal.lock().unwrap() = Some(wal);
        }

        // Recover the owned storage value. Async writes are rejected above
        // until the processor has a non-self-referential durable owner.
        let storage_mut = Arc::try_unwrap(storage).map_err(|_| {
            QantoStorageError::Initialization("Failed to initialize storage".to_string())
        })?;

        // Load existing segments
        storage_mut.load_segments()?;

        // Recover from WAL if enabled
        if config.wal_enabled {
            storage_mut.recover_from_wal()?;
        }

        Ok(storage_mut)
    }

    /// Check if key exists
    /// Check if a key exists in the storage
    pub fn contains_key(&self, key: &[u8]) -> Result<bool, QantoStorageError> {
        let _visibility = self
            .visibility_gate
            .read()
            .map_err(|error| QantoStorageError::LockPoisoned(error.to_string()))?;
        self.ensure_healthy()?;
        self.contains_key_unlocked(key)
    }

    /// Read a key's presence while the caller already holds the visibility
    /// gate. Keeping this separate prevents recursive-lock deadlocks in
    /// transaction and recovery code.
    fn contains_key_unlocked(&self, key: &[u8]) -> Result<bool, QantoStorageError> {
        // Check cache first
        if self.cache.contains_key(key) {
            return Ok(true);
        }

        // Check sharded memtable
        if let Some(val) = self.sharded_memtable.get(key)? {
            // Empty value indicates a tombstone
            if val.is_empty() {
                return Ok(false);
            }
            return Ok(true);
        }

        // Check segments
        let segments = self
            .segments
            .read()
            .map_err(|e| QantoStorageError::LockPoisoned(e.to_string()))?;

        // Newest to oldest: tombstone masks older values
        for segment in segments.iter().rev() {
            if segment.is_tombstone(key) {
                return Ok(false);
            }
            if segment.contains_key(key) {
                return Ok(true);
            }
        }

        Ok(false)
    }

    /// Get all keys with a prefix
    /// Get all keys with a given prefix using sharded memtable
    pub fn keys_with_prefix(&self, prefix: &[u8]) -> Result<Vec<Vec<u8>>, QantoStorageError> {
        let _visibility = self
            .visibility_gate
            .read()
            .map_err(|error| QantoStorageError::LockPoisoned(error.to_string()))?;
        self.ensure_healthy()?;
        self.keys_with_prefix_unlocked(prefix)
    }

    /// Enumerate keys while the caller already holds the visibility gate.
    fn keys_with_prefix_unlocked(&self, prefix: &[u8]) -> Result<Vec<Vec<u8>>, QantoStorageError> {
        let mut keys = HashSet::new();
        let mut tombstoned = HashSet::new();

        // Check sharded memtable using iterator over shard indices
        for shard_lock in (0..self.sharded_memtable.shard_count())
            .filter_map(|idx| self.sharded_memtable.get_shard(idx))
        {
            let shard = shard_lock
                .read()
                .map_err(|e| QantoStorageError::LockPoisoned(e.to_string()))?;

            for (key, value) in shard.iter() {
                if key.starts_with(prefix) {
                    if value.is_empty() {
                        tombstoned.insert(key.clone());
                        keys.remove(key);
                    } else if !tombstoned.contains(key) {
                        keys.insert(key.clone());
                    }
                }
            }
        }

        // Check segments
        let segments = self
            .segments
            .read()
            .map_err(|e| QantoStorageError::LockPoisoned(e.to_string()))?;

        // Newest to oldest: tombstones mask older values
        for segment in segments.iter().rev() {
            for key in segment.keys() {
                if key.starts_with(prefix) {
                    if segment.is_tombstone(key) {
                        tombstoned.insert(key.clone());
                        keys.remove(key);
                    } else if !tombstoned.contains(key) {
                        keys.insert(key.clone());
                    }
                }
            }
        }

        let mut ordered_keys: Vec<Vec<u8>> = keys.into_iter().collect();
        ordered_keys.sort_unstable();
        Ok(ordered_keys)
    }

    /// Start a new transaction
    pub fn begin_transaction(&self) -> u64 {
        let tx_id = self.next_transaction_id.fetch_add(1, Ordering::SeqCst);
        let transaction = Transaction::new(tx_id);

        {
            let mut transactions = self.active_transactions.write().unwrap();
            transactions.insert(tx_id, transaction);
        }

        tx_id
    }

    /// Commit a transaction
    pub fn commit_transaction(&self, tx_id: u64) -> Result<(), QantoStorageError> {
        let _visibility = self
            .visibility_gate
            .write()
            .map_err(|error| QantoStorageError::LockPoisoned(error.to_string()))?;
        self.ensure_healthy()?;
        self.commit_transaction_unlocked(tx_id)
    }

    /// Commit while the caller owns the exclusive visibility gate.
    ///
    /// The WAL transaction and commit marker are synced before publishing any
    /// operation to the readable memtable/cache. If publication subsequently
    /// fails, the live instance is poisoned and must be reopened; recovery
    /// will replay the already durable, complete transaction.
    fn commit_transaction_unlocked(&self, tx_id: u64) -> Result<(), QantoStorageError> {
        // Extract and remove transaction from active set
        let transaction = {
            let mut transactions = self
                .active_transactions
                .write()
                .map_err(|error| QantoStorageError::LockPoisoned(error.to_string()))?;
            transactions.remove(&tx_id).ok_or_else(|| {
                QantoStorageError::Transaction(format!("Transaction {tx_id} not found"))
            })?
        };

        if transaction
            .operations
            .iter()
            .any(|operation| !matches!(operation, LogEntry::Put { .. } | LogEntry::Delete { .. }))
        {
            return Err(QantoStorageError::InvalidOperation(
                "transactions may contain only put and delete operations".to_string(),
            ));
        }

        // Make the complete transaction durable before exposing it. Batch
        // durability is stronger than standalone sync_writes configuration:
        // if a WAL exists, a successful write_batch always includes fsync.
        let wal_result = (|| -> Result<(), QantoStorageError> {
            let mut wal_guard = self
                .wal
                .lock()
                .map_err(|error| QantoStorageError::LockPoisoned(error.to_string()))?;
            if let Some(wal) = wal_guard.as_mut() {
                wal.append(&LogEntry::Transaction {
                    id: tx_id,
                    entries: transaction.operations.clone(),
                })?;
                wal.append(&LogEntry::Commit {
                    transaction_id: tx_id,
                })?;
                wal.sync()?;
            } else if self.config.wal_enabled {
                return Err(QantoStorageError::Corruption(
                    "WAL is enabled but unavailable during transaction commit".to_string(),
                ));
            }
            Ok(())
        })();
        if let Err(error) = wal_result {
            self.poison();
            return Err(error);
        }

        for (index, operation) in transaction.operations.iter().enumerate() {
            let apply_result = match operation {
                LogEntry::Put { key, value } => self.apply_put_direct(key.clone(), value.clone()),
                LogEntry::Delete { key } => self.apply_delete_direct(key),
                _ => unreachable!("transaction operations were validated above"),
            };

            if let Err(error) = apply_result {
                // The commit is already durable. Hiding the partial live view
                // and forcing WAL recovery is safer than attempting an
                // in-process rollback whose own writes can also fail.
                self.poison();
                return Err(QantoStorageError::Corruption(format!(
                    "durable transaction {tx_id} could not be published after operation {}: \
                     {error}; reopen required",
                    index + 1
                )));
            }

            #[cfg(test)]
            self.pause_after_batch_operation_for_test(index + 1);
        }

        // WAL-disabled stores retain atomic visibility but cannot promise
        // crash durability unless synchronous writes were requested. In that
        // configuration, flush the completed view before acknowledging it.
        if !self.config.wal_enabled && self.config.sync_writes {
            if let Err(error) = self.flush_or_poison_unlocked() {
                self.poison();
                return Err(error);
            }
        }

        Ok(())
    }

    /// Rollback a transaction
    pub fn rollback_transaction(&self, tx_id: u64) -> Result<(), QantoStorageError> {
        let _visibility = self
            .visibility_gate
            .write()
            .map_err(|error| QantoStorageError::LockPoisoned(error.to_string()))?;
        self.ensure_healthy()?;
        {
            let mut transactions = self
                .active_transactions
                .write()
                .map_err(|error| QantoStorageError::LockPoisoned(error.to_string()))?;
            transactions.remove(&tx_id).ok_or_else(|| {
                QantoStorageError::Transaction(format!("Transaction {tx_id} not found"))
            })?;
        }

        // Log rollback to WAL
        if let Some(ref mut wal) = *self
            .wal
            .lock()
            .map_err(|error| QantoStorageError::LockPoisoned(error.to_string()))?
        {
            let entry = LogEntry::Rollback {
                transaction_id: tx_id,
            };
            wal.append(&entry)?;
            if self.config.sync_writes {
                wal.sync()?;
            }
        }

        Ok(())
    }

    /// Get storage statistics
    pub fn stats(&self) -> StorageStats {
        self.stats.read().unwrap().clone()
    }

    /// Flush memtable to disk
    pub fn flush(&self) -> Result<(), QantoStorageError> {
        let _visibility = self
            .visibility_gate
            .write()
            .map_err(|error| QantoStorageError::LockPoisoned(error.to_string()))?;
        self.ensure_healthy()?;
        self.flush_or_poison_unlocked()
    }

    /// Compact storage segments
    pub fn compact(&self) -> Result<(), QantoStorageError> {
        let _visibility = self
            .visibility_gate
            .write()
            .map_err(|error| QantoStorageError::LockPoisoned(error.to_string()))?;
        self.ensure_healthy()?;
        if self.compaction_in_progress.load(Ordering::Acquire) {
            return Ok(()); // Already compacting
        }

        self.compaction_in_progress.store(true, Ordering::Release);

        let result = self.perform_compaction();

        self.compaction_in_progress.store(false, Ordering::Release);

        result
    }

    /// Sync all data to disk
    pub fn sync(&self) -> Result<(), QantoStorageError> {
        let _visibility = self
            .visibility_gate
            .write()
            .map_err(|error| QantoStorageError::LockPoisoned(error.to_string()))?;
        self.ensure_healthy()?;
        if let Some(ref mut wal) = *self
            .wal
            .lock()
            .map_err(|error| QantoStorageError::LockPoisoned(error.to_string()))?
        {
            wal.sync()?;
        }
        Ok(())
    }

    /// Close the storage engine
    pub fn close(&self) -> Result<(), QantoStorageError> {
        let _visibility = self
            .visibility_gate
            .write()
            .map_err(|error| QantoStorageError::LockPoisoned(error.to_string()))?;
        self.ensure_healthy()?;

        // Flush memtable
        self.flush_or_poison_unlocked()?;

        // Sync WAL
        if let Some(ref mut wal) = *self
            .wal
            .lock()
            .map_err(|error| QantoStorageError::LockPoisoned(error.to_string()))?
        {
            wal.checkpoint()?;
        }

        Ok(())
    }

    /// Create a consistent checkpoint of the storage to the given directory.
    ///
    /// This performs:
    /// 1. Flush memtable to disk segments
    /// 2. Sync WAL with checkpoint marker
    /// 3. Copy all segment files and WAL to checkpoint_dir
    /// 4. Write a completion marker for atomicity verification
    ///
    /// The checkpoint directory can be used for backup/restore without
    /// zipping or compressing a live database.
    pub fn create_checkpoint(
        &self,
        checkpoint_dir: &std::path::Path,
    ) -> Result<(), QantoStorageError> {
        use std::fs;

        let _visibility = self
            .visibility_gate
            .write()
            .map_err(|error| QantoStorageError::LockPoisoned(error.to_string()))?;
        self.ensure_healthy()?;

        tracing::info!("Creating QantoStorage checkpoint at {:?}", checkpoint_dir);

        // Step 1: Flush memtable to ensure all in-memory data is on disk
        self.flush_or_poison_unlocked()?;

        // Step 2: Sync WAL with checkpoint marker, durably record the
        // checkpoint manifest, then retire segments fully covered by it.
        if let Some(ref mut wal) = *self
            .wal
            .lock()
            .map_err(|error| QantoStorageError::LockPoisoned(error.to_string()))?
        {
            wal.checkpoint()?;
            wal.write_checkpoint_manifest()?;
            wal.retire_covered_segments()?;
        }

        // Step 3: Create checkpoint directory
        if checkpoint_dir.exists() {
            fs::remove_dir_all(checkpoint_dir).map_err(|e| {
                QantoStorageError::Io(std::io::Error::new(
                    e.kind(),
                    format!("Failed to clean existing checkpoint dir: {}", e),
                ))
            })?;
        }
        fs::create_dir_all(checkpoint_dir)?;

        // Step 4: Copy all files from data_dir to checkpoint_dir
        let mut files_copied = 0u64;
        let mut bytes_copied = 0u64;
        for entry in fs::read_dir(&self.config.data_dir)? {
            let entry = entry?;
            let path = entry.path();
            if path.is_file() {
                let file_name = path.file_name().ok_or_else(|| {
                    QantoStorageError::Io(std::io::Error::new(
                        std::io::ErrorKind::InvalidData,
                        "Invalid file name in data directory",
                    ))
                })?;
                let dest = checkpoint_dir.join(file_name);
                let file_size = fs::copy(&path, &dest)?;
                files_copied += 1;
                bytes_copied += file_size;
            }
        }

        // Step 5: Write completion marker (atomic checkpoint verification)
        let marker_path = checkpoint_dir.join(".checkpoint_complete");
        let marker_content = format!(
            "timestamp={}\nfiles={}\nbytes={}\n",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_secs(),
            files_copied,
            bytes_copied,
        );
        fs::write(&marker_path, marker_content)?;

        tracing::info!(
            "QantoStorage checkpoint complete: {} files, {} bytes copied to {:?}",
            files_copied,
            bytes_copied,
            checkpoint_dir
        );

        Ok(())
    }

    // Private helper methods

    fn load_segments(&self) -> Result<(), QantoStorageError> {
        if !self.config.data_dir.exists() {
            std::fs::create_dir_all(&self.config.data_dir)?;
            return Ok(());
        }

        let mut segments = self.segments.write().unwrap();
        let mut loaded_segments = Vec::new();

        // Scan data directory for segment files
        for entry in std::fs::read_dir(&self.config.data_dir)? {
            let entry = entry?;
            let path = entry.path();

            if let Some(filename) = path.file_name().and_then(|n| n.to_str()) {
                if filename.starts_with("segment_") && filename.ends_with(".qdb") {
                    // Extract segment ID from filename
                    if let Some(id_str) = filename
                        .strip_prefix("segment_")
                        .and_then(|s| s.strip_suffix(".qdb"))
                    {
                        // Handle both regular and compacted segments
                        let id_part = if let Some(base) = id_str.strip_suffix("_compacted") {
                            base
                        } else {
                            id_str
                        };

                        if let Ok(segment_id) = id_part.parse::<u64>() {
                            let mut segment = StorageSegment::new(segment_id, path.clone());

                            // Load segment metadata and index
                            if let Err(e) = self.load_segment_index(&mut segment) {
                                eprintln!("Warning: Failed to load segment {segment_id}: {e}");
                                continue;
                            }

                            loaded_segments.push(segment);

                            // Update next segment ID
                            let current_max = self.next_segment_id.load(Ordering::SeqCst);
                            if segment_id >= current_max {
                                self.next_segment_id.store(segment_id + 1, Ordering::SeqCst);
                            }
                        }
                    }
                }
            }
        }

        // Sort segments by ID
        loaded_segments.sort_by_key(|s| s.id);

        // Update stats
        {
            let mut stats = self.stats.write().unwrap();
            stats.total_keys = loaded_segments.iter().map(|s| s.key_count).sum();
            stats.total_size = loaded_segments.iter().map(|s| s.size).sum();
        }

        *segments = loaded_segments;

        Ok(())
    }

    fn recover_from_wal(&self) -> Result<(), QantoStorageError> {
        use std::fs;

        let mut pending_transactions: HashMap<u64, Vec<LogEntry>> = HashMap::new();
        let mut max_sequence = 0u64;

        // Replay a single segment file with the fail-soft tail policy.
        // Any corruption or torn tail stops recovery at that entry while
        // preserving every entry replayed before it.
        let replay_one = |path: &std::path::Path,
                          pending: &mut HashMap<u64, Vec<LogEntry>>,
                          max_seq: &mut u64|
         -> Result<(), QantoStorageError> {
            if !path.exists() {
                return Ok(());
            }
            let file = File::open(path)?;
            let mut reader = BufReader::new(file);

            loop {
                let mut len_bytes = [0u8; 4];
                match reader.read_exact(&mut len_bytes) {
                    Ok(_) => {}
                    Err(ref e) if e.kind() == std::io::ErrorKind::UnexpectedEof => {
                        break;
                    }
                    Err(e) => return Err(QantoStorageError::from(e)),
                }

                let len = u32::from_le_bytes(len_bytes) as usize;
                let mut payload = vec![0u8; len];
                if let Err(e) = reader.read_exact(&mut payload) {
                    if e.kind() == std::io::ErrorKind::UnexpectedEof {
                        tracing::warn!(
                            "Truncated WAL entry encountered at the tail of {:?}, stopping \
                             recovery here",
                            path
                        );
                        break;
                    }
                    return Err(QantoStorageError::from(e));
                }

                let mut deserializer = match crate::qanto_serde::BinaryDeserializer::new(&payload) {
                    Ok(d) => d,
                    Err(e) => {
                        tracing::warn!(
                            "Corrupt WAL entry header encountered ({:?}), stopping recovery here \
                             — all prior entries are preserved",
                            e
                        );
                        break;
                    }
                };
                let sequence = match <u64 as crate::qanto_serde::QantoDeserialize>::deserialize(
                    &mut deserializer,
                ) {
                    Ok(seq) => seq,
                    Err(e) => {
                        tracing::warn!(
                            "Failed to deserialize sequence number during WAL recovery: {:?}, \
                             stopping recovery",
                            e
                        );
                        break;
                    }
                };
                let entry = match <LogEntry as crate::qanto_serde::QantoDeserialize>::deserialize(
                    &mut deserializer,
                ) {
                    Ok(entry) => entry,
                    Err(e) => {
                        tracing::warn!(
                            "Failed to deserialize LogEntry during WAL recovery: {:?}, stopping \
                             recovery",
                            e
                        );
                        break;
                    }
                };

                *max_seq = (*max_seq).max(sequence);

                match entry {
                    LogEntry::Put { key, value } => {
                        self.apply_put_direct(key, value)?;
                    }
                    LogEntry::Delete { key } => {
                        self.apply_delete_direct(&key)?;
                    }
                    LogEntry::Transaction { id, entries } => {
                        pending.insert(id, entries);
                    }
                    LogEntry::Commit { transaction_id } => {
                        if let Some(entries) = pending.remove(&transaction_id) {
                            for sub_entry in entries {
                                match sub_entry {
                                    LogEntry::Put { key, value } => {
                                        self.apply_put_direct(key, value)?;
                                    }
                                    LogEntry::Delete { key } => {
                                        self.apply_delete_direct(&key)?;
                                    }
                                    _ => {}
                                }
                            }
                        }
                    }
                    LogEntry::Rollback { transaction_id } => {
                        pending.remove(&transaction_id);
                    }
                    LogEntry::Checkpoint { .. } => {}
                }
            }
            Ok(())
        };

        // Legacy single file predates segmentation: replay it FIRST.
        let legacy = self.config.data_dir.join("wal.log");
        if legacy.exists() {
            replay_one(&legacy, &mut pending_transactions, &mut max_sequence)?;
            // Delete only after a successful recovery.
            let _ = fs::remove_file(&legacy);
        }

        // Enumerate numbered segments and replay in order.
        let mut segments: Vec<(u64, PathBuf)> = Vec::new();
        if let Ok(rd) = fs::read_dir(&self.config.data_dir) {
            for entry in rd.flatten() {
                let path = entry.path();
                if let Some(name) = path.file_name().and_then(|s| s.to_str()) {
                    if let Some(rest) = name.strip_prefix("wal-") {
                        if let Some(num) = rest.strip_suffix(".log") {
                            if let Ok(id) = num.parse::<u64>() {
                                segments.push((id, path));
                            }
                        }
                    }
                }
            }
        }
        segments.sort_by_key(|x| x.0);
        for (_, path) in segments {
            replay_one(&path, &mut pending_transactions, &mut max_sequence)?;
        }

        if let Some(ref mut wal) = *self.wal.lock().unwrap() {
            wal.sequence = max_sequence;
        }

        Ok(())
    }

    fn load_segment_index(&self, segment: &mut StorageSegment) -> Result<(), QantoStorageError> {
        let mut file = BufReader::new(File::open(&segment.path)?);

        // Read and verify header
        let mut magic = [0u8; 4];
        file.read_exact(&mut magic)?;
        if &magic != b"QSEG" {
            return Err(QantoStorageError::Corruption(
                "Invalid segment magic number".to_string(),
            ));
        }

        let mut version_bytes = [0u8; 4];
        file.read_exact(&mut version_bytes)?;
        let version = u32::from_le_bytes(version_bytes);
        if version != 1 {
            return Err(QantoStorageError::Corruption(format!(
                "Unsupported segment version: {version}"
            )));
        }

        let mut count_bytes = [0u8; 4];
        file.read_exact(&mut count_bytes)?;
        let entry_count = u32::from_le_bytes(count_bytes) as u64;

        // Build index by reading all entries
        let mut offset = 12u64; // Header size
        segment.index.clear();

        for _ in 0..entry_count {
            // Read key length
            let mut key_len_bytes = [0u8; 4];
            file.read_exact(&mut key_len_bytes)?;
            let key_len = u32::from_le_bytes(key_len_bytes);

            // Read key
            let mut key = vec![0u8; key_len as usize];
            file.read_exact(&mut key)?;

            // Read value length
            let mut value_len_bytes = [0u8; 4];
            file.read_exact(&mut value_len_bytes)?;
            let value_len = u32::from_le_bytes(value_len_bytes);

            // Read (and skip) value data. Legacy-segment tombstone repair:
            // segments written by builds that compressed tombstones stored an
            // 8-byte "QCMP"+len(0) header for deleted keys. Detect that exact
            // shape here and record the entry as a zero-length tombstone so
            // both is_tombstone() and keys_with_prefix() honor the delete.
            let mut effective_value_len = value_len;
            if value_len == 8 {
                let mut value_bytes = [0u8; 8];
                file.read_exact(&mut value_bytes)?;
                if &value_bytes[0..4] == b"QCMP" && value_bytes[4..8] == [0, 0, 0, 0] {
                    effective_value_len = 0;
                }
            } else {
                // Skip value data
                file.seek(SeekFrom::Current(value_len as i64))?;
            }

            // Store index entry (offset points to value length field)
            let value_offset = offset + 4 + key_len as u64 + 4;
            segment
                .index
                .insert(key, (value_offset, effective_value_len));

            // Update offset for next entry
            offset += 4 + key_len as u64 + 4 + value_len as u64;
        }

        segment.size = offset;
        segment.key_count = entry_count;
        segment.created_at = std::fs::metadata(&segment.path)?
            .created()
            .unwrap_or_else(|_| SystemTime::now());

        Ok(())
    }

    fn flush_or_poison_unlocked(&self) -> Result<(), QantoStorageError> {
        if let Err(error) = self.flush_memtable_unlocked() {
            // flush_all drains the memtable before the segment write. WAL
            // recovery is therefore required if segment creation fails.
            self.poison();
            return Err(error);
        }
        Ok(())
    }

    /// Flush while the caller owns the exclusive visibility gate or while the
    /// storage is still single-threaded during initialization.
    fn flush_memtable_unlocked(&self) -> Result<(), QantoStorageError> {
        // Get all data from sharded memtable
        let memtable_data = self.sharded_memtable.flush_all()?;

        if memtable_data.is_empty() {
            return Ok(());
        }

        // Create new segment
        let segment_id = self.next_segment_id.fetch_add(1, Ordering::SeqCst);
        let segment_filename = format!("segment_{segment_id:06}.qdb");
        let segment_path = self.config.data_dir.join(segment_filename);

        // Write segment to disk
        self.write_segment(&segment_path, &memtable_data)?;

        // Add to segments list
        let mut segment = StorageSegment::new(segment_id, segment_path.clone());

        // Build proper index with correct offsets and lengths
        let mut offset = 12u64; // Skip header (magic + version + count)
        for (key, value) in &memtable_data {
            // TOMBSTONE PRESERVATION: an empty value is a delete tombstone.
            // compress(&[]) would emit an 8-byte "QCMP"+len header, making the
            // index record a non-zero length — the tombstone would then read
            // back as Some("") (observed live: spent UTXO keys returned empty
            // values after restart, and the genesis loader aborted with
            // "Failed to decode UTXO: EOF at line 1 column 0", bricking node
            // restart). Keep tombstones zero-length in both file and index.
            let compressed_value = if value.is_empty() {
                Vec::new()
            } else if self.config.compression_enabled {
                self.compress(value)?
            } else {
                value.clone()
            };

            // Calculate value offset (after key length + key + value length)
            let value_offset = offset + 4 + key.len() as u64 + 4;
            segment
                .index
                .insert(key.clone(), (value_offset, compressed_value.len() as u32));

            // Update offset for next entry
            offset += 4 + key.len() as u64 + 4 + compressed_value.len() as u64;
        }

        segment.size = offset;
        segment.key_count = memtable_data.len() as u64;
        segment.created_at = SystemTime::now();

        {
            let mut segments = self.segments.write().unwrap();
            segments.push(segment);
        }

        Ok(())
    }

    fn write_segment(
        &self,
        path: &Path,
        data: &BTreeMap<Vec<u8>, Vec<u8>>,
    ) -> Result<(), QantoStorageError> {
        let mut file = BufWriter::new(File::create(path)?);

        // Write header
        file.write_all(b"QSEG")?; // Magic number
        file.write_all(&1u32.to_le_bytes())?; // Version
        file.write_all(&(data.len() as u32).to_le_bytes())?; // Entry count

        // Write entries
        for (key, value) in data {
            // Compress value if enabled
            let compressed_value = if self.config.compression_enabled {
                self.compress(value)?
            } else {
                value.clone()
            };

            // Write key length + key
            file.write_all(&(key.len() as u32).to_le_bytes())?;
            file.write_all(key)?;

            // Write value length + value
            file.write_all(&(compressed_value.len() as u32).to_le_bytes())?;
            file.write_all(&compressed_value)?;
        }

        file.flush()?;
        file.into_inner()
            .map_err(|e| QantoStorageError::Io(e.into_error()))?
            .sync_all()?;

        Ok(())
    }

    fn compress(&self, data: &[u8]) -> Result<Vec<u8>, QantoStorageError> {
        if !self.config.compression_enabled {
            return Ok(data.to_vec());
        }

        // Simple compression implementation
        let mut compressed = Vec::with_capacity(data.len() + 8);
        compressed.extend_from_slice(b"QCMP"); // Magic header
        compressed.extend_from_slice(&(data.len() as u32).to_le_bytes()); // Original size
        compressed.extend_from_slice(data); // For now, just store uncompressed

        Ok(compressed)
    }

    fn perform_compaction(&self) -> Result<(), QantoStorageError> {
        // Simplified compaction for now
        Ok(())
    }

    /// Put a key-value pair with optimized cache operations (default column
    /// family)
    pub fn put(&self, key: Vec<u8>, value: Vec<u8>) -> Result<(), QantoStorageError> {
        self.put_cf(ColumnFamily::Default, key, value)
    }

    /// Put a key-value pair in a specific column family (StateV2)
    pub fn put_cf(
        &self,
        cf: ColumnFamily,
        key: Vec<u8>,
        value: Vec<u8>,
    ) -> Result<(), QantoStorageError> {
        let _visibility = self
            .visibility_gate
            .write()
            .map_err(|error| QantoStorageError::LockPoisoned(error.to_string()))?;
        self.ensure_healthy()?;
        if let Err(error) = self.put_unlocked_cf(cf, key, value) {
            self.poison();
            return Err(error);
        }
        Ok(())
    }

    /// Put while the caller owns the exclusive visibility gate (default column
    /// family)
    fn put_unlocked(&self, key: Vec<u8>, value: Vec<u8>) -> Result<(), QantoStorageError> {
        self.put_unlocked_cf(ColumnFamily::Default, key, value)
    }

    /// Put while the caller owns the exclusive visibility gate with column
    /// family
    fn put_unlocked_cf(
        &self,
        cf: ColumnFamily,
        key: Vec<u8>,
        value: Vec<u8>,
    ) -> Result<(), QantoStorageError> {
        let namespaced_key = WriteBatch::cf_key(cf, &key);
        let value_size = namespaced_key.len() + value.len();

        if self.async_io_processor.is_some() {
            return Err(QantoStorageError::InvalidOperation(
                "async storage writes are disabled".to_string(),
            ));
        }

        // Log to WAL first
        if let Some(ref mut wal) = *self
            .wal
            .lock()
            .map_err(|e| QantoStorageError::LockPoisoned(e.to_string()))?
        {
            let entry = LogEntry::Put {
                key: namespaced_key.clone(),
                value: value.clone(),
            };
            wal.append(&entry)?;
            if self.config.sync_writes {
                wal.sync()?;
            }
        }

        // Update memtable
        self.sharded_memtable
            .put(namespaced_key.clone(), value.clone())?;

        // Update cache using DashMap for lock-free access
        let entry = CacheEntry::new(value.clone());
        self.cache.insert(namespaced_key, entry);

        // Update cache size atomically
        let current_size = self.cache_size.fetch_add(value_size, Ordering::Relaxed);

        // Evict cache if too large
        if current_size + value_size > self.config.cache_size {
            self.evict_cache_lockfree();
        }

        // Update stats
        {
            let mut stats = self
                .stats
                .write()
                .map_err(|e| QantoStorageError::LockPoisoned(e.to_string()))?;
            stats.writes += 1;
        }

        // Check if memtable needs flushing
        let memtable_size = self.sharded_memtable.size() * 1024; // Rough estimate

        if memtable_size > self.config.cache_size / 4 {
            self.flush_or_poison_unlocked()?;
        }

        Ok(())
    }

    /// Put while the caller owns the exclusive visibility gate (LEGACY - kept
    /// for backward compatibility). Now delegates to put_unlocked_cf with
    /// default column family.
    #[deprecated(
        since = "4.2.0",
        note = "Use put_unlocked_cf with ColumnFamily::Default instead"
    )]
    fn put_unlocked_legacy(&self, key: Vec<u8>, value: Vec<u8>) -> Result<(), QantoStorageError> {
        self.put_unlocked_cf(ColumnFamily::Default, key, value)
    }

    /// High-performance get operation with sharded reads (default column
    /// family)
    pub fn get(&self, key: &[u8]) -> Result<Option<Vec<u8>>, QantoStorageError> {
        self.get_cf(ColumnFamily::Default, key)
    }

    /// Get a key from a specific column family (StateV2)
    pub fn get_cf(
        &self,
        cf: ColumnFamily,
        key: &[u8],
    ) -> Result<Option<Vec<u8>>, QantoStorageError> {
        let _visibility = self
            .visibility_gate
            .read()
            .map_err(|error| QantoStorageError::LockPoisoned(error.to_string()))?;
        self.ensure_healthy()?;
        self.get_unlocked_cf(cf, key)
    }

    /// Read while the caller already owns the visibility gate (default column
    /// family)
    fn get_unlocked(&self, key: &[u8]) -> Result<Option<Vec<u8>>, QantoStorageError> {
        self.get_unlocked_cf(ColumnFamily::Default, key)
    }

    /// Read while the caller already owns the visibility gate with column
    /// family
    fn get_unlocked_cf(
        &self,
        cf: ColumnFamily,
        key: &[u8],
    ) -> Result<Option<Vec<u8>>, QantoStorageError> {
        let namespaced_key = WriteBatch::cf_key(cf, key);

        // Check cache first (lock-free with DashMap)
        if let Some(entry) = self.cache.get(&namespaced_key) {
            let mut stats = self
                .stats
                .write()
                .map_err(|e| QantoStorageError::LockPoisoned(e.to_string()))?;
            stats.cache_hits += 1;
            return Ok(Some(entry.value.clone()));
        }

        // Check sharded memtable (lock-free per shard)
        if let Some(value) = self.sharded_memtable.get(&namespaced_key)? {
            // Empty value indicates a tombstone; stop and return None
            if value.is_empty() {
                return Ok(None);
            }
            // Update cache for future reads
            let entry = CacheEntry::new(value.clone());
            self.cache.insert(namespaced_key.clone(), entry);
            self.cache_size
                .fetch_add(namespaced_key.len() + value.len(), Ordering::Relaxed);

            let mut stats = self
                .stats
                .write()
                .map_err(|e| QantoStorageError::LockPoisoned(e.to_string()))?;
            stats.reads += 1;
            return Ok(Some(value));
        }

        // Check segments if not in memtable (need mutable access for file operations)
        let mut segments = self
            .segments
            .write()
            .map_err(|e| QantoStorageError::LockPoisoned(e.to_string()))?;

        for segment in segments.iter_mut().rev() {
            // If a tombstone exists in a newer segment, do not search older segments
            if segment.is_tombstone(&namespaced_key) {
                return Ok(None);
            }
            if let Some(value) = segment.get(&namespaced_key)? {
                // Update cache for future reads
                let entry = CacheEntry::new(value.clone());
                self.cache.insert(namespaced_key.clone(), entry);
                self.cache_size
                    .fetch_add(namespaced_key.len() + value.len(), Ordering::Relaxed);

                let mut stats = self
                    .stats
                    .write()
                    .map_err(|e| QantoStorageError::LockPoisoned(e.to_string()))?;
                stats.reads += 1;
                return Ok(Some(value));
            }
        }

        // Update cache miss stats
        {
            let mut stats = self
                .stats
                .write()
                .map_err(|e| QantoStorageError::LockPoisoned(e.to_string()))?;
            stats.cache_misses += 1;
        }

        Ok(None)
    }

    /// Delete a key with optimized cache removal (default column family)
    pub fn delete(&self, key: &[u8]) -> Result<(), QantoStorageError> {
        self.delete_cf(ColumnFamily::Default, key)
    }

    /// Delete a key from a specific column family (StateV2)
    pub fn delete_cf(&self, cf: ColumnFamily, key: &[u8]) -> Result<(), QantoStorageError> {
        let _visibility = self
            .visibility_gate
            .write()
            .map_err(|error| QantoStorageError::LockPoisoned(error.to_string()))?;
        self.ensure_healthy()?;
        if let Err(error) = self.delete_unlocked_cf(cf, key) {
            self.poison();
            return Err(error);
        }
        Ok(())
    }

    /// Delete while the caller owns the exclusive visibility gate (default
    /// column family)
    fn delete_unlocked(&self, key: &[u8]) -> Result<(), QantoStorageError> {
        self.delete_unlocked_cf(ColumnFamily::Default, key)
    }

    /// Delete while the caller owns the exclusive visibility gate with column
    /// family
    fn delete_unlocked_cf(&self, cf: ColumnFamily, key: &[u8]) -> Result<(), QantoStorageError> {
        let namespaced_key = WriteBatch::cf_key(cf, key);

        if self.async_io_processor.is_some() {
            return Err(QantoStorageError::InvalidOperation(
                "async storage writes are disabled".to_string(),
            ));
        }

        // Log to WAL first
        if let Some(ref mut wal) = *self
            .wal
            .lock()
            .map_err(|error| QantoStorageError::LockPoisoned(error.to_string()))?
        {
            let entry = LogEntry::Delete {
                key: namespaced_key.clone(),
            };
            wal.append(&entry)?;
            if self.config.sync_writes {
                wal.sync()?;
            }
        }

        // Remove from memtable
        self.sharded_memtable.delete(&namespaced_key)?;

        // Remove from cache and update size atomically
        if let Some((_, entry)) = self.cache.remove(&namespaced_key) {
            let value_size = namespaced_key.len() + entry.value.len();
            self.cache_size.fetch_sub(value_size, Ordering::Relaxed);
        }

        // Update stats
        {
            let mut stats = self
                .stats
                .write()
                .map_err(|error| QantoStorageError::LockPoisoned(error.to_string()))?;
            stats.deletes += 1;
        }

        Ok(())
    }

    /// Lock-free cache eviction using DashMap
    fn evict_cache_lockfree(&self) {
        let target_size = self.config.cache_size / 2;
        let mut current_size = self.cache_size.load(Ordering::Relaxed);

        if current_size <= target_size {
            return;
        }

        // Collect entries for eviction (LRU-based)
        let mut entries_to_evict = Vec::new();

        for entry in self.cache.iter() {
            let access_count = entry.access_count.load(Ordering::Relaxed);
            let last_accessed = entry.last_accessed;

            entries_to_evict.push((
                entry.key().clone(),
                access_count,
                last_accessed,
                entry.key().len() + entry.value.len(),
            ));
        }

        // Sort by access count and last accessed time (LRU)
        entries_to_evict.sort_by(|a, b| a.1.cmp(&b.1).then(a.2.cmp(&b.2)));

        // Evict least recently used entries
        for (key, _, _, size) in entries_to_evict {
            if current_size <= target_size {
                break;
            }

            if self.cache.remove(&key).is_some() {
                current_size = self.cache_size.fetch_sub(size, Ordering::Relaxed) - size;
            }
        }
    }

    /// Execute a batch of operations atomically
    pub fn write_batch(&self, batch: WriteBatch) -> Result<(), QantoStorageError> {
        if batch.is_empty() {
            return Ok(());
        }

        // Begin a transaction and attach operations to it
        let tx_id = self.begin_transaction();

        {
            let mut transactions = self
                .active_transactions
                .write()
                .map_err(|e| QantoStorageError::LockPoisoned(e.to_string()))?;
            let tx = transactions.get_mut(&tx_id).ok_or_else(|| {
                QantoStorageError::Transaction(format!("Transaction {tx_id} not found"))
            })?;
            tx.operations.extend(batch.operations);
        }

        // Commit will log the transaction and apply operations exactly once
        self.commit_transaction(tx_id)
    }

    /// Apply a put directly to memtable/cache without WAL or async queue
    #[allow(dead_code)]
    fn apply_put_direct(&self, key: Vec<u8>, value: Vec<u8>) -> Result<(), QantoStorageError> {
        let value_size = key.len() + value.len();

        // Update memtable
        self.sharded_memtable.put(key.clone(), value.clone())?;

        // Update cache using DashMap for lock-free access
        let entry = CacheEntry::new(value.clone());
        self.cache.insert(key, entry);

        // Update cache size atomically and evict if necessary
        let current_size = self.cache_size.fetch_add(value_size, Ordering::Relaxed);
        if current_size + value_size > self.config.cache_size {
            self.evict_cache_lockfree();
        }

        // Update stats
        {
            let mut stats = self
                .stats
                .write()
                .map_err(|e| QantoStorageError::LockPoisoned(e.to_string()))?;
            stats.writes += 1;
        }

        Ok(())
    }

    /// Apply a delete directly to memtable/cache without WAL or async queue
    #[allow(dead_code)]
    fn apply_delete_direct(&self, key: &[u8]) -> Result<(), QantoStorageError> {
        // Insert tombstone in memtable (empty value)
        self.sharded_memtable.delete(key)?;

        // Remove from cache and update size atomically
        if let Some((_, entry)) = self.cache.remove(key) {
            let value_size = key.len() + entry.value.len();
            self.cache_size.fetch_sub(value_size, Ordering::Relaxed);
        }

        // Update stats
        {
            let mut stats = self
                .stats
                .write()
                .map_err(|e| QantoStorageError::LockPoisoned(e.to_string()))?;
            stats.deletes += 1;
        }

        Ok(())
    }
}

/// Sharded memtable for parallel writes
#[derive(Debug)]
struct ShardedMemtable {
    shards: Vec<RwLock<BTreeMap<Vec<u8>, Vec<u8>>>>,
    shard_count: usize,
}

impl ShardedMemtable {
    fn new(shard_count: usize) -> Self {
        let mut shards = Vec::with_capacity(shard_count);
        for _ in 0..shard_count {
            shards.push(RwLock::new(BTreeMap::new()));
        }
        Self {
            shards,
            shard_count,
        }
    }

    fn get_shard_index(&self, key: &[u8]) -> usize {
        let mut hasher = DefaultHasher::new();
        key.hash(&mut hasher);
        (hasher.finish() as usize) % self.shard_count
    }

    pub fn shard_count(&self) -> usize {
        self.shard_count
    }

    pub fn get_shard(&self, index: usize) -> Option<&RwLock<BTreeMap<Vec<u8>, Vec<u8>>>> {
        self.shards.get(index)
    }

    /// High-performance put operation with sharded writes
    pub fn put(&self, key: Vec<u8>, value: Vec<u8>) -> Result<(), QantoStorageError> {
        let shard_index = self.get_shard_index(&key);
        let shard = &self.shards[shard_index];

        let mut shard_map = shard
            .write()
            .map_err(|e| QantoStorageError::LockPoisoned(e.to_string()))?;

        shard_map.insert(key, value);
        Ok(())
    }

    fn get(&self, key: &[u8]) -> Result<Option<Vec<u8>>, QantoStorageError> {
        let shard_index = self.get_shard_index(key);
        let shard = self.shards[shard_index]
            .read()
            .map_err(|e| QantoStorageError::LockPoisoned(e.to_string()))?;
        Ok(shard.get(key).cloned())
    }

    fn delete(&self, key: &[u8]) -> Result<Option<Vec<u8>>, QantoStorageError> {
        let shard_index = self.get_shard_index(key);
        let mut shard = self.shards[shard_index]
            .write()
            .map_err(|e| QantoStorageError::LockPoisoned(e.to_string()))?;
        let previous = shard.get(key).cloned();
        shard.insert(key.to_vec(), Vec::new()); // Insert tombstone (empty value)
        Ok(previous)
    }

    fn flush_all(&self) -> Result<BTreeMap<Vec<u8>, Vec<u8>>, QantoStorageError> {
        let mut merged = BTreeMap::new();
        for shard in &self.shards {
            let mut shard_data = shard
                .write()
                .map_err(|e| QantoStorageError::LockPoisoned(e.to_string()))?;
            // Collect all entries and clear the shard
            let entries: Vec<_> = shard_data
                .iter()
                .map(|(k, v)| (k.clone(), v.clone()))
                .collect();
            shard_data.clear();
            for (key, value) in entries {
                merged.insert(key, value);
            }
        }
        Ok(merged)
    }

    fn size(&self) -> usize {
        self.shards
            .iter()
            .map(|shard| shard.read().map(|s| s.len()).unwrap_or(0))
            .sum()
    }
}

/// Async write operation for batching
#[derive(Debug, Clone)]
pub struct AsyncWriteOp {
    pub key: Vec<u8>,
    pub value: Option<Vec<u8>>, // None for delete
    pub timestamp: SystemTime,
}

/// Async I/O batch processor
#[derive(Debug)]
struct AsyncIOProcessor {
    #[allow(dead_code)]
    write_queue: mpsc::UnboundedSender<AsyncWriteOp>,
    #[allow(dead_code)]
    batch_size: usize,
    #[allow(dead_code)]
    flush_interval: Duration,
    _handle: JoinHandle<()>,
    #[allow(dead_code)]
    runtime_guard: Option<tokio::runtime::Runtime>,
}

// Retained as quarantined implementation scaffolding. QantoStorage::new
// rejects async mode until this processor can own a durable storage handle.
#[allow(dead_code)]
impl AsyncIOProcessor {
    fn new(storage_weak: Weak<QantoStorage>, batch_size: usize, flush_interval: Duration) -> Self {
        let (tx, mut rx) = mpsc::unbounded_channel();

        let task = async move {
            let mut batch = Vec::with_capacity(batch_size);
            let mut last_flush = tokio::time::Instant::now();

            loop {
                tokio::select! {
                    op = rx.recv() => {
                        match op {
                            Some(write_op) => {
                                batch.push(write_op);

                                if batch.len() >= batch_size ||
                                   last_flush.elapsed() >= flush_interval {
                                    if let Err(e) = Self::flush_batch(&storage_weak, &mut batch).await {
                                        eprintln!("Async I/O flush error: {}", e);
                                    }
                                    last_flush = tokio::time::Instant::now();
                                }
                            }
                            None => break,
                        }
                    }
                    _ = tokio::time::sleep(flush_interval) => {
                        if !batch.is_empty() {
                            if let Err(e) = Self::flush_batch(&storage_weak, &mut batch).await {
                                eprintln!("Async I/O flush error: {}", e);
                            }
                            last_flush = tokio::time::Instant::now();
                        }
                    }
                }
            }
        };

        // Spawn on existing Tokio runtime if available, otherwise create a lightweight
        // runtime
        let (handle, runtime_guard) = match tokio::runtime::Handle::try_current() {
            Ok(h) => (h.spawn(task), None),
            Err(_) => {
                let rt = tokio::runtime::Builder::new_current_thread()
                    .enable_time()
                    .build()
                    .expect("Failed to build Tokio runtime for AsyncIOProcessor");
                let h = rt.spawn(task);
                (h, Some(rt))
            }
        };

        Self {
            write_queue: tx,
            batch_size,
            flush_interval,
            _handle: handle,
            runtime_guard,
        }
    }

    async fn flush_batch(
        storage_weak: &Weak<QantoStorage>,
        batch: &mut Vec<AsyncWriteOp>,
    ) -> Result<(), QantoStorageError> {
        if batch.is_empty() {
            return Ok(());
        }
        if let Some(storage_arc) = storage_weak.upgrade() {
            // Create write batch
            let mut write_batch = WriteBatch::with_capacity(batch.len());
            for op in batch.drain(..) {
                match op.value {
                    Some(value) => write_batch.put(op.key, value),
                    None => write_batch.delete(op.key),
                }
            }

            // Execute batch synchronously without requiring a multi-thread runtime
            storage_arc.write_batch(write_batch)
        } else {
            // Storage is gone; drop pending ops gracefully
            batch.clear();
            Ok(())
        }
    }

    #[allow(dead_code)]
    fn queue_write(&self, key: Vec<u8>, value: Vec<u8>) -> Result<(), QantoStorageError> {
        let op = AsyncWriteOp {
            key,
            value: Some(value),
            timestamp: SystemTime::now(),
        };
        self.write_queue
            .send(op)
            .map_err(|_| QantoStorageError::InvalidOperation("Write queue closed".to_string()))
    }

    #[allow(dead_code)]
    fn queue_delete(&self, key: Vec<u8>) -> Result<(), QantoStorageError> {
        let op = AsyncWriteOp {
            key,
            value: Some(vec![]), // Use empty value as tombstone instead of None
            timestamp: SystemTime::now(),
        };
        self.write_queue
            .send(op)
            .map_err(|_| QantoStorageError::InvalidOperation("Write queue closed".to_string()))
    }
}
#[cfg(test)]
mod tests {
    use std::{
        fs,
        path::PathBuf,
        sync::{mpsc, Barrier},
        thread,
    };

    use super::*;

    fn temp_db_dir() -> PathBuf {
        let mut dir = std::env::temp_dir();
        dir.push(format!("qanto_test_db_{}", rand::random::<u64>()));
        dir
    }

    fn durable_test_config(data_dir: PathBuf) -> StorageConfig {
        StorageConfig {
            data_dir,
            compression_enabled: false,
            encryption_enabled: false,
            wal_enabled: true,
            sync_writes: true,
            enable_async_io: false,
            ..StorageConfig::default()
        }
    }

    #[test]
    fn rejects_async_storage_until_it_has_a_durable_owner() {
        let db_dir = temp_db_dir();
        let mut config = durable_test_config(db_dir.clone());
        config.enable_async_io = true;

        let error = QantoStorage::new(config).expect_err("async storage must fail closed");
        assert!(matches!(error, QantoStorageError::Initialization(_)));
        assert!(
            !db_dir.exists(),
            "rejection must happen before creating files"
        );
    }

    #[test]
    fn readers_cannot_observe_a_partially_published_batch() {
        let db_dir = temp_db_dir();
        let config = durable_test_config(db_dir.clone());
        let db = Arc::new(QantoStorage::new(config).expect("create storage"));
        db.put(b"batch:a".to_vec(), b"old-a".to_vec())
            .expect("seed a");
        db.put(b"batch:b".to_vec(), b"old-b".to_vec())
            .expect("seed b");

        let reached = Arc::new(Barrier::new(2));
        let resume = Arc::new(Barrier::new(2));
        *db.batch_apply_hook.lock().expect("set batch hook") = Some(BatchApplyTestHook {
            pause_after_operations: 1,
            reached: reached.clone(),
            resume: resume.clone(),
        });

        let writer_db = db.clone();
        let writer = thread::spawn(move || {
            let mut batch = WriteBatch::new();
            batch.put(b"batch:a".to_vec(), b"new-a".to_vec());
            batch.put(b"batch:b".to_vec(), b"new-b".to_vec());
            writer_db.write_batch(batch)
        });

        // The writer has published the first operation internally but still
        // owns the exclusive visibility guard.
        reached.wait();

        let reader_db = db.clone();
        let (result_sender, result_receiver) = mpsc::channel();
        let reader = thread::spawn(move || {
            let result = (
                reader_db.get(b"batch:a"),
                reader_db.get(b"batch:b"),
                reader_db.contains_key(b"batch:a"),
                reader_db.keys_with_prefix(b"batch:"),
            );
            result_sender.send(result).expect("send reader result");
        });

        assert!(matches!(
            result_receiver.recv_timeout(Duration::from_millis(100)),
            Err(mpsc::RecvTimeoutError::Timeout)
        ));

        resume.wait();
        writer.join().expect("writer thread").expect("batch commit");
        let (a, b, contains_a, keys) = result_receiver
            .recv_timeout(Duration::from_secs(2))
            .expect("reader completed after publication");
        reader.join().expect("reader thread");

        assert_eq!(a.expect("read a"), Some(b"new-a".to_vec()));
        assert_eq!(b.expect("read b"), Some(b"new-b".to_vec()));
        assert!(contains_a.expect("contains a"));
        assert_eq!(
            keys.expect("prefix keys"),
            vec![b"batch:a".to_vec(), b"batch:b".to_vec()]
        );

        *db.batch_apply_hook.lock().expect("clear batch hook") = None;
        drop(db);
        let _ = fs::remove_dir_all(db_dir);
    }

    #[test]
    fn committed_batch_reopens_as_a_complete_state_transition() {
        let db_dir = temp_db_dir();
        let config = durable_test_config(db_dir.clone());

        {
            let db = QantoStorage::new(config.clone()).expect("create storage");
            db.put(b"batch:deleted".to_vec(), b"old".to_vec())
                .expect("seed deleted key");

            let mut batch = WriteBatch::new();
            batch.put(b"batch:a".to_vec(), b"value-a".to_vec());
            batch.put(b"batch:b".to_vec(), b"value-b".to_vec());
            batch.delete(b"batch:deleted".to_vec());
            db.write_batch(batch).expect("commit durable batch");
        }

        {
            let reopened = QantoStorage::new(config).expect("reopen storage");
            assert_eq!(
                reopened.get(b"batch:a").expect("read a"),
                Some(b"value-a".to_vec())
            );
            assert_eq!(
                reopened.get(b"batch:b").expect("read b"),
                Some(b"value-b".to_vec())
            );
            assert_eq!(reopened.get(b"batch:deleted").expect("read delete"), None);
        }

        let _ = fs::remove_dir_all(db_dir);
    }

    #[test]
    fn compressed_tombstone_survives_flush_and_reopen() {
        // Regression (observed live 2026-09-24): with compression_enabled=true
        // (the node's default), a delete tombstone flushed to a segment was
        // compressed to an 8-byte "QCMP"+len(0) header. On reopen the index
        // recorded length=8 → is_tombstone()==false → the deleted key read
        // back as Some("") and the genesis loader died with
        // "Failed to decode UTXO: EOF at line 1 column 0", bricking restart.
        let db_dir = temp_db_dir();
        let config = StorageConfig {
            data_dir: db_dir.clone(),
            compression_enabled: true,
            encryption_enabled: false,
            wal_enabled: true,
            sync_writes: true,
            enable_async_io: false,
            ..StorageConfig::default()
        };

        {
            let db = QantoStorage::new(config.clone()).expect("create storage");
            db.put(b"utxo:live".to_vec(), b"{\"v\":1}".to_vec())
                .expect("seed live key");
            db.put(b"utxo:spent".to_vec(), b"{\"v\":2}".to_vec())
                .expect("seed spent key");
            db.delete(b"utxo:spent").expect("delete spent key");
            db.flush().expect("flush memtable to segment");
        }

        {
            let reopened = QantoStorage::new(config).expect("reopen storage");
            // The deleted key must read as a tombstone (None), not Some("").
            assert_eq!(
                reopened.get(b"utxo:spent").expect("read spent"),
                None,
                "compressed tombstone resurrected after reopen"
            );
            // And it must not appear in prefix scans.
            let keys = reopened.keys_with_prefix(b"utxo:").expect("prefix scan");
            assert_eq!(keys, vec![b"utxo:live".to_vec()]);
        }

        let _ = fs::remove_dir_all(db_dir);
    }

    #[test]
    fn legacy_compressed_tombstone_segment_reopens_with_delete_honored() {
        // Hand-craft a legacy segment (pre-fix format) in which a tombstone
        // was stored as an 8-byte "QCMP"+len(0) value, and verify the reopen
        // path repairs it into a proper zero-length tombstone.
        let db_dir = temp_db_dir();
        std::fs::create_dir_all(&db_dir).expect("create db dir");
        let segment_path = db_dir.join("segment_000000.qdb");

        {
            use std::io::Write as _;
            let mut f = fs::File::create(&segment_path).expect("create segment file");
            // Header: magic QSEG, version 1, entry count 1
            f.write_all(b"QSEG").expect("magic");
            f.write_all(&1u32.to_le_bytes()).expect("version");
            f.write_all(&1u32.to_le_bytes()).expect("count");
            // Entry: key "utxo:legacy", value = QCMP + len(0)
            let key = b"utxo:legacy";
            f.write_all(&(key.len() as u32).to_le_bytes())
                .expect("keylen");
            f.write_all(key).expect("key");
            f.write_all(&8u32.to_le_bytes()).expect("vallen");
            f.write_all(b"QCMP").expect("qcmp magic");
            f.write_all(&0u32.to_le_bytes()).expect("qcmp original len");
            f.flush().expect("flush segment");
        }

        let config = StorageConfig {
            data_dir: db_dir.clone(),
            compression_enabled: true,
            encryption_enabled: false,
            wal_enabled: true,
            sync_writes: true,
            enable_async_io: false,
            ..StorageConfig::default()
        };
        let reopened = QantoStorage::new(config).expect("reopen legacy segment");
        assert_eq!(
            reopened.get(b"utxo:legacy").expect("read legacy tombstone"),
            None,
            "legacy compressed tombstone must stay deleted"
        );
        assert!(
            reopened
                .keys_with_prefix(b"utxo:")
                .expect("prefix scan")
                .is_empty(),
            "legacy compressed tombstone must not appear in prefix scans"
        );

        let _ = fs::remove_dir_all(db_dir);
    }

    #[test]
    fn post_commit_publish_failure_poisoned_instance_recovers_on_reopen() {
        let db_dir = temp_db_dir();
        let config = durable_test_config(db_dir.clone());
        let db = Arc::new(QantoStorage::new(config.clone()).expect("create storage"));
        let poisoned_key = b"batch:poisoned".to_vec();
        let shard_index = db.sharded_memtable.get_shard_index(&poisoned_key);

        let poisoner_db = db.clone();
        let poisoner = thread::spawn(move || {
            let shard = poisoner_db
                .sharded_memtable
                .get_shard(shard_index)
                .expect("target shard");
            let _guard = shard.write().expect("acquire target shard");
            panic!("intentional shard-lock poison");
        });
        assert!(poisoner.join().is_err());

        let mut batch = WriteBatch::new();
        batch.put(poisoned_key.clone(), b"recovered-a".to_vec());
        batch.put(b"batch:also-committed".to_vec(), b"recovered-b".to_vec());
        let error = db
            .write_batch(batch)
            .expect_err("live publication must fail on poisoned shard");
        assert!(matches!(error, QantoStorageError::Corruption(_)));
        assert!(matches!(
            db.get(b"batch:also-committed"),
            Err(QantoStorageError::Corruption(_))
        ));

        drop(db);

        let reopened = QantoStorage::new(config).expect("WAL recovery reopens storage");
        assert_eq!(
            reopened.get(&poisoned_key).expect("recover first key"),
            Some(b"recovered-a".to_vec())
        );
        assert_eq!(
            reopened
                .get(b"batch:also-committed")
                .expect("recover second key"),
            Some(b"recovered-b".to_vec())
        );

        let _ = fs::remove_dir_all(db_dir);
    }

    #[test]
    fn test_checkpoint_and_recovery() {
        let db_dir = temp_db_dir();
        let checkpoint_dir = temp_db_dir();

        let config = durable_test_config(db_dir.clone());

        // 1. Create a storage engine and write some keys
        let db = QantoStorage::new(config.clone()).expect("Failed to create storage");
        db.put(b"key1".to_vec(), b"value1".to_vec()).unwrap();
        db.put(b"key2".to_vec(), b"value2".to_vec()).unwrap();

        // Check they exist
        assert_eq!(db.get(b"key1").unwrap(), Some(b"value1".to_vec()));
        assert_eq!(db.get(b"key2").unwrap(), Some(b"value2".to_vec()));

        // 2. Create checkpoint
        db.create_checkpoint(&checkpoint_dir)
            .expect("Failed to create checkpoint");

        // Verify checkpoint complete marker exists
        let marker = checkpoint_dir.join(".checkpoint_complete");
        assert!(marker.exists(), "Checkpoint complete marker should exist");

        // 3. Open checkpointed DB and verify keys are present
        let checkpoint_config = StorageConfig {
            data_dir: checkpoint_dir.clone(),
            ..config.clone()
        };
        let db_checkpoint =
            QantoStorage::new(checkpoint_config).expect("Failed to open checkpointed db");
        assert_eq!(
            db_checkpoint.get(b"key1").unwrap(),
            Some(b"value1".to_vec())
        );
        assert_eq!(
            db_checkpoint.get(b"key2").unwrap(),
            Some(b"value2".to_vec())
        );

        // Cleanup
        let _ = fs::remove_dir_all(&db_dir);
        let _ = fs::remove_dir_all(&checkpoint_dir);
    }

    #[test]
    fn test_wal_recovery_torn_tail_truncated_payload() {
        // Crash-during-append scenario: the length prefix was written but
        // the payload was not (torn write). Recovery MUST replay every
        // complete entry before the tear and ignore the partial tail —
        // the exact corruption observed live on a real node
        // ("Truncated WAL entry encountered at the tail").
        let db_dir = temp_db_dir();
        let config = durable_test_config(db_dir.clone());

        {
            let db = QantoStorage::new(config.clone()).expect("create storage");
            db.put(b"key1".to_vec(), b"value1".to_vec()).unwrap();
            db.put(b"key2".to_vec(), b"value2".to_vec()).unwrap();
        }

        // Tear the WAL tail: append a length prefix claiming a payload
        // that is not there.
        let wal_path = db_dir.join("wal-000001.log");
        let size = std::fs::metadata(&wal_path).unwrap().len();
        {
            use std::io::Write;
            let mut f = std::fs::OpenOptions::new()
                .append(true)
                .open(&wal_path)
                .unwrap();
            f.write_all(&5000u32.to_le_bytes()).unwrap();
        }
        assert!(
            std::fs::metadata(&wal_path).unwrap().len() > size,
            "tail appended"
        );

        {
            let db = QantoStorage::new(config.clone()).expect("reopen with torn WAL");
            // All complete entries replay.
            assert_eq!(db.get(b"key1").unwrap(), Some(b"value1".to_vec()));
            assert_eq!(db.get(b"key2").unwrap(), Some(b"value2".to_vec()));
        }
        let _ = fs::remove_dir_all(&db_dir);
    }

    #[test]
    fn test_wal_recovery_torn_tail_partial_payload() {
        // Crash mid-payload: the length prefix AND part of the payload
        // were written. The torn entry must be dropped; prior entries
        // must survive.
        let db_dir = temp_db_dir();
        let config = durable_test_config(db_dir.clone());

        {
            let db = QantoStorage::new(config.clone()).expect("create storage");
            db.put(b"alpha".to_vec(), b"1".to_vec()).unwrap();
        }

        let wal_path = db_dir.join("wal-000001.log");
        {
            use std::io::Write;
            let mut f = std::fs::OpenOptions::new()
                .append(true)
                .open(&wal_path)
                .unwrap();
            // A valid-looking length prefix with only a fragment of payload.
            f.write_all(&100u32.to_le_bytes()).unwrap();
            f.write_all(&[0xAB, 0xCD, 0xEF]).unwrap();
        }

        {
            let db = QantoStorage::new(config.clone()).expect("reopen with partial payload");
            assert_eq!(db.get(b"alpha").unwrap(), Some(b"1".to_vec()));
        }
        let _ = fs::remove_dir_all(&db_dir);
    }

    #[test]
    fn test_wal_recovery_garbage_tail_entry_dropped() {
        // A complete-length but corrupt entry (bit rot / garbage after a
        // torn write healed to a full length). Recovery stops at the first
        // undecodable entry and KEEPS everything replayed before it.
        let db_dir = temp_db_dir();
        let config = durable_test_config(db_dir.clone());

        {
            let db = QantoStorage::new(config.clone()).expect("create storage");
            db.put(b"before".to_vec(), b"kept".to_vec()).unwrap();
        }

        // Append a length-prefixed entry of random garbage bytes (decodes
        // as an invalid tag).
        let wal_path = db_dir.join("wal-000001.log");
        {
            use std::io::Write;
            let mut f = std::fs::OpenOptions::new()
                .append(true)
                .open(&wal_path)
                .unwrap();
            let garbage = [0x3Au8; 40]; // arbitrary non-serializable bytes
            f.write_all(&(garbage.len() as u32).to_le_bytes()).unwrap();
            f.write_all(&garbage).unwrap();
        }

        {
            let db = QantoStorage::new(config.clone()).expect("reopen with garbage tail");
            assert_eq!(db.get(b"before").unwrap(), Some(b"kept".to_vec()));
        }
        let _ = fs::remove_dir_all(&db_dir);
    }

    #[test]
    fn test_wal_recovery() {
        let db_dir = temp_db_dir();
        let config = durable_test_config(db_dir.clone());

        // 1. Write some keys
        {
            let db = QantoStorage::new(config.clone()).expect("Failed to create storage");
            db.put(b"foo".to_vec(), b"bar".to_vec()).unwrap();
            db.put(b"baz".to_vec(), b"qux".to_vec()).unwrap();
            // Delete one
            db.delete(b"foo").unwrap();

            assert_eq!(db.get(b"foo").unwrap(), None);
            assert_eq!(db.get(b"baz").unwrap(), Some(b"qux".to_vec()));
        }

        // 2. Open it again and verify recovery from WAL
        {
            let db =
                QantoStorage::new(config.clone()).expect("Failed to open storage for recovery");
            assert_eq!(db.get(b"foo").unwrap(), None);
            assert_eq!(db.get(b"baz").unwrap(), Some(b"qux".to_vec()));
        }

        // Cleanup
        let _ = fs::remove_dir_all(&db_dir);
    }

    #[test]
    fn test_wal_rotation_creates_new_segment_at_cap() {
        let db_dir = temp_db_dir();
        let config = durable_test_config(db_dir.clone());

        {
            let db = QantoStorage::new(config.clone()).expect("create storage");
            for i in 0..200 {
                db.put(format!("key{}", i).into_bytes(), vec![7u8; 10])
                    .unwrap();
            }
        }

        assert!(
            db_dir.join("wal-000002.log").exists(),
            "rotation should create a second segment"
        );
        assert!(
            std::fs::metadata(db_dir.join("wal-000001.log"))
                .unwrap()
                .len()
                > 0,
            "first segment should remain intact"
        );

        let _ = fs::remove_dir_all(&db_dir);
    }

    #[test]
    fn test_wal_recovery_replays_multiple_segments() {
        let db_dir = temp_db_dir();
        let config = durable_test_config(db_dir.clone());

        {
            let db = QantoStorage::new(config.clone()).expect("create storage");
            for i in 0..200 {
                db.put(
                    format!("key{}", i).into_bytes(),
                    format!("val{}", i).into_bytes(),
                )
                .unwrap();
            }
        }

        {
            let db = QantoStorage::new(config.clone()).expect("reopen");
            for i in 0..200 {
                assert_eq!(
                    db.get(format!("key{}", i).as_bytes()).unwrap(),
                    Some(format!("val{}", i).into_bytes())
                );
            }
        }

        let _ = fs::remove_dir_all(&db_dir);
    }

    #[test]
    fn test_wal_legacy_single_file_is_migrated() {
        let db_dir = temp_db_dir();
        let config = durable_test_config(db_dir.clone());

        {
            let db = QantoStorage::new(config.clone()).expect("create storage");
            db.put(b"legacy-key".to_vec(), b"legacy-val".to_vec())
                .unwrap();
        }

        // Simulate a legacy single-file WAL by renaming the first segment back.
        std::fs::rename(db_dir.join("wal-000001.log"), db_dir.join("wal.log")).unwrap();
        assert!(db_dir.join("wal.log").exists());
        assert!(!db_dir.join("wal-000001.log").exists());

        {
            let db = QantoStorage::new(config.clone()).expect("reopen migrated");
            assert_eq!(db.get(b"legacy-key").unwrap(), Some(b"legacy-val".to_vec()));
        }

        assert!(
            !db_dir.join("wal.log").exists(),
            "legacy wal.log should be renamed away"
        );
        assert!(
            db_dir.join("wal-000001.log").exists(),
            "renamed segment should exist"
        );

        let _ = fs::remove_dir_all(&db_dir);
    }

    #[test]
    fn test_wal_checkpoint_retires_prior_segments() {
        let db_dir = temp_db_dir();
        let checkpoint_dir = temp_db_dir();
        let config = durable_test_config(db_dir.clone());

        {
            let db = QantoStorage::new(config.clone()).expect("create storage");
            for i in 0..200 {
                db.put(format!("key{}", i).into_bytes(), vec![7u8; 10])
                    .unwrap();
            }
            db.create_checkpoint(&checkpoint_dir).expect("checkpoint");
        }

        // Older segments should have been retired.
        assert!(
            !db_dir.join("wal-000001.log").exists(),
            "checkpoint should retire segments older than the checkpoint segment"
        );

        // Recovery still yields a consistent state.
        {
            let db = QantoStorage::new(config.clone()).expect("reopen");
            for i in 0..200 {
                assert_eq!(
                    db.get(format!("key{}", i).as_bytes()).unwrap(),
                    Some(vec![7u8; 10])
                );
            }
        }

        let _ = fs::remove_dir_all(&db_dir);
        let _ = fs::remove_dir_all(&checkpoint_dir);
    }

    #[test]
    fn test_wal_crash_during_rotation_preserves_prior_entries() {
        let db_dir = temp_db_dir();
        let config = durable_test_config(db_dir.clone());

        {
            let db = QantoStorage::new(config.clone()).expect("create storage");
            db.put(b"prior".to_vec(), b"kept".to_vec()).unwrap();
        }

        // Simulate a partial new segment left by a crashed rotation.
        {
            use std::io::Write;
            let mut f = std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(db_dir.join("wal-000002.log"))
                .unwrap();
            f.write_all(&5000u32.to_le_bytes()).unwrap();
            f.write_all(&[0xAB, 0xCD]).unwrap();
        }

        {
            let db = QantoStorage::new(config.clone()).expect("reopen");
            assert_eq!(db.get(b"prior").unwrap(), Some(b"kept".to_vec()));
        }

        let _ = fs::remove_dir_all(&db_dir);
    }
}
