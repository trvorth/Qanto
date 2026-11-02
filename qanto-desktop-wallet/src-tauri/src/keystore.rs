#![allow(clippy::mutex_atomic)]

use std::{
    path::PathBuf,
    sync::Arc,
    time::{Duration, Instant},
};

use aes_gcm::{
    aead::{Aead, KeyInit},
    Aes256Gcm, Key, Nonce,
};
use argon2::{Algorithm, Argon2, Params, Version};
use base64::Engine;
use my_blockchain::qanto_hash::qanto_hkdf;
use qanto_consensus_primitives::consensus_parameters::SchemaVersion;
use qanto_core::{
    protocol_identity::{
        account_address_v2, validate_account_address_v2, validator_id_v2, IDENTITY_VERSION_V2,
    },
    qanto_native_crypto::{QantoPQPrivateKey, QantoPQPublicKey},
};
use rand::{
    rngs::{OsRng, StdRng},
    RngCore, SeedableRng,
};
use serde::{Deserialize, Serialize};
use tauri::Manager;
use tokio::sync::Mutex;
use zeroize::{ZeroizeOnDrop, Zeroizing};

const WALLET_LOCK_TTL: Duration = Duration::from_secs(15 * 60);
const MAX_FAILED_UNLOCKS: u32 = 3;
const UNLOCK_LOCKOUT: Duration = Duration::from_secs(60 * 60);
const LEGACY_KEYSTORE_VERSION: u32 = 1;
const IDENTITY_V2_KEYSTORE_VERSION: u32 = 2;
pub(crate) const WALLET_NETWORK_CHAIN_ID: u32 = 1234;
const KDF_CONTEXT_SALT: &[u8] = b"qanto-wallet-seed-v1";
const DILITHIUM3_DERIVE_INFO: &[u8] = b"qanto-wallet-dilithium3-v1";
const KEY_BINDING_CHALLENGE: &[u8] = b"QANTO\0WALLET\0ML-DSA-65\0KEY-BINDING\0V2";

#[derive(Clone, Serialize, Deserialize)]
struct KeystoreFile {
    version: u32,
    kdf: KdfParams,
    aead: AeadParams,
    ciphertext_b64: String,
    /// Optional convenience credential: the same wallet payload encrypted
    /// under a 6-digit PIN. The password wrap above remains authoritative.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pin: Option<PinWrap>,
}

#[derive(Clone, Serialize, Deserialize)]
struct PinWrap {
    kdf: KdfParams,
    aead: AeadParams,
    ciphertext_b64: String,
}

#[derive(Clone, Serialize, Deserialize)]
struct KdfParams {
    algorithm: String,
    salt_b64: String,
    m_cost_kib: u32,
    t_cost: u32,
    p_cost: u32,
    key_len: u32,
}

#[derive(Clone, Serialize, Deserialize)]
struct AeadParams {
    algorithm: String,
    nonce_b64: String,
}

#[derive(Serialize, Deserialize, ZeroizeOnDrop)]
struct WalletSecretPayload {
    mnemonic: String,
    // Present only when retaining a schema-v1 identity for migration/recovery.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    ed25519_secret_key_b64: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    ed25519_public_key_b64: Option<String>,
    dilithium3_secret_key_b64: String,
    dilithium3_public_key_b64: String,
    #[zeroize(skip)]
    address: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[zeroize(skip)]
    identity_version: Option<u16>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[zeroize(skip)]
    network_chain_id: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[zeroize(skip)]
    validator_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[zeroize(skip)]
    legacy_ed25519_address: Option<String>,
}

#[derive(ZeroizeOnDrop)]
pub struct UnlockedWallet {
    #[zeroize(skip)]
    pub address: String,
    #[zeroize(skip)]
    pub validator_id: String,
    #[zeroize(skip)]
    pub identity_version: u16,
    #[zeroize(skip)]
    pub network_chain_id: u32,
    #[zeroize(skip)]
    pub dilithium3_public_key: Vec<u8>,
    pub dilithium3_secret_key: Vec<u8>,
    pub mnemonic: String,
}

#[derive(ZeroizeOnDrop)]
pub struct UnlockedKeyMaterial {
    #[zeroize(skip)]
    pub address: String,
    #[zeroize(skip)]
    pub validator_id: String,
    #[zeroize(skip)]
    pub identity_version: u16,
    #[zeroize(skip)]
    pub network_chain_id: u32,
    #[zeroize(skip)]
    pub dilithium3_public_key: Vec<u8>,
    pub dilithium3_secret_key: Vec<u8>,
}

struct ValidatedWalletPayload {
    payload: WalletSecretPayload,
    dilithium3_public_key: Vec<u8>,
    dilithium3_secret_key: Vec<u8>,
    migrated_from_legacy: bool,
}

pub struct WalletSessionState {
    inner: Arc<Mutex<WalletSessionInner>>,
}

struct WalletSessionInner {
    unlocked: Option<UnlockedWallet>,
    unlocked_until: Option<Instant>,
    failed_unlocks: u32,
    unlock_lockout_until: Option<Instant>,
}

impl Default for WalletSessionState {
    fn default() -> Self {
        Self {
            inner: Arc::new(Mutex::new(WalletSessionInner {
                unlocked: None,
                unlocked_until: None,
                failed_unlocks: 0,
                unlock_lockout_until: None,
            })),
        }
    }
}

impl Clone for WalletSessionState {
    fn clone(&self) -> Self {
        Self {
            inner: self.inner.clone(),
        }
    }
}

fn data_dir<R: tauri::Runtime>(app: &tauri::AppHandle<R>) -> Result<PathBuf, String> {
    if let Ok(override_dir) = std::env::var("QANTO_APP_DATA_DIR") {
        let trimmed = override_dir.trim();
        if !trimmed.is_empty() {
            return Ok(PathBuf::from(trimmed));
        }
    }
    app.path()
        .app_data_dir()
        .map_err(|e| format!("failed to resolve app data dir: {e}"))
}

pub fn keystore_path<R: tauri::Runtime>(app: &tauri::AppHandle<R>) -> Result<PathBuf, String> {
    let mut p = data_dir(app)?;
    p.push("qanto");
    p.push("keystore.json");
    Ok(p)
}

fn validate_password_strength(password: &str) -> Result<(), String> {
    let p = password;
    if p.len() < 8 {
        return Err("password too short: minimum 8 characters".to_string());
    }
    let has_letter = p.chars().any(|c| c.is_ascii_alphabetic());
    let has_digit = p.chars().any(|c| c.is_ascii_digit());
    let has_special = p.chars().any(|c| !c.is_ascii_alphanumeric());
    if !(has_letter && has_digit && has_special) {
        return Err("password must include letters, digits, and special characters".to_string());
    }
    Ok(())
}

fn argon2_params() -> Result<Params, String> {
    Params::new(64 * 1024, 3, 1, Some(32)).map_err(|e| format!("argon2 params invalid: {e}"))
}

/// A 6-digit PIN has far less entropy than a password, so its wrap uses a
/// deliberately higher Argon2id cost. Parameters are stored with the wrap and
/// re-used at unlock time.
fn argon2_pin_params() -> Result<Params, String> {
    Params::new(128 * 1024, 6, 1, Some(32)).map_err(|e| format!("argon2 pin params invalid: {e}"))
}

fn derive_key_with_params(password: &str, salt: &[u8], kdf: &KdfParams) -> Result<[u8; 32], String> {
    if kdf.key_len != 32 {
        return Err("unsupported KDF key length".to_string());
    }
    let params = Params::new(kdf.m_cost_kib, kdf.t_cost, kdf.p_cost, Some(32))
        .map_err(|e| format!("argon2 params invalid: {e}"))?;
    let argon2 = Argon2::new(Algorithm::Argon2id, Version::V0x13, params);
    let mut out = [0u8; 32];
    argon2
        .hash_password_into(password.as_bytes(), salt, &mut out)
        .map_err(|e| format!("argon2 derivation failed: {e}"))?;
    Ok(out)
}

fn derive_key(password: &str, salt: &[u8]) -> Result<[u8; 32], String> {
    let params = argon2_params()?;
    let argon2 = Argon2::new(Algorithm::Argon2id, Version::V0x13, params);
    let mut out = [0u8; 32];
    argon2
        .hash_password_into(password.as_bytes(), salt, &mut out)
        .map_err(|e| format!("argon2 derivation failed: {e}"))?;
    Ok(out)
}

fn aead_encrypt(key: &[u8; 32], plaintext: &[u8]) -> Result<(Vec<u8>, [u8; 12]), String> {
    let cipher = Aes256Gcm::new(Key::<Aes256Gcm>::from_slice(key));
    let mut nonce = [0u8; 12];
    OsRng.fill_bytes(&mut nonce);
    let ct = cipher
        .encrypt(Nonce::from_slice(&nonce), plaintext)
        .map_err(|_| "encryption failed".to_string())?;
    Ok((ct, nonce))
}

fn aead_decrypt(key: &[u8; 32], nonce: &[u8; 12], ciphertext: &[u8]) -> Result<Vec<u8>, String> {
    let cipher = Aes256Gcm::new(Key::<Aes256Gcm>::from_slice(key));
    cipher
        .decrypt(Nonce::from_slice(nonce), ciphertext)
        .map_err(|_| "invalid password or corrupted keystore".to_string())
}

fn base64_engine() -> base64::engine::general_purpose::GeneralPurpose {
    base64::engine::general_purpose::STANDARD
}

async fn read_keystore<R: tauri::Runtime>(
    app: &tauri::AppHandle<R>,
) -> Result<KeystoreFile, String> {
    let path = keystore_path(app)?;
    let bytes = tokio::fs::read(&path)
        .await
        .map_err(|e| format!("keystore read error: {e}"))?;
    serde_json::from_slice::<KeystoreFile>(&bytes).map_err(|e| format!("keystore parse error: {e}"))
}

async fn write_keystore<R: tauri::Runtime>(
    app: &tauri::AppHandle<R>,
    data: &KeystoreFile,
) -> Result<(), String> {
    let path = keystore_path(app)?;
    let dir = path
        .parent()
        .ok_or_else(|| "invalid keystore path".to_string())?;
    tokio::fs::create_dir_all(dir)
        .await
        .map_err(|e| format!("keystore dir create error: {e}"))?;
    let bytes =
        serde_json::to_vec_pretty(data).map_err(|e| format!("keystore serialize error: {e}"))?;
    tokio::fs::write(&path, bytes)
        .await
        .map_err(|e| format!("keystore write error: {e}"))?;
    Ok(())
}

fn decode_b64(s: &str) -> Result<Vec<u8>, String> {
    base64_engine()
        .decode(s)
        .map_err(|_| "invalid base64 in keystore".to_string())
}

fn encode_b64(bytes: &[u8]) -> String {
    base64_engine().encode(bytes)
}

fn hkdf_expand_seed(seed: &[u8], info: &[u8]) -> Result<[u8; 32], String> {
    let mut output = [0u8; 32];
    qanto_hkdf(Some(KDF_CONTEXT_SALT), seed, info, &mut output)
        .map_err(|_| "hkdf expansion failed".to_string())?;
    Ok(output)
}

fn is_supported_keystore_version(version: u32) -> bool {
    matches!(
        version,
        LEGACY_KEYSTORE_VERSION | IDENTITY_V2_KEYSTORE_VERSION
    )
}

fn validate_ml_dsa_keypair(secret_key: &[u8], public_key: &[u8]) -> Result<(), String> {
    let secret_key = QantoPQPrivateKey::from_bytes(secret_key)
        .map_err(|e| format!("invalid ML-DSA-65 secret key: {e}"))?;
    let public_key = QantoPQPublicKey::from_bytes(public_key)
        .map_err(|e| format!("invalid ML-DSA-65 public key: {e}"))?;
    let signature = secret_key
        .sign(KEY_BINDING_CHALLENGE)
        .map_err(|e| format!("invalid ML-DSA-65 secret key: {e}"))?;
    public_key
        .verify(KEY_BINDING_CHALLENGE, &signature)
        .map_err(|_| "ML-DSA-65 public/private key mismatch".to_string())
}

fn validate_legacy_ed25519_identity(payload: &WalletSecretPayload) -> Result<String, String> {
    let encoded_secret = payload
        .ed25519_secret_key_b64
        .as_deref()
        .ok_or_else(|| "legacy ed25519 secret key is missing".to_string())?;
    let encoded_public = payload
        .ed25519_public_key_b64
        .as_deref()
        .ok_or_else(|| "legacy ed25519 public key is missing".to_string())?;

    let ed_secret_bytes = Zeroizing::new(decode_b64(encoded_secret)?);
    if ed_secret_bytes.len() != 32 {
        return Err("invalid legacy ed25519 secret key length".to_string());
    }
    let mut ed_secret = Zeroizing::new([0u8; 32]);
    ed_secret.copy_from_slice(&ed_secret_bytes);

    let ed_public_bytes = decode_b64(encoded_public)?;
    if ed_public_bytes.len() != 32 {
        return Err("invalid legacy ed25519 public key length".to_string());
    }
    let mut ed_public = [0u8; 32];
    ed_public.copy_from_slice(&ed_public_bytes);

    let derived_ed_public = ed25519_dalek::SigningKey::from_bytes(&ed_secret)
        .verifying_key()
        .to_bytes();
    if derived_ed_public != ed_public {
        return Err("legacy ed25519 public/private key mismatch".to_string());
    }
    Ok(hex::encode(ed_public))
}

fn validate_wallet_payload(
    mut payload: WalletSecretPayload,
    keystore_version: u32,
) -> Result<ValidatedWalletPayload, String> {
    if !is_supported_keystore_version(keystore_version) {
        return Err("unsupported keystore version".to_string());
    }

    let pq_secret = Zeroizing::new(decode_b64(&payload.dilithium3_secret_key_b64)?);
    let pq_public = decode_b64(&payload.dilithium3_public_key_b64)?;
    validate_ml_dsa_keypair(&pq_secret, &pq_public)?;

    let expected_account = account_address_v2(WALLET_NETWORK_CHAIN_ID, &pq_public)
        .map_err(|e| format!("invalid wallet account identity: {e}"))?;
    let pq_public_bytes: &[u8; 1952] = (&pq_public[..])
        .try_into()
        .map_err(|_| "invalid public key length".to_string())?;
    let expected_validator = validator_id_v2(
        pq_public_bytes,
        WALLET_NETWORK_CHAIN_ID,
        SchemaVersion::Initial,
    );
    let expected_validator_str = expected_validator.to_string();

    let migrated_from_legacy = match keystore_version {
        LEGACY_KEYSTORE_VERSION => {
            let expected_legacy_address = validate_legacy_ed25519_identity(&payload)?;
            if payload.address != expected_legacy_address {
                return Err("legacy ed25519 address/key mismatch".to_string());
            }
            if payload.identity_version.is_some()
                || payload.network_chain_id.is_some()
                || payload.validator_id.is_some()
                || payload.legacy_ed25519_address.is_some()
            {
                return Err("legacy keystore contains inconsistent identity metadata".to_string());
            }

            payload.address = expected_account.clone();
            payload.identity_version = Some(IDENTITY_VERSION_V2);
            payload.network_chain_id = Some(WALLET_NETWORK_CHAIN_ID);
            payload.validator_id = Some(expected_validator_str.clone());
            payload.legacy_ed25519_address = Some(expected_legacy_address);
            true
        }
        IDENTITY_V2_KEYSTORE_VERSION => {
            if payload.identity_version != Some(IDENTITY_VERSION_V2) {
                return Err("wallet identity version mismatch".to_string());
            }
            if payload.network_chain_id != Some(WALLET_NETWORK_CHAIN_ID) {
                return Err("wallet network chain ID mismatch".to_string());
            }
            validate_account_address_v2(&payload.address, WALLET_NETWORK_CHAIN_ID, &pq_public)
                .map_err(|e| format!("wallet account address/key mismatch: {e}"))?;
            if payload.validator_id.as_deref() != Some(&expected_validator_str) {
                return Err("wallet validator ID/key mismatch".to_string());
            }
            match (
                payload.ed25519_secret_key_b64.as_ref(),
                payload.ed25519_public_key_b64.as_ref(),
                payload.legacy_ed25519_address.as_ref(),
            ) {
                (None, None, None) => {}
                (Some(_), Some(_), Some(declared_legacy_address)) => {
                    let expected_legacy_address = validate_legacy_ed25519_identity(&payload)?;
                    if declared_legacy_address != &expected_legacy_address {
                        return Err("legacy ed25519 migration identity mismatch".to_string());
                    }
                }
                _ => {
                    return Err("incomplete legacy ed25519 migration metadata".to_string());
                }
            }
            false
        }
        _ => return Err("unsupported keystore version".to_string()),
    };

    Ok(ValidatedWalletPayload {
        payload,
        dilithium3_public_key: pq_public,
        dilithium3_secret_key: pq_secret.to_vec(),
        migrated_from_legacy,
    })
}

pub(crate) fn validate_unlocked_identity(material: &UnlockedKeyMaterial) -> Result<(), String> {
    if material.identity_version != IDENTITY_VERSION_V2 {
        return Err("wallet identity version mismatch".to_string());
    }
    if material.network_chain_id != WALLET_NETWORK_CHAIN_ID {
        return Err("wallet network chain ID mismatch".to_string());
    }
    validate_ml_dsa_keypair(
        &material.dilithium3_secret_key,
        &material.dilithium3_public_key,
    )?;
    validate_account_address_v2(
        &material.address,
        material.network_chain_id,
        &material.dilithium3_public_key,
    )
    .map_err(|e| format!("wallet account address/key mismatch: {e}"))?;
    let pq_public_bytes: &[u8; 1952] = (&material.dilithium3_public_key[..])
        .try_into()
        .map_err(|_| "invalid public key length".to_string())?;
    let expected_validator = validator_id_v2(
        pq_public_bytes,
        material.network_chain_id,
        SchemaVersion::Initial,
    );
    let expected_validator_str = expected_validator.to_string();
    if material.validator_id != expected_validator_str {
        return Err("wallet validator ID/key mismatch".to_string());
    }
    Ok(())
}

fn build_wallet_payload(mnemonic: String) -> Result<WalletSecretPayload, String> {
    let mnemonic = bip39::Mnemonic::parse(mnemonic.trim())
        .map_err(|e| format!("mnemonic parse error: {e}"))?;
    let normalized_mnemonic = mnemonic.to_string();
    let seed = Zeroizing::new(mnemonic.to_seed(""));

    let dilithium_seed = Zeroizing::new(hkdf_expand_seed(seed.as_slice(), DILITHIUM3_DERIVE_INFO)?);

    let mut pq_rng = StdRng::from_seed(*dilithium_seed);
    let pq_sk = QantoPQPrivateKey::generate(&mut pq_rng);
    let pq_pk = pq_sk.public_key();

    let pq_secret_bytes = pq_sk.as_bytes().to_vec();
    let pq_public_bytes = pq_pk.as_bytes().to_vec();
    let address = account_address_v2(WALLET_NETWORK_CHAIN_ID, &pq_public_bytes)
        .map_err(|e| format!("wallet account identity derivation failed: {e}"))?;
    let pq_pubkey_bytes: &[u8; 1952] = (&pq_public_bytes[..])
        .try_into()
        .map_err(|_| "invalid public key length".to_string())?;
    let validator_id = validator_id_v2(
        pq_pubkey_bytes,
        WALLET_NETWORK_CHAIN_ID,
        SchemaVersion::Initial,
    );

    Ok(WalletSecretPayload {
        mnemonic: normalized_mnemonic,
        ed25519_secret_key_b64: None,
        ed25519_public_key_b64: None,
        dilithium3_secret_key_b64: encode_b64(&pq_secret_bytes),
        dilithium3_public_key_b64: encode_b64(&pq_public_bytes),
        address,
        identity_version: Some(IDENTITY_VERSION_V2),
        network_chain_id: Some(WALLET_NETWORK_CHAIN_ID),
        validator_id: Some(validator_id.to_string()),
        legacy_ed25519_address: None,
    })
}

fn generate_mnemonic() -> Result<String, String> {
    let mut entropy = [0u8; 32];
    OsRng.fill_bytes(&mut entropy);
    let m = bip39::Mnemonic::from_entropy(&entropy).map_err(|e| format!("mnemonic error: {e}"))?;
    Ok(m.to_string())
}

async fn load_validated_wallet_payload<R: tauri::Runtime>(
    app: &tauri::AppHandle<R>,
    password: &str,
) -> Result<ValidatedWalletPayload, String> {
    let file = read_keystore(app).await?;
    if !is_supported_keystore_version(file.version) {
        return Err("unsupported keystore version".to_string());
    }
    if file.kdf.algorithm != "argon2id" || file.aead.algorithm != "aes-256-gcm" {
        return Err("unsupported keystore cryptography".to_string());
    }

    let salt = decode_b64(&file.kdf.salt_b64)?;
    let nonce_bytes = decode_b64(&file.aead.nonce_b64)?;
    if nonce_bytes.len() != 12 {
        return Err("invalid keystore nonce".to_string());
    }
    let mut nonce = [0u8; 12];
    nonce.copy_from_slice(&nonce_bytes);

    let ciphertext = decode_b64(&file.ciphertext_b64)?;
    let key = Zeroizing::new(derive_key(password, &salt)?);
    let plaintext = Zeroizing::new(aead_decrypt(&key, &nonce, &ciphertext)?);
    let payload: WalletSecretPayload = serde_json::from_slice(&plaintext)
        .map_err(|_| "invalid password or corrupted keystore".to_string())?;
    let validated = validate_wallet_payload(payload, file.version)?;

    if validated.migrated_from_legacy {
        let serialized = Zeroizing::new(
            serde_json::to_vec(&validated.payload)
                .map_err(|e| format!("wallet migration serialize error: {e}"))?,
        );
        let (ciphertext, nonce) = aead_encrypt(&key, &serialized)?;
        let migrated_file = KeystoreFile {
            version: IDENTITY_V2_KEYSTORE_VERSION,
            kdf: file.kdf.clone(),
            aead: AeadParams {
                algorithm: "aes-256-gcm".to_string(),
                nonce_b64: encode_b64(&nonce),
            },
            ciphertext_b64: encode_b64(&ciphertext),
            pin: None,
        };
        write_keystore(app, &migrated_file).await?;
    }

    Ok(validated)
}

pub async fn has_wallet_impl<R: tauri::Runtime>(app: &tauri::AppHandle<R>) -> Result<bool, String> {
    let path = keystore_path(app)?;
    match tokio::fs::read(&path).await {
        Ok(bytes) => {
            let parsed = serde_json::from_slice::<KeystoreFile>(&bytes)
                .map_err(|e| format!("keystore parse error: {e}"))?;
            if !is_supported_keystore_version(parsed.version) {
                return Err("unsupported keystore version".to_string());
            }
            Ok(true)
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(format!("keystore access error: {e}")),
    }
}

/// Full onboarding/session status for the UI gate. Unlike `has_wallet`
/// (which errors on a corrupt file and leaves the caller guessing), this
/// never lies: a corrupt/unreadable keystore reports
/// `exists: true, corrupt: true` plus the path, so the onboarding flow can
/// tell the user exactly what it found instead of offering a "Create
/// Wallet" button that then fails.
#[derive(Debug, Clone, Serialize)]
pub struct WalletStatus {
    pub exists: bool,
    pub corrupt: bool,
    pub keystore_path: String,
    pub unlocked: bool,
    pub has_pin: bool,
    pub address: Option<String>,
    pub validator_id: Option<String>,
    pub network_chain_id: Option<u32>,
    pub unlocked_secs_remaining: Option<u64>,
    pub lockout_secs_remaining: Option<u64>,
    pub failed_unlocks: u32,
}

pub async fn wallet_status_impl<R: tauri::Runtime>(
    app: &tauri::AppHandle<R>,
    state: &WalletSessionState,
) -> Result<WalletStatus, String> {
    let path = keystore_path(app)?;
    let path_str = path.display().to_string();
    let (exists, corrupt, has_pin) = match tokio::fs::read(&path).await {
        Ok(bytes) => match serde_json::from_slice::<KeystoreFile>(&bytes) {
            Ok(parsed) if is_supported_keystore_version(parsed.version) => {
                (true, false, parsed.pin.is_some())
            }
            // Unsupported version is "corrupt" from onboarding's point of
            // view: neither create (refused, file exists) nor unlock
            // (refused, version) can proceed without external action.
            Ok(_) => (true, true, false),
            Err(_) => (true, true, false),
        },
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => (false, false, false),
        Err(e) => return Err(format!("keystore access error: {e}")),
    };

    let now = Instant::now();
    let mut inner = state.inner.lock().await;
    // Lazy expiry — same semantics as `get_key_material`.
    if let Some(until) = inner.unlocked_until {
        if now >= until {
            inner.unlocked = None;
            inner.unlocked_until = None;
        }
    }
    let unlocked_secs_remaining = inner
        .unlocked_until
        .map(|until| until.saturating_duration_since(now).as_secs());
    let lockout_secs_remaining = inner
        .unlock_lockout_until
        .filter(|until| *until > now)
        .map(|until| until.saturating_duration_since(now).as_secs());

    let (address, validator_id, network_chain_id) = match inner.unlocked.as_ref() {
        Some(unlocked) => (
            Some(unlocked.address.clone()),
            Some(unlocked.validator_id.clone()),
            Some(unlocked.network_chain_id),
        ),
        None => (None, None, None),
    };

    Ok(WalletStatus {
        exists,
        corrupt,
        keystore_path: path_str,
        unlocked: inner.unlocked.is_some(),
        has_pin,
        address,
        validator_id,
        network_chain_id,
        unlocked_secs_remaining,
        lockout_secs_remaining,
        failed_unlocks: inner.failed_unlocks,
    })
}

/// Explicit user lock: drops the in-memory key material immediately.
/// The failed-unlock counter is intentionally NOT reset (lockout discipline
/// is independent of an explicit lock).
pub async fn lock_wallet_impl(state: &WalletSessionState) {
    let mut inner = state.inner.lock().await;
    inner.unlocked = None;
    inner.unlocked_until = None;
}

/// Remove the wallet (and its local preferences) from this device.
///
/// Unlike restore, this is deliberately destructive: the recovery phrase is
/// the only way back. The current password is re-verified against the
/// keystore, and the caller must type `RESET`, so a stray click cannot wipe a
/// live wallet. The session is locked before the file disappears.
pub async fn factory_reset_impl<R: tauri::Runtime>(
    app: &tauri::AppHandle<R>,
    state: &WalletSessionState,
    password: &str,
    confirmation: &str,
) -> Result<(), String> {
    if confirmation.trim() != "RESET" {
        return Err("type RESET to confirm the factory reset".to_string());
    }
    load_validated_wallet_payload(app, password).await?;
    let path = keystore_path(app)?;
    tokio::fs::remove_file(&path)
        .await
        .map_err(|e| format!("cannot remove {}: {e}", path.display()))?;
    if let Some(dir) = path.parent() {
        let settings = dir.join("settings.json");
        if tokio::fs::try_exists(&settings).await.unwrap_or(false) {
            let _ = tokio::fs::remove_file(&settings).await;
        }
    }
    lock_wallet_impl(state).await;
    Ok(())
}

/// Corrupt-keystore escape hatch: renames the unreadable file aside
/// (`keystore.json.corrupt-<unix>` — evidence preserved, not destroyed) so
/// onboarding can proceed. Refuses to touch a healthy keystore.
pub async fn purge_corrupt_keystore_impl<R: tauri::Runtime>(
    app: &tauri::AppHandle<R>,
) -> Result<String, String> {
    let path = keystore_path(app)?;
    let bytes = tokio::fs::read(&path)
        .await
        .map_err(|e| format!("keystore access error: {e}"))?;
    let healthy = serde_json::from_slice::<KeystoreFile>(&bytes)
        .map(|parsed| is_supported_keystore_version(parsed.version))
        .unwrap_or(false);
    if healthy {
        return Err("keystore is healthy — refusing to purge".to_string());
    }
    let backup = path.with_extension(format!(
        "json.corrupt-{}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs()
    ));
    tokio::fs::rename(&path, &backup)
        .await
        .map_err(|e| format!("failed to move corrupt keystore aside: {e}"))?;
    Ok(backup.display().to_string())
}

pub async fn create_wallet_impl<R: tauri::Runtime>(
    app: &tauri::AppHandle<R>,
    password: &str,
) -> Result<String, String> {
    validate_password_strength(password)?;
    if has_wallet_impl(app).await? {
        return Err("wallet already exists".to_string());
    }

    let mnemonic = generate_mnemonic()?;
    let payload = build_wallet_payload(mnemonic)?;
    save_wallet_payload(app, &payload, password, None).await?;
    Ok(payload.address.clone())
}

/// Encrypt `payload` under `password` with a fresh salt/nonce and persist it.
/// Shared by create, restore-from-phrase and change-password so all three
/// paths produce byte-compatible keystores. `pin` carries an existing
/// quick-unlock wrap through a password change; create/restore pass `None`.
async fn save_wallet_payload<R: tauri::Runtime>(
    app: &tauri::AppHandle<R>,
    payload: &WalletSecretPayload,
    password: &str,
    pin: Option<PinWrap>,
) -> Result<(), String> {
    let payload_json = Zeroizing::new(
        serde_json::to_vec(payload).map_err(|e| format!("wallet payload serialize error: {e}"))?,
    );

    let mut salt = [0u8; 16];
    OsRng.fill_bytes(&mut salt);
    let salt_vec = salt.to_vec();

    let key = Zeroizing::new(derive_key(password, &salt_vec)?);
    let (ciphertext, nonce) = aead_encrypt(&key, &payload_json)?;

    let params = argon2_params()?;
    let kdf = KdfParams {
        algorithm: "argon2id".to_string(),
        salt_b64: encode_b64(&salt_vec),
        m_cost_kib: params.m_cost(),
        t_cost: params.t_cost(),
        p_cost: params.p_cost(),
        key_len: 32,
    };
    let aead = AeadParams {
        algorithm: "aes-256-gcm".to_string(),
        nonce_b64: encode_b64(&nonce),
    };

    let file = KeystoreFile {
        version: IDENTITY_V2_KEYSTORE_VERSION,
        kdf,
        aead,
        ciphertext_b64: encode_b64(&ciphertext),
        pin,
    };

    write_keystore(app, &file).await
}

/// Restore a wallet from a BIP-39 recovery phrase. `overwrite` must be set
/// when a keystore already exists (forgotten-password recovery): the new
/// keystore replaces the old one atomically. The recovery phrase is the only
/// way back, so callers must confirm with the user first.
pub async fn restore_wallet_impl<R: tauri::Runtime>(
    app: &tauri::AppHandle<R>,
    mnemonic: &str,
    password: &str,
    overwrite: bool,
) -> Result<String, String> {
    validate_password_strength(password)?;
    if has_wallet_impl(app).await? && !overwrite {
        return Err(
            "a wallet already exists; confirm that the recovery phrase replaces it".to_string(),
        );
    }
    let payload = build_wallet_payload(mnemonic.to_string())?;
    if overwrite {
        // Never destroy the previous keystore outright: keep a timestamped
        // copy next to it so a mistyped phrase cannot strand the old wallet.
        let path = keystore_path(app)?;
        if path.is_file() {
            let stamp = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_secs();
            let backup = path.with_file_name(format!("keystore.json.pre-restore-{stamp}"));
            std::fs::copy(&path, &backup)
                .map_err(|e| format!("cannot back up the existing keystore: {e}"))?;
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let _ = std::fs::set_permissions(&backup, std::fs::Permissions::from_mode(0o600));
            }
        }
    }
    save_wallet_payload(app, &payload, password, None).await?;
    Ok(payload.address.clone())
}

/// Re-encrypt the existing keystore under a new password. The old password
/// must decrypt the current file; the key material is unchanged.
pub async fn change_password_impl<R: tauri::Runtime>(
    app: &tauri::AppHandle<R>,
    current_password: &str,
    new_password: &str,
) -> Result<(), String> {
    validate_password_strength(new_password)?;
    if current_password == new_password {
        return Err("new password must differ from the current password".to_string());
    }
    let validated = load_validated_wallet_payload(app, current_password).await?;
    let existing_pin = match read_keystore(app).await {
        Ok(file) => file.pin,
        Err(_) => None,
    };
    save_wallet_payload(app, &validated.payload, new_password, existing_pin).await
}

fn validate_pin(pin: &str) -> Result<(), String> {
    if pin.len() != 6 || !pin.bytes().all(|byte| byte.is_ascii_digit()) {
        return Err("PIN must be exactly 6 digits".to_string());
    }
    let digits = pin.as_bytes();
    if digits.iter().all(|digit| *digit == digits[0]) {
        return Err("PIN is too easy to guess — avoid repeated digits".to_string());
    }
    let ascending = digits.windows(2).all(|pair| pair[1] == pair[0] + 1);
    let descending = digits.windows(2).all(|pair| pair[0] == pair[1] + 1);
    if ascending || descending {
        return Err("PIN is too easy to guess — avoid sequences".to_string());
    }
    Ok(())
}

/// Activate an unlocked session, reset the failed-attempt counter and schedule
/// the automatic expiry. Shared by password and PIN unlock paths.
async fn activate_unlocked_session(
    state: &WalletSessionState,
    unlocked: UnlockedWallet,
) -> String {
    let address = unlocked.address.clone();
    let mut inner = state.inner.lock().await;
    inner.unlocked = Some(unlocked);
    inner.unlocked_until = Some(Instant::now() + WALLET_LOCK_TTL);
    inner.failed_unlocks = 0;
    inner.unlock_lockout_until = None;

    let state_clone = state.clone();
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(WALLET_LOCK_TTL).await;
        let now = Instant::now();
        let mut inner = state_clone.inner.lock().await;
        if let Some(until) = inner.unlocked_until {
            if now >= until {
                inner.unlocked = None;
                inner.unlocked_until = None;
            }
        }
    });

    address
}

pub async fn pin_status_impl<R: tauri::Runtime>(
    app: &tauri::AppHandle<R>,
) -> Result<bool, String> {
    match read_keystore(app).await {
        Ok(file) => Ok(file.pin.is_some()),
        Err(message) if message.contains("No such file") || message.contains("not found") => {
            Ok(false)
        }
        Err(message) => Err(message),
    }
}

/// Store a 6-digit quick-unlock PIN. The current password must decrypt the
/// keystore first; the PIN gets its own salt and never replaces the password
/// wrap. Failed PIN attempts share the same lockout as password attempts.
pub async fn set_pin_impl<R: tauri::Runtime>(
    app: &tauri::AppHandle<R>,
    current_password: &str,
    pin: &str,
) -> Result<(), String> {
    validate_pin(pin)?;
    let validated = load_validated_wallet_payload(app, current_password).await?;
    let payload_json = Zeroizing::new(
        serde_json::to_vec(&validated.payload)
            .map_err(|e| format!("wallet payload serialize error: {e}"))?,
    );

    let mut salt = [0u8; 16];
    OsRng.fill_bytes(&mut salt);
    let salt_vec = salt.to_vec();
    let params = argon2_pin_params()?;
    let pin_kdf = KdfParams {
        algorithm: "argon2id".to_string(),
        salt_b64: encode_b64(&salt_vec),
        m_cost_kib: params.m_cost(),
        t_cost: params.t_cost(),
        p_cost: params.p_cost(),
        key_len: 32,
    };
    let key = Zeroizing::new(derive_key_with_params(pin, &salt_vec, &pin_kdf)?);
    let (ciphertext, nonce) = aead_encrypt(&key, &payload_json)?;

    let wrap = PinWrap {
        kdf: pin_kdf,
        aead: AeadParams {
            algorithm: "aes-256-gcm".to_string(),
            nonce_b64: encode_b64(&nonce),
        },
        ciphertext_b64: encode_b64(&ciphertext),
    };

    let mut file = read_keystore(app).await?;
    file.pin = Some(wrap);
    write_keystore(app, &file).await
}

pub async fn disable_pin_impl<R: tauri::Runtime>(
    app: &tauri::AppHandle<R>,
    current_password: &str,
) -> Result<(), String> {
    let _ = load_validated_wallet_payload(app, current_password).await?;
    let mut file = read_keystore(app).await?;
    file.pin = None;
    write_keystore(app, &file).await
}

pub async fn unlock_wallet_with_pin_impl(
    app: &tauri::AppHandle<impl tauri::Runtime>,
    state: &WalletSessionState,
    pin: &str,
) -> Result<String, String> {
    let now = Instant::now();
    {
        let inner = state.inner.lock().await;
        if let Some(until) = inner.unlock_lockout_until {
            if now < until {
                return Err(
                    "wallet unlock is temporarily locked due to failed attempts".to_string()
                );
            }
        }
    }

    let file = read_keystore(app).await?;
    let wrap = file
        .pin
        .as_ref()
        .ok_or_else(|| "no quick-unlock PIN is configured for this wallet".to_string())?;
    if wrap.kdf.algorithm != "argon2id" || wrap.aead.algorithm != "aes-256-gcm" {
        return Err("unsupported PIN cryptography".to_string());
    }
    let salt = decode_b64(&wrap.kdf.salt_b64)?;
    let nonce_bytes = decode_b64(&wrap.aead.nonce_b64)?;
    if nonce_bytes.len() != 12 {
        return Err("invalid PIN nonce".to_string());
    }
    let mut nonce = [0u8; 12];
    nonce.copy_from_slice(&nonce_bytes);

    let ciphertext = decode_b64(&wrap.ciphertext_b64)?;
    let key = Zeroizing::new(derive_key_with_params(pin, &salt, &wrap.kdf)?);
    let plaintext = Zeroizing::new(
        aead_decrypt(&key, &nonce, &ciphertext)
            .map_err(|_| "invalid PIN or corrupted keystore".to_string())?,
    );
    let payload: WalletSecretPayload = serde_json::from_slice(&plaintext)
        .map_err(|_| "invalid PIN or corrupted keystore".to_string())?;
    let validated = validate_wallet_payload(payload, file.version)?;
    let payload = &validated.payload;
    let validator_id = payload
        .validator_id
        .clone()
        .ok_or_else(|| "wallet validator identity is missing".to_string())?;

    let unlocked = UnlockedWallet {
        address: payload.address.clone(),
        validator_id,
        identity_version: payload
            .identity_version
            .ok_or_else(|| "wallet identity version is missing".to_string())?,
        network_chain_id: payload
            .network_chain_id
            .ok_or_else(|| "wallet network chain ID is missing".to_string())?,
        dilithium3_public_key: validated.dilithium3_public_key,
        dilithium3_secret_key: validated.dilithium3_secret_key,
        mnemonic: payload.mnemonic.clone(),
    };

    Ok(activate_unlocked_session(state, unlocked).await)
}

pub async fn unlock_wallet_impl(
    app: &tauri::AppHandle<impl tauri::Runtime>,
    state: &WalletSessionState,
    password: &str,
) -> Result<String, String> {
    let now = Instant::now();
    {
        let inner = state.inner.lock().await;
        if let Some(until) = inner.unlock_lockout_until {
            if now < until {
                return Err(
                    "wallet unlock is temporarily locked due to failed attempts".to_string()
                );
            }
        }
    }

    // Every explicit unlock decrypts and re-validates the persisted identity.
    // A cached session must never turn a wrong password into a successful unlock.
    let validated = load_validated_wallet_payload(app, password).await?;
    let payload = &validated.payload;
    let validator_id = payload
        .validator_id
        .clone()
        .ok_or_else(|| "wallet validator identity is missing".to_string())?;

    let unlocked = UnlockedWallet {
        address: payload.address.clone(),
        validator_id,
        identity_version: payload
            .identity_version
            .ok_or_else(|| "wallet identity version is missing".to_string())?,
        network_chain_id: payload
            .network_chain_id
            .ok_or_else(|| "wallet network chain ID is missing".to_string())?,
        dilithium3_public_key: validated.dilithium3_public_key,
        dilithium3_secret_key: validated.dilithium3_secret_key,
        mnemonic: payload.mnemonic.clone(),
    };

    Ok(activate_unlocked_session(state, unlocked).await)
}

pub async fn export_mnemonic_impl<R: tauri::Runtime>(
    app: &tauri::AppHandle<R>,
    password: &str,
) -> Result<String, String> {
    let validated = load_validated_wallet_payload(app, password).await?;
    Ok(validated.payload.mnemonic.clone())
}

pub async fn record_failed_unlock(state: &WalletSessionState) {
    let mut inner = state.inner.lock().await;
    inner.failed_unlocks = inner.failed_unlocks.saturating_add(1);
    if inner.failed_unlocks >= MAX_FAILED_UNLOCKS {
        inner.unlock_lockout_until = Some(Instant::now() + UNLOCK_LOCKOUT);
    }
}

pub async fn get_key_material(state: &WalletSessionState) -> Option<UnlockedKeyMaterial> {
    let now = Instant::now();
    let mut inner = state.inner.lock().await;
    if let Some(until) = inner.unlocked_until {
        if now >= until {
            inner.unlocked = None;
            inner.unlocked_until = None;
            return None;
        }
    }
    inner.unlocked.as_ref().map(|u| UnlockedKeyMaterial {
        address: u.address.clone(),
        validator_id: u.validator_id.clone(),
        identity_version: u.identity_version,
        network_chain_id: u.network_chain_id,
        dilithium3_public_key: u.dilithium3_public_key.clone(),
        dilithium3_secret_key: u.dilithium3_secret_key.clone(),
    })
}

/// E2E / design boot hook: with `QANTO_E2E_PASSWORD` set the app starts
/// unlocked; with `QANTO_E2E_AUTOCREATE=1` a throwaway wallet is created first
/// (address logged, testnet airdrop claimed). Intended for automated UI tests
/// and design runs against a temporary `QANTO_APP_DATA_DIR` — completely inert
/// unless those env vars are deliberately set.
pub fn e2e_boot_hook<R: tauri::Runtime + 'static>(app: &tauri::AppHandle<R>) {
    let Ok(password) = std::env::var("QANTO_E2E_PASSWORD") else {
        return;
    };
    if password.trim().is_empty() {
        return;
    }
    let autocreate = std::env::var("QANTO_E2E_AUTOCREATE").ok().as_deref() == Some("1");
    let handle = app.clone();
    tauri::async_runtime::spawn(async move {
        let state = handle.state::<WalletSessionState>();
        let path = match keystore_path(&handle) {
            Ok(path) => path,
            Err(err) => {
                eprintln!("[e2e] keystore path error: {err}");
                return;
            }
        };
        if !path.exists() && autocreate {
            match create_wallet_impl(&handle, &password).await {
                Ok(address) => {
                    println!("[e2e] created wallet {address}");
                    match crate::tx::claim_airdrop_impl(address).await {
                        Ok(resp) => println!("[e2e] airdrop: {} {:?}", resp.status, resp.tx_hash),
                        Err(err) => eprintln!("[e2e] airdrop failed: {err}"),
                    }
                }
                Err(err) => {
                    eprintln!("[e2e] autocreate failed: {err}");
                    return;
                }
            }
        }
        match unlock_wallet_impl(&handle, &state, &password).await {
            Ok(address) => println!("[e2e] unlocked {address}"),
            Err(err) => eprintln!("[e2e] unlock failed: {err}"),
        }
    });
}

#[cfg(test)]
static APP_DATA_ENV_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// Test-only accessor: env-touching tests (the keystore tests here AND the
/// wallet lifecycle test in tx.rs) must serialize on THIS SAME lock — two
/// different locks would still race on the process-global QANTO_APP_DATA_DIR.
/// Tokio Mutex: its guard IS Send, so it can be held across await points.
#[cfg(test)]
pub(crate) async fn test_app_data_env_lock() -> tokio::sync::MutexGuard<'static, ()> {
    APP_DATA_ENV_LOCK.lock().await
}

#[cfg(test)]
mod tests {
    use std::{ffi::OsString, path::PathBuf};

    #[cfg(feature = "pqcrypto-legacy")]
    use pqcrypto_dilithium::dilithium3;
    #[cfg(feature = "pqcrypto-legacy")]
    use pqcrypto_traits::sign::{PublicKey, SecretKey};
    use qanto_core::qanto_native_crypto::QANTO_PQ_PUBLIC_KEY_LENGTH;
    use tauri::test::mock_app;
    use zeroize::Zeroize;

    use super::*;

    const TEST_MNEMONIC: &str = "abandon abandon abandon abandon abandon abandon abandon abandon \
                                 abandon abandon abandon about";
    const TEST_PASSWORD: &str = "Qanto#IdentityV2";
    const LEGACY_ED25519_DERIVE_INFO: &[u8] = b"qanto-wallet-ed25519-v1";

    struct AppDataDirGuard {
        previous: Option<OsString>,
        root: PathBuf,
    }

    impl Drop for AppDataDirGuard {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.root);
            if let Some(previous) = self.previous.take() {
                std::env::set_var("QANTO_APP_DATA_DIR", previous);
            } else {
                std::env::remove_var("QANTO_APP_DATA_DIR");
            }
        }
    }

    fn use_isolated_app_data_dir() -> AppDataDirGuard {
        let root = std::env::temp_dir().join(format!("qanto-wallet-qip001-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let previous = std::env::var_os("QANTO_APP_DATA_DIR");
        std::env::set_var("QANTO_APP_DATA_DIR", &root);
        AppDataDirGuard { previous, root }
    }

    fn downgrade_payload_to_legacy(payload: &mut WalletSecretPayload) -> String {
        let mnemonic = bip39::Mnemonic::parse(&payload.mnemonic).expect("legacy mnemonic");
        let seed = Zeroizing::new(mnemonic.to_seed(""));
        let ed_secret = Zeroizing::new(
            hkdf_expand_seed(seed.as_slice(), LEGACY_ED25519_DERIVE_INFO)
                .expect("legacy ed25519 seed"),
        );
        let ed_public = ed25519_dalek::SigningKey::from_bytes(&ed_secret)
            .verifying_key()
            .to_bytes();
        let legacy_address = hex::encode(ed_public);

        payload.ed25519_secret_key_b64 = Some(encode_b64(ed_secret.as_slice()));
        payload.ed25519_public_key_b64 = Some(encode_b64(&ed_public));
        payload.address = legacy_address.clone();
        payload.identity_version = None;
        payload.network_chain_id = None;
        payload.validator_id = None;
        payload.legacy_ed25519_address = None;
        legacy_address
    }

    #[test]
    fn deterministic_mnemonic_derivation_is_stable() {
        let first = build_wallet_payload(TEST_MNEMONIC.to_string()).expect("first payload");
        let second = build_wallet_payload(TEST_MNEMONIC.to_string()).expect("second payload");

        assert_eq!(first.mnemonic, second.mnemonic);
        assert_eq!(first.address, second.address);
        assert!(first.ed25519_secret_key_b64.is_none());
        assert!(first.ed25519_public_key_b64.is_none());
        assert_eq!(
            first.dilithium3_secret_key_b64,
            second.dilithium3_secret_key_b64
        );
        assert_eq!(
            first.dilithium3_public_key_b64,
            second.dilithium3_public_key_b64
        );
        assert_eq!(first.identity_version, Some(IDENTITY_VERSION_V2));
        assert_eq!(first.network_chain_id, Some(WALLET_NETWORK_CHAIN_ID));
        assert_eq!(first.validator_id, second.validator_id);
        assert!(first.legacy_ed25519_address.is_none());

        let public_key = decode_b64(&first.dilithium3_public_key_b64).expect("public key");
        validate_account_address_v2(&first.address, WALLET_NETWORK_CHAIN_ID, &public_key)
            .expect("address must be bound to the stored ML-DSA public key");
    }

    #[test]
    fn wallet_protocol_identity_defaults_match_golden_vectors() {
        let public_key = [7u8; QANTO_PQ_PUBLIC_KEY_LENGTH];

        assert_eq!(
            account_address_v2(WALLET_NETWORK_CHAIN_ID, &public_key).expect("account identity"),
            "928b305984b4618c8f9fb8bb89e233f2b6a36e7aedc70bfd489f8e5f7621c0f0"
        );
        assert_eq!(
            validator_id_v2(
                &public_key,
                WALLET_NETWORK_CHAIN_ID,
                qanto_consensus_primitives::consensus_parameters::SchemaVersion::Initial
            )
            .to_string(),
            "d93628cf852cf07c1d34c394e96404c0f9048aa818aec1fdf8695b2e67d79df1"
        );
    }

    #[test]
    fn legacy_payload_migrates_without_replacing_ml_dsa_key() {
        let mut payload = build_wallet_payload(TEST_MNEMONIC.to_string()).expect("payload");
        let original_public_key_b64 = payload.dilithium3_public_key_b64.clone();
        let legacy_address = downgrade_payload_to_legacy(&mut payload);

        let migrated = validate_wallet_payload(payload, LEGACY_KEYSTORE_VERSION)
            .expect("legacy payload should migrate");
        assert!(migrated.migrated_from_legacy);
        assert_eq!(
            migrated.payload.dilithium3_public_key_b64,
            original_public_key_b64
        );
        assert_eq!(
            migrated.payload.legacy_ed25519_address.as_deref(),
            Some(legacy_address.as_str())
        );
        assert_eq!(migrated.payload.identity_version, Some(IDENTITY_VERSION_V2));
        assert_eq!(
            migrated.payload.network_chain_id,
            Some(WALLET_NETWORK_CHAIN_ID)
        );
        validate_account_address_v2(
            &migrated.payload.address,
            WALLET_NETWORK_CHAIN_ID,
            &migrated.dilithium3_public_key,
        )
        .expect("migrated account identity");
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn encrypted_legacy_wallet_migrates_and_cached_unlock_still_fails_closed() {
        // Hold the env lock for the WHOLE body: QANTO_APP_DATA_DIR is
        // process-global, and releasing it after use_isolated_app_data_dir()
        // lets the tx.rs lifecycle test flip the var mid-flight, pointing
        // read_keystore at a foreign keystore (decrypt then fails on a
        // different salt). Releasing before test end is a race, not safety.
        let _env_lock = APP_DATA_ENV_LOCK.lock().await;
        let _data_dir = use_isolated_app_data_dir();
        let app = mock_app();
        let app_handle = app.handle();

        let created_address = create_wallet_impl(app_handle, TEST_PASSWORD)
            .await
            .expect("create identity-v2 wallet");
        let created_file = read_keystore(app_handle).await.expect("created keystore");
        assert_eq!(created_file.version, IDENTITY_V2_KEYSTORE_VERSION);

        let salt = decode_b64(&created_file.kdf.salt_b64).expect("KDF salt");
        let key = Zeroizing::new(derive_key(TEST_PASSWORD, &salt).expect("keystore key"));
        let decrypt_payload = |file: &KeystoreFile| -> WalletSecretPayload {
            let nonce_bytes = decode_b64(&file.aead.nonce_b64).expect("AEAD nonce");
            let nonce: [u8; 12] = nonce_bytes.try_into().expect("12-byte AEAD nonce");
            let ciphertext = decode_b64(&file.ciphertext_b64).expect("ciphertext");
            let plaintext = Zeroizing::new(
                aead_decrypt(&key, &nonce, &ciphertext).expect("decrypt test keystore"),
            );
            serde_json::from_slice(&plaintext).expect("wallet payload")
        };

        let mut legacy_payload = decrypt_payload(&created_file);
        assert!(legacy_payload.ed25519_secret_key_b64.is_none());
        assert!(legacy_payload.ed25519_public_key_b64.is_none());
        assert!(legacy_payload.legacy_ed25519_address.is_none());
        let original_ml_dsa_public_key = legacy_payload.dilithium3_public_key_b64.clone();
        downgrade_payload_to_legacy(&mut legacy_payload);

        let serialized_legacy =
            Zeroizing::new(serde_json::to_vec(&legacy_payload).expect("legacy payload JSON"));
        let (legacy_ciphertext, legacy_nonce) =
            aead_encrypt(&key, &serialized_legacy).expect("legacy payload encryption");
        let legacy_nonce_b64 = encode_b64(&legacy_nonce);
        let legacy_file = KeystoreFile {
            version: LEGACY_KEYSTORE_VERSION,
            kdf: created_file.kdf.clone(),
            aead: AeadParams {
                algorithm: "aes-256-gcm".to_string(),
                nonce_b64: legacy_nonce_b64.clone(),
            },
            ciphertext_b64: encode_b64(&legacy_ciphertext),
            pin: None,
        };
        write_keystore(app_handle, &legacy_file)
            .await
            .expect("write legacy keystore fixture");

        let session = WalletSessionState::default();
        let migrated_address = unlock_wallet_impl(app_handle, &session, TEST_PASSWORD)
            .await
            .expect("unlock and migrate legacy wallet");
        assert_eq!(migrated_address, created_address);

        let wrong_password_error = unlock_wallet_impl(app_handle, &session, "Wrong#Password123")
            .await
            .expect_err("cached session must not bypass password verification");
        assert!(wrong_password_error.contains("invalid password or corrupted keystore"));

        let migrated_file = read_keystore(app_handle).await.expect("migrated keystore");
        assert_eq!(migrated_file.version, IDENTITY_V2_KEYSTORE_VERSION);
        assert_ne!(migrated_file.aead.nonce_b64, legacy_nonce_b64);
        let mut migrated_payload = decrypt_payload(&migrated_file);
        assert_eq!(
            migrated_payload.dilithium3_public_key_b64,
            original_ml_dsa_public_key
        );
        assert_eq!(migrated_payload.identity_version, Some(IDENTITY_VERSION_V2));
        assert_eq!(
            migrated_payload.network_chain_id,
            Some(WALLET_NETWORK_CHAIN_ID)
        );

        migrated_payload.address = "0".repeat(64);
        let serialized_tampered =
            Zeroizing::new(serde_json::to_vec(&migrated_payload).expect("tampered payload JSON"));
        let (tampered_ciphertext, tampered_nonce) =
            aead_encrypt(&key, &serialized_tampered).expect("tampered payload encryption");
        let tampered_file = KeystoreFile {
            version: IDENTITY_V2_KEYSTORE_VERSION,
            kdf: migrated_file.kdf,
            aead: AeadParams {
                algorithm: "aes-256-gcm".to_string(),
                nonce_b64: encode_b64(&tampered_nonce),
            },
            ciphertext_b64: encode_b64(&tampered_ciphertext),
            pin: None,
        };
        write_keystore(app_handle, &tampered_file)
            .await
            .expect("write tampered keystore");

        let tamper_error = unlock_wallet_impl(app_handle, &session, TEST_PASSWORD)
            .await
            .expect_err("cached session must not bypass identity validation");
        assert!(tamper_error.contains("account address/key mismatch"));
    }

    #[test]
    fn identity_v2_validation_rejects_address_and_key_tampering() {
        let mut address_tampered =
            build_wallet_payload(TEST_MNEMONIC.to_string()).expect("address payload");
        address_tampered.address = "0".repeat(64);
        let address_error = validate_wallet_payload(address_tampered, IDENTITY_V2_KEYSTORE_VERSION)
            .err()
            .expect("tampered address must fail");
        assert!(address_error.contains("account address/key mismatch"));

        let mut key_tampered =
            build_wallet_payload(TEST_MNEMONIC.to_string()).expect("key payload");
        let mut public_key =
            decode_b64(&key_tampered.dilithium3_public_key_b64).expect("public key");
        public_key[0] ^= 1;
        key_tampered.dilithium3_public_key_b64 = encode_b64(&public_key);
        let key_error = validate_wallet_payload(key_tampered, IDENTITY_V2_KEYSTORE_VERSION)
            .err()
            .expect("tampered public key must fail");
        assert!(key_error.contains("public/private key mismatch"));

        let mut secret_tampered =
            build_wallet_payload(TEST_MNEMONIC.to_string()).expect("secret payload");
        let mut secret_key =
            decode_b64(&secret_tampered.dilithium3_secret_key_b64).expect("secret key");
        secret_key[0] ^= 1;
        secret_tampered.dilithium3_secret_key_b64 = encode_b64(&secret_key);
        secret_key.zeroize();
        let secret_error = validate_wallet_payload(secret_tampered, IDENTITY_V2_KEYSTORE_VERSION)
            .err()
            .expect("tampered private key must fail");
        assert!(
            secret_error.contains("secret key")
                || secret_error.contains("public/private key mismatch")
        );

        let mut metadata_tampered =
            build_wallet_payload(TEST_MNEMONIC.to_string()).expect("metadata payload");
        metadata_tampered.network_chain_id = Some(WALLET_NETWORK_CHAIN_ID + 1);
        let metadata_error =
            validate_wallet_payload(metadata_tampered, IDENTITY_V2_KEYSTORE_VERSION)
                .err()
                .expect("tampered chain ID must fail");
        assert!(metadata_error.contains("network chain ID mismatch"));
    }

    #[test]
    fn different_mnemonics_produce_distinct_keys() {
        let first = build_wallet_payload(TEST_MNEMONIC.to_string()).expect("first payload");
        let second = build_wallet_payload(
            "legal winner thank year wave sausage worth useful legal winner thank yellow"
                .to_string(),
        )
        .expect("second payload");

        assert_ne!(first.address, second.address);
        assert_ne!(
            first.dilithium3_secret_key_b64,
            second.dilithium3_secret_key_b64
        );
    }

    #[cfg(feature = "pqcrypto-legacy")]
    #[test]
    fn derived_dilithium_keys_work_with_standard_verifier() {
        let payload = build_wallet_payload(TEST_MNEMONIC.to_string()).expect("payload");
        let public_key_bytes = decode_b64(&payload.dilithium3_public_key_b64).expect("public key");
        let secret_key_bytes = decode_b64(&payload.dilithium3_secret_key_b64).expect("secret key");

        let public_key =
            dilithium3::PublicKey::from_bytes(&public_key_bytes).expect("standard public key");
        let secret_key =
            dilithium3::SecretKey::from_bytes(&secret_key_bytes).expect("standard secret key");

        let message = b"qanto-wallet-deterministic-dilithium3";
        let signature = dilithium3::detached_sign(message, &secret_key);

        dilithium3::verify_detached_signature(&signature, message, &public_key)
            .expect("standard dilithium3 verification");
    }

    /// The onboarding gate depends on `wallet_status` telling the truth for
    /// every keystore condition: absent, corrupt, healthy-locked,
    /// healthy-unlocked, and explicitly locked. `has_wallet` (the old
    /// surface) errored on corrupt files, which the UI misread as "no
    /// wallet" — then "Create Wallet" failed. This test pins the honest
    /// behavior end to end.
    #[tokio::test(flavor = "multi_thread")]
    async fn wallet_status_reports_missing_corrupt_locked_and_unlocked() {
        let _env_lock = APP_DATA_ENV_LOCK.lock().await;
        let _data_dir = use_isolated_app_data_dir();
        let app = mock_app();
        let app_handle = app.handle();
        let session = WalletSessionState::default();

        // 1. No keystore at all.
        let missing = wallet_status_impl(app_handle, &session)
            .await
            .expect("status without keystore");
        assert!(!missing.exists);
        assert!(!missing.corrupt);
        assert!(!missing.unlocked);
        assert!(missing.address.is_none());

        // 2. Corrupt keystore: exists + corrupt, never a false "healthy" or
        //    a hard error.
        let path = keystore_path(app_handle).expect("keystore path");
        tokio::fs::create_dir_all(path.parent().expect("keystore parent"))
            .await
            .expect("create data dir");
        tokio::fs::write(&path, b"{ this is not a keystore }")
            .await
            .expect("write corrupt fixture");
        let corrupt = wallet_status_impl(app_handle, &session)
            .await
            .expect("status with corrupt keystore");
        assert!(corrupt.exists);
        assert!(corrupt.corrupt);
        assert!(!corrupt.unlocked);

        // 2a. Corrupt file is purged by RENAMING (evidence preserved).
        let purge_corrupt = purge_corrupt_keystore_impl(app_handle)
            .await
            .expect("corrupt file must be purgeable");
        assert!(
            std::path::Path::new(&purge_corrupt).exists(),
            "purge must leave a backup file behind: {purge_corrupt}"
        );

        let after_purge = wallet_status_impl(app_handle, &session)
            .await
            .expect("status after purge");
        assert!(!after_purge.exists, "purge must clear the corrupt keystore");

        // 3. Create → healthy but locked (session empty).
        let address = create_wallet_impl(app_handle, TEST_PASSWORD)
            .await
            .expect("create wallet");
        let healthy_locked = wallet_status_impl(app_handle, &session)
            .await
            .expect("status healthy locked");
        assert!(healthy_locked.exists);
        assert!(!healthy_locked.corrupt);
        assert!(!healthy_locked.unlocked);
        assert!(healthy_locked.address.is_none());
        assert!(healthy_locked.unlocked_secs_remaining.is_none());

        // 3a. Purge refuses to touch the healthy keystore.
        let purge_healthy = purge_corrupt_keystore_impl(app_handle).await;
        assert!(purge_healthy.is_err(), "healthy keystore must be protected");

        // 4. Unlock → status exposes address + TTL countdown.
        let unlocked_address = unlock_wallet_impl(app_handle, &session, TEST_PASSWORD)
            .await
            .expect("unlock wallet");
        assert_eq!(unlocked_address, address);
        let unlocked = wallet_status_impl(app_handle, &session)
            .await
            .expect("status unlocked");
        assert!(unlocked.unlocked);
        assert_eq!(unlocked.address.as_deref(), Some(address.as_str()));
        assert_eq!(unlocked.network_chain_id, Some(WALLET_NETWORK_CHAIN_ID));
        let ttl = unlocked
            .unlocked_secs_remaining
            .expect("TTL must be exposed while unlocked");
        assert!(ttl > 14 * 60, "TTL should be near the 15-minute window");

        // 5. Explicit lock → locked again, failed-unlock counter untouched.
        lock_wallet_impl(&session).await;
        let relocked = wallet_status_impl(app_handle, &session)
            .await
            .expect("status after lock");
        assert!(!relocked.unlocked);
        assert!(relocked.address.is_none());
        assert_eq!(relocked.failed_unlocks, 0);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn pin_unlock_survives_password_change_and_removal_is_verified() {
        let _env_lock = APP_DATA_ENV_LOCK.lock().await;
        let _data_dir = use_isolated_app_data_dir();
        let app = mock_app();
        let app_handle = app.handle();
        let session = WalletSessionState::default();

        let address = create_wallet_impl(app_handle, TEST_PASSWORD)
            .await
            .expect("create wallet");
        assert!(!pin_status_impl(app_handle).await.expect("pin status"));

        set_pin_impl(app_handle, TEST_PASSWORD, "111111")
            .await
            .expect_err("trivial PINs are refused");
        set_pin_impl(app_handle, TEST_PASSWORD, "482913")
            .await
            .expect("set pin");
        assert!(pin_status_impl(app_handle).await.expect("pin status"));
        assert!(
            wallet_status_impl(app_handle, &session)
                .await
                .expect("status")
                .has_pin
        );

        let unlocked = unlock_wallet_with_pin_impl(app_handle, &session, "482913")
            .await
            .expect("pin unlock");
        assert_eq!(unlocked, address);
        lock_wallet_impl(&session).await;
        unlock_wallet_with_pin_impl(app_handle, &session, "999999")
            .await
            .expect_err("wrong PIN must fail");

        // Changing the password re-wraps only the password envelope; the PIN
        // wrap must keep working against the unchanged payload.
        change_password_impl(app_handle, TEST_PASSWORD, "New#Password456")
            .await
            .expect("change password");
        lock_wallet_impl(&session).await;
        let after_change = unlock_wallet_with_pin_impl(app_handle, &session, "482913")
            .await
            .expect("pin unlock after password change");
        assert_eq!(after_change, address);

        disable_pin_impl(app_handle, "New#Password456")
            .await
            .expect("remove pin");
        assert!(!pin_status_impl(app_handle).await.expect("pin status"));
        lock_wallet_impl(&session).await;
        unlock_wallet_with_pin_impl(app_handle, &session, "482913")
            .await
            .expect_err("PIN must be gone after removal");
    }
}
