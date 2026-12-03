//! Signed read-only baseline snapshots.
//!
//! A bundle is gzip-compressed JSON containing `{manifest, records, signature}`.
//! The Ed25519 signature covers the RFC 8785 canonical JSON of
//! `{manifest, records}`. Verification is offline and does not contact a node.

use std::io::{Read, Write};

use flate2::Compression;
use flate2::read::GzDecoder;
use flate2::write::GzEncoder;
use ring::rand::SystemRandom;
use ring::signature::{ED25519, Ed25519KeyPair, KeyPair, UnparsedPublicKey};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use thiserror::Error;
use zeroize::Zeroizing;

use crate::ids;
use crate::jcs;
use crate::time;

/// Maximum accepted compressed bundle size.
pub const MAX_BUNDLE_BYTES: usize = 8 * 1024 * 1024;
/// Maximum accepted decompressed JSON size.
pub const MAX_DECOMPRESSED_BYTES: usize = 32 * 1024 * 1024;
/// Snapshot schema version supported by this build.
pub const SNAPSHOT_SCHEMA_VERSION: u32 = 1;
/// Default manifest lifetime.
pub const DEFAULT_LIFETIME_SECS: u64 = 30 * 24 * 60 * 60;

/// Errors from signing or verifying a snapshot.
#[derive(Debug, Error)]
pub enum SnapshotError {
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),

    #[error("snapshot JSON is invalid: {0}")]
    Json(#[from] serde_json::Error),

    #[error("snapshot canonicalization failed: {0}")]
    Canonical(#[from] jcs::JcsError),

    #[error("snapshot signing or verification failed")]
    Crypto,

    #[error("snapshot bundle exceeds the compressed or decompressed size limit")]
    TooLarge,

    #[error("snapshot bundle is invalid: {0}")]
    Invalid(&'static str),

    #[error("snapshot key {0} is not in the pinned registry")]
    UnknownKey(String),

    #[error("snapshot key {0} is revoked")]
    RevokedKey(String),

    #[error("snapshot expired at {0}")]
    Expired(String),

    #[error("snapshot issue time {0} is in the future")]
    NotYetValid(String),

    #[error("snapshot version {found} is not newer than active version {active}")]
    Rollback { found: i64, active: i64 },

    #[error("delta base version {expected} does not match active version {actual}")]
    DeltaBase { expected: i64, actual: i64 },

    #[error("snapshot download failed: {0}")]
    Fetch(String),
}

/// How a bundle relates to the active snapshot.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum SnapshotKind {
    #[default]
    Full,
    Delta,
}

impl SnapshotKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Full => "full",
            Self::Delta => "delta",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "full" => Some(Self::Full),
            "delta" => Some(Self::Delta),
            _ => None,
        }
    }
}

fn is_full(kind: &SnapshotKind) -> bool {
    *kind == SnapshotKind::Full
}

/// Per-record delta operation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum SnapshotOperation {
    #[default]
    Upsert,
    Delete,
}

fn is_upsert(operation: &SnapshotOperation) -> bool {
    *operation == SnapshotOperation::Upsert
}

/// Manifest covered by the signature.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SnapshotManifest {
    pub schema_version: u32,
    pub snapshot_id: String,
    pub key_id: String,
    pub version: i64,
    pub issued_at: String,
    pub expires_at: String,
    pub record_count: usize,
    #[serde(default, skip_serializing_if = "is_full")]
    pub kind: SnapshotKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base_version: Option<i64>,
}

/// One read-only baseline or delta record.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SnapshotRecord {
    pub record_id: String,
    #[serde(rename = "type")]
    pub record_type: String,
    pub key: String,
    pub data: Value,
    #[serde(default, skip_serializing_if = "is_upsert")]
    pub operation: SnapshotOperation,
}

/// Signed bundle envelope.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SnapshotBundle {
    pub manifest: SnapshotManifest,
    pub records: Vec<SnapshotRecord>,
    pub signature: String,
}

/// A verified bundle ready to apply.
#[derive(Debug, Clone)]
pub struct VerifiedSnapshot {
    pub manifest: SnapshotManifest,
    pub records: Vec<SnapshotRecord>,
    pub signature: String,
    pub bundle_sha256: String,
}

/// Pinned curator public keys.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct KeyRegistry {
    #[serde(default)]
    pub keys: Vec<RegistryKey>,
}

/// One pinned key.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RegistryKey {
    pub key_id: String,
    pub public_key: String,
    #[serde(default)]
    pub revoked: bool,
}

impl KeyRegistry {
    pub fn from_json(bytes: &[u8]) -> Result<Self, SnapshotError> {
        let registry: Self = serde_json::from_slice(bytes)?;
        for key in &registry.keys {
            if key.key_id.is_empty() {
                return Err(SnapshotError::Invalid("registry key id is empty"));
            }
            let public = hex::decode(&key.public_key)
                .map_err(|_| SnapshotError::Invalid("registry public key is not hex"))?;
            if public.len() != 32 {
                return Err(SnapshotError::Invalid(
                    "registry public key must be 32 bytes",
                ));
            }
        }
        Ok(registry)
    }

    pub fn key(&self, key_id: &str) -> Option<&RegistryKey> {
        self.keys.iter().find(|key| key.key_id == key_id)
    }
}

/// Generate an Ed25519 key pair. Returns PKCS#8 bytes and the public key hex.
pub fn generate_keypair() -> Result<(Zeroizing<Vec<u8>>, String), SnapshotError> {
    let rng = SystemRandom::new();
    let pkcs8 = Ed25519KeyPair::generate_pkcs8(&rng).map_err(|_| SnapshotError::Crypto)?;
    let pair = Ed25519KeyPair::from_pkcs8(pkcs8.as_ref()).map_err(|_| SnapshotError::Crypto)?;
    Ok((
        Zeroizing::new(pkcs8.as_ref().to_vec()),
        hex::encode(pair.public_key().as_ref()),
    ))
}

/// Load a PKCS#8 Ed25519 signing key.
pub fn load_keypair(pkcs8: &[u8]) -> Result<Ed25519KeyPair, SnapshotError> {
    Ed25519KeyPair::from_pkcs8(pkcs8).map_err(|_| SnapshotError::Crypto)
}

/// Sign and compress a full snapshot bundle.
pub fn sign_bundle(
    key_pair: &Ed25519KeyPair,
    key_id: &str,
    version: i64,
    records: Vec<SnapshotRecord>,
    issued_at: Option<String>,
    expires_at: Option<String>,
) -> Result<Vec<u8>, SnapshotError> {
    sign_bundle_with_options(
        key_pair,
        key_id,
        version,
        SnapshotKind::Full,
        None,
        records,
        issued_at,
        expires_at,
    )
}

/// Sign and compress a full or delta bundle.
#[allow(clippy::too_many_arguments)]
pub fn sign_bundle_with_options(
    key_pair: &Ed25519KeyPair,
    key_id: &str,
    version: i64,
    kind: SnapshotKind,
    base_version: Option<i64>,
    records: Vec<SnapshotRecord>,
    issued_at: Option<String>,
    expires_at: Option<String>,
) -> Result<Vec<u8>, SnapshotError> {
    if key_id.is_empty() {
        return Err(SnapshotError::Invalid("key id is required"));
    }
    if version <= 0 {
        return Err(SnapshotError::Invalid("version must be positive"));
    }
    match kind {
        SnapshotKind::Full if base_version.is_some() => {
            return Err(SnapshotError::Invalid(
                "baseVersion is only valid for a delta bundle",
            ));
        }
        SnapshotKind::Delta => match base_version {
            Some(base) if base > 0 && version > base => {}
            Some(_) => {
                return Err(SnapshotError::Invalid(
                    "delta version must be greater than baseVersion",
                ));
            }
            None => {
                return Err(SnapshotError::Invalid("delta bundles require baseVersion"));
            }
        },
        SnapshotKind::Full => {}
    }
    validate_records(&records)?;
    if kind == SnapshotKind::Full
        && records
            .iter()
            .any(|record| record.operation == SnapshotOperation::Delete)
    {
        return Err(SnapshotError::Invalid(
            "full bundles cannot contain delete operations",
        ));
    }

    let issued_at = issued_at.unwrap_or_else(time::now_rfc3339);
    let expires_at = expires_at.unwrap_or_else(|| time::rfc3339_after_secs(DEFAULT_LIFETIME_SECS));
    validate_timestamp(&issued_at)?;
    validate_timestamp(&expires_at)?;
    if expires_at <= issued_at {
        return Err(SnapshotError::Invalid("expiresAt must be after issuedAt"));
    }

    let manifest = SnapshotManifest {
        schema_version: SNAPSHOT_SCHEMA_VERSION,
        snapshot_id: ids::prefixed("snap_"),
        key_id: key_id.to_owned(),
        version,
        issued_at,
        expires_at,
        record_count: records.len(),
        kind,
        base_version,
    };
    let canonical = canonical_payload(&manifest, &records)?;
    let signature = key_pair.sign(&canonical);
    let bundle = SnapshotBundle {
        manifest,
        records,
        signature: hex::encode(signature.as_ref()),
    };
    let json = serde_json::to_vec(&bundle)?;
    if json.len() > MAX_DECOMPRESSED_BYTES {
        return Err(SnapshotError::TooLarge);
    }
    let mut encoder = GzEncoder::new(Vec::new(), Compression::default());
    encoder.write_all(&json)?;
    let compressed = encoder.finish()?;
    if compressed.len() > MAX_BUNDLE_BYTES {
        return Err(SnapshotError::TooLarge);
    }
    Ok(compressed)
}

/// Download a compressed snapshot bundle with a hard compressed-size cap.
///
/// Requires `https://` by default. Plain `http://` is permitted only for
/// loopback hosts (`127.0.0.1`, `localhost`, `[::1]`) when
/// `allow_loopback_http` is set.
pub fn fetch_bundle(url: &str, allow_loopback_http: bool) -> Result<Vec<u8>, SnapshotError> {
    validate_fetch_url(url, allow_loopback_http)?;

    let redirect_policy = reqwest::redirect::Policy::custom(move |attempt| {
        if attempt.previous().len() >= 5 {
            attempt.error("too many redirects")
        } else if validate_fetch_url(attempt.url().as_str(), allow_loopback_http).is_err() {
            attempt.error("redirect target violates HTTPS policy")
        } else {
            attempt.follow()
        }
    });

    let client = reqwest::blocking::Client::builder()
        .timeout(std::time::Duration::from_secs(30))
        .redirect(redirect_policy)
        .build()
        .map_err(|error| SnapshotError::Fetch(error.to_string()))?;

    let response = client
        .get(url)
        .header(reqwest::header::ACCEPT, "application/octet-stream")
        .send()
        .map_err(|error| SnapshotError::Fetch(error.to_string()))?;

    if !response.status().is_success() {
        return Err(SnapshotError::Fetch(format!(
            "server returned HTTP {}",
            response.status().as_u16()
        )));
    }

    if let Some(length) = response.content_length()
        && length > MAX_BUNDLE_BYTES as u64
    {
        return Err(SnapshotError::TooLarge);
    }

    let mut bytes = Vec::new();
    response
        .take(MAX_BUNDLE_BYTES as u64 + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() > MAX_BUNDLE_BYTES {
        return Err(SnapshotError::TooLarge);
    }
    Ok(bytes)
}

fn validate_fetch_url(raw: &str, allow_loopback_http: bool) -> Result<(), SnapshotError> {
    let url = raw.trim();
    if let Some(rest) = url.strip_prefix("https://") {
        if rest.is_empty() || rest.starts_with('/') {
            return Err(SnapshotError::Invalid("snapshot URL is missing a host"));
        }
        return Ok(());
    }
    if allow_loopback_http && let Some(rest) = url.strip_prefix("http://") {
        let authority = rest.split('/').next().unwrap_or_default();
        let is_loopback = authority == "127.0.0.1"
            || authority.starts_with("127.0.0.1:")
            || authority.eq_ignore_ascii_case("localhost")
            || authority
                .get(..10)
                .is_some_and(|prefix| prefix.eq_ignore_ascii_case("localhost:"))
            || authority == "[::1]"
            || authority.starts_with("[::1]:");
        if is_loopback {
            return Ok(());
        }
    }
    Err(SnapshotError::Invalid(
        "snapshot URL must use https:// (or loopback http:// with --allow-loopback-http)",
    ))
}

/// Verify a compressed bundle against the pinned registry at `now`.
pub fn verify_bundle(
    bundle_bytes: &[u8],
    registry: &KeyRegistry,
    now: &str,
) -> Result<VerifiedSnapshot, SnapshotError> {
    if bundle_bytes.len() > MAX_BUNDLE_BYTES {
        return Err(SnapshotError::TooLarge);
    }

    let mut decoder = GzDecoder::new(bundle_bytes);
    let mut decompressed = Vec::new();
    decoder
        .by_ref()
        .take(MAX_DECOMPRESSED_BYTES as u64 + 1)
        .read_to_end(&mut decompressed)?;
    if decompressed.len() > MAX_DECOMPRESSED_BYTES {
        return Err(SnapshotError::TooLarge);
    }

    let bundle: SnapshotBundle = serde_json::from_slice(&decompressed)?;
    if bundle.manifest.schema_version != SNAPSHOT_SCHEMA_VERSION {
        return Err(SnapshotError::Invalid(
            "unsupported snapshot schema version",
        ));
    }
    if bundle.manifest.version <= 0 {
        return Err(SnapshotError::Invalid("snapshot version must be positive"));
    }
    if bundle.manifest.record_count != bundle.records.len() {
        return Err(SnapshotError::Invalid(
            "record count does not match manifest",
        ));
    }
    match bundle.manifest.kind {
        SnapshotKind::Full if bundle.manifest.base_version.is_some() => {
            return Err(SnapshotError::Invalid(
                "full bundles must not set baseVersion",
            ));
        }
        SnapshotKind::Delta => match bundle.manifest.base_version {
            Some(base) if base > 0 && bundle.manifest.version > base => {}
            Some(_) => {
                return Err(SnapshotError::Invalid(
                    "delta version must be greater than baseVersion",
                ));
            }
            None => {
                return Err(SnapshotError::Invalid(
                    "delta bundle is missing baseVersion",
                ));
            }
        },
        SnapshotKind::Full => {}
    }
    validate_records(&bundle.records)?;
    if bundle.manifest.kind == SnapshotKind::Full
        && bundle
            .records
            .iter()
            .any(|record| record.operation == SnapshotOperation::Delete)
    {
        return Err(SnapshotError::Invalid(
            "full bundles cannot contain delete operations",
        ));
    }
    validate_timestamp(&bundle.manifest.issued_at)?;
    validate_timestamp(&bundle.manifest.expires_at)?;
    if bundle.manifest.expires_at <= bundle.manifest.issued_at {
        return Err(SnapshotError::Invalid("expiresAt must be after issuedAt"));
    }
    validate_timestamp(now)?;
    if bundle.manifest.expires_at.as_str() <= now {
        return Err(SnapshotError::Expired(bundle.manifest.expires_at.clone()));
    }
    let max_issued_at = time::rfc3339_add_secs(now, 300)
        .ok_or(SnapshotError::Invalid("invalid verification timestamp"))?;
    if bundle.manifest.issued_at > max_issued_at {
        return Err(SnapshotError::NotYetValid(
            bundle.manifest.issued_at.clone(),
        ));
    }

    let Some(pinned) = registry.key(&bundle.manifest.key_id) else {
        return Err(SnapshotError::UnknownKey(bundle.manifest.key_id.clone()));
    };
    if pinned.revoked {
        return Err(SnapshotError::RevokedKey(bundle.manifest.key_id.clone()));
    }
    let public_key = hex::decode(&pinned.public_key)
        .map_err(|_| SnapshotError::Invalid("registry public key is not hex"))?;
    let signature = hex::decode(&bundle.signature)
        .map_err(|_| SnapshotError::Invalid("signature is not hex"))?;
    if signature.len() != 64 {
        return Err(SnapshotError::Invalid("signature must be 64 bytes"));
    }

    let canonical = canonical_payload(&bundle.manifest, &bundle.records)?;
    let public = UnparsedPublicKey::new(&ED25519, public_key);
    public
        .verify(&canonical, &signature)
        .map_err(|_| SnapshotError::Crypto)?;

    let digest = Sha256::digest(bundle_bytes);
    Ok(VerifiedSnapshot {
        manifest: bundle.manifest,
        records: bundle.records,
        signature: bundle.signature,
        bundle_sha256: format!("sha256:{digest:x}"),
    })
}

fn canonical_payload(
    manifest: &SnapshotManifest,
    records: &[SnapshotRecord],
) -> Result<Vec<u8>, SnapshotError> {
    let value = json!({"manifest": manifest, "records": records});
    Ok(jcs::canonicalize(&value)?.into_bytes())
}

fn validate_records(records: &[SnapshotRecord]) -> Result<(), SnapshotError> {
    if records.is_empty() {
        return Err(SnapshotError::Invalid("snapshot must contain records"));
    }
    let mut seen = std::collections::HashSet::with_capacity(records.len());
    for record in records {
        if record.record_id.is_empty() || record.record_type.is_empty() || record.key.is_empty() {
            return Err(SnapshotError::Invalid(
                "record id, type and key are required",
            ));
        }
        if !seen.insert(&record.record_id) {
            return Err(SnapshotError::Invalid("duplicate record id"));
        }
    }
    Ok(())
}

/// Require the fixed-width UTC form used by the daemon and CLI.
fn validate_timestamp(value: &str) -> Result<(), SnapshotError> {
    let bytes = value.as_bytes();
    if bytes.len() != 24
        || bytes[4] != b'-'
        || bytes[7] != b'-'
        || bytes[10] != b'T'
        || bytes[13] != b':'
        || bytes[16] != b':'
        || bytes[19] != b'.'
        || bytes[23] != b'Z'
    {
        return Err(SnapshotError::Invalid(
            "timestamps must be YYYY-MM-DDTHH:MM:SS.mmmZ",
        ));
    }
    let digits = [0, 1, 2, 3, 5, 6, 8, 9, 11, 12, 14, 15, 17, 18, 20, 21, 22];
    if digits.iter().any(|index| !bytes[*index].is_ascii_digit()) {
        return Err(SnapshotError::Invalid(
            "timestamps must contain digits in the fixed positions",
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::{
        KeyRegistry, RegistryKey, SnapshotError, SnapshotKind, SnapshotRecord, generate_keypair,
        load_keypair, sign_bundle, sign_bundle_with_options, verify_bundle,
    };
    use crate::time;

    fn key_setup() -> (ring::signature::Ed25519KeyPair, String, KeyRegistry) {
        let (pkcs8, public) = generate_keypair().unwrap();
        let pair = load_keypair(pkcs8.as_slice()).unwrap();
        let registry = KeyRegistry {
            keys: vec![RegistryKey {
                key_id: "curator-test".to_owned(),
                public_key: public,
                revoked: false,
            }],
        };
        (pair, "curator-test".to_owned(), registry)
    }

    fn records() -> Vec<SnapshotRecord> {
        vec![SnapshotRecord {
            record_id: "rule-1".to_owned(),
            record_type: "rule".to_owned(),
            key: "BB-042".to_owned(),
            data: json!({"severity": "high"}),
            operation: super::SnapshotOperation::Upsert,
        }]
    }

    #[test]
    fn signs_and_verifies_a_bundle() {
        let (pair, key_id, registry) = key_setup();
        let bytes = sign_bundle(
            &pair,
            &key_id,
            1,
            records(),
            Some(time::now_rfc3339()),
            None,
        )
        .unwrap();
        let verified = verify_bundle(&bytes, &registry, &time::now_rfc3339()).unwrap();
        assert_eq!(verified.manifest.version, 1);
        assert_eq!(verified.records.len(), 1);
        assert!(verified.bundle_sha256.starts_with("sha256:"));
    }

    #[test]
    fn rejects_tampering_unknown_and_revoked_keys() {
        let (pair, key_id, mut registry) = key_setup();
        let bytes = sign_bundle(&pair, &key_id, 1, records(), None, None).unwrap();

        let mut tampered: super::SnapshotBundle = serde_json::from_slice(&gunzip(&bytes)).unwrap();
        tampered.records[0].key = "BB-999".to_owned();
        let tampered_bytes = gzip(&serde_json::to_vec(&tampered).unwrap());
        assert!(matches!(
            verify_bundle(&tampered_bytes, &registry, &time::now_rfc3339()),
            Err(SnapshotError::Crypto)
        ));

        registry.keys[0].revoked = true;
        assert!(matches!(
            verify_bundle(&bytes, &registry, &time::now_rfc3339()),
            Err(SnapshotError::RevokedKey(_))
        ));

        registry.keys.clear();
        assert!(matches!(
            verify_bundle(&bytes, &registry, &time::now_rfc3339()),
            Err(SnapshotError::UnknownKey(_))
        ));
    }

    #[test]
    fn validates_delta_base_and_version() {
        let (pair, key_id, registry) = key_setup();
        assert!(matches!(
            sign_bundle_with_options(
                &pair,
                &key_id,
                2,
                SnapshotKind::Delta,
                None,
                records(),
                None,
                None
            ),
            Err(SnapshotError::Invalid(_))
        ));
        assert!(matches!(
            sign_bundle_with_options(
                &pair,
                &key_id,
                1,
                SnapshotKind::Delta,
                Some(1),
                records(),
                None,
                None
            ),
            Err(SnapshotError::Invalid(_))
        ));
        assert!(matches!(
            sign_bundle_with_options(
                &pair,
                &key_id,
                2,
                SnapshotKind::Full,
                Some(1),
                records(),
                None,
                None
            ),
            Err(SnapshotError::Invalid(_))
        ));

        let bundle = sign_bundle_with_options(
            &pair,
            &key_id,
            2,
            SnapshotKind::Delta,
            Some(1),
            records(),
            None,
            None,
        )
        .unwrap();
        let verified = verify_bundle(&bundle, &registry, &time::now_rfc3339()).unwrap();
        assert_eq!(verified.manifest.kind, SnapshotKind::Delta);
        assert_eq!(verified.manifest.base_version, Some(1));
    }

    #[test]
    fn rejects_expired_and_future_manifests() {
        let (pair, key_id, registry) = key_setup();
        let expired = sign_bundle(
            &pair,
            &key_id,
            1,
            records(),
            Some("2026-01-01T00:00:00.000Z".to_owned()),
            Some("2026-01-02T00:00:00.000Z".to_owned()),
        )
        .unwrap();
        assert!(matches!(
            verify_bundle(&expired, &registry, "2026-06-01T00:00:00.000Z"),
            Err(SnapshotError::Expired(_))
        ));

        let future = sign_bundle(
            &pair,
            &key_id,
            1,
            records(),
            Some("2099-01-01T00:00:00.000Z".to_owned()),
            Some("2099-02-01T00:00:00.000Z".to_owned()),
        )
        .unwrap();
        assert!(matches!(
            verify_bundle(&future, &registry, &time::now_rfc3339()),
            Err(SnapshotError::NotYetValid(_))
        ));
        assert!(verify_bundle(&future, &registry, "2099-01-01T00:00:00.000Z").is_ok());
    }

    #[test]
    fn rejects_oversized_compressed_and_decompressed_bundles() {
        let (pair, key_id, registry) = key_setup();
        let mut many = Vec::new();
        for index in 0..20_000 {
            many.push(SnapshotRecord {
                record_id: format!("rec-{index}"),
                record_type: "rule".to_owned(),
                key: format!("rule-{index}"),
                data: json!({"payload": "x".repeat(2_000)}),
                operation: super::SnapshotOperation::Upsert,
            });
        }
        assert!(matches!(
            sign_bundle(&pair, &key_id, 1, many, None, None),
            Err(SnapshotError::TooLarge)
        ));

        let oversized = gzip(&vec![0_u8; super::MAX_DECOMPRESSED_BYTES + 1]);
        assert!(matches!(
            verify_bundle(&oversized, &registry, &time::now_rfc3339()),
            Err(SnapshotError::TooLarge)
        ));
    }

    #[test]
    fn fetch_bundle_enforces_https_and_downloads_loopback_when_allowed() {
        assert!(matches!(
            super::fetch_bundle("http://example.com/rules.mbsnap", false),
            Err(SnapshotError::Invalid(_))
        ));
        assert!(matches!(
            super::fetch_bundle("http://example.com/rules.mbsnap", true),
            Err(SnapshotError::Invalid(_))
        ));
        assert!(matches!(
            super::fetch_bundle("http://127.0.0.1:9999/rules.mbsnap", false),
            Err(SnapshotError::Invalid(_))
        ));

        let (pair, key_id, registry) = key_setup();
        let bundle = sign_bundle(&pair, &key_id, 1, records(), None, None).unwrap();
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let payload = bundle.clone();
        let server = std::thread::spawn(move || {
            use std::io::{Read, Write};
            let (mut stream, _) = listener.accept().unwrap();
            let mut req = [0_u8; 1024];
            let _ = stream.read(&mut req);
            let header = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/octet-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                payload.len()
            );
            stream.write_all(header.as_bytes()).unwrap();
            stream.write_all(&payload).unwrap();
        });

        let downloaded =
            super::fetch_bundle(&format!("http://127.0.0.1:{port}/rules.mbsnap"), true).unwrap();
        server.join().unwrap();
        assert_eq!(downloaded, bundle);
        let verified = verify_bundle(&downloaded, &registry, &time::now_rfc3339()).unwrap();
        assert_eq!(verified.manifest.version, 1);
    }

    fn gzip(bytes: &[u8]) -> Vec<u8> {
        use std::io::Write;
        let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
        encoder.write_all(bytes).unwrap();
        encoder.finish().unwrap()
    }

    fn gunzip(bytes: &[u8]) -> Vec<u8> {
        use std::io::Read;
        let mut decoder = flate2::read::GzDecoder::new(bytes);
        let mut output = Vec::new();
        decoder.read_to_end(&mut output).unwrap();
        output
    }
}
