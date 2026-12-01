//! Curator CLI for signing read-only baseline snapshots.

mod eip712;
mod v10_merkle;

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use anyhow::{Context, Result, bail};
use clap::{Args, Parser, Subcommand, ValueEnum};
use membridge::jcs;
use membridge::snapshot::{
    KeyRegistry, RegistryKey, SnapshotKind, SnapshotRecord, generate_keypair, load_keypair,
    sign_bundle_with_options,
};
use ring::signature::{ED25519, UnparsedPublicKey};
use serde_json::Value;
use zeroize::Zeroizing;

#[derive(Debug, Parser)]
#[command(
    name = "membridge-sign",
    version,
    about = "Sign membridge baseline snapshots"
)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Debug, Subcommand)]
enum Command {
    /// Generate an Ed25519 curator key pair and a pinned registry entry.
    Keygen(KeygenArgs),
    /// Sign a records JSON file into a compressed snapshot bundle.
    Sign(SignArgs),
    /// Inspect or edit the pinned key registry.
    Registry(RegistryArgs),
    /// Sign an arbitrary JSON document as RFC 8785 canonical bytes.
    SignJson(SignJsonArgs),
    /// Verify a JSON signature with a public key.
    VerifyJson(VerifyJsonArgs),
    /// Generate a secp256k1 key for EIP-712 signing.
    Eip712Keygen(Eip712KeygenArgs),
    /// Sign EIP-712 typed data.
    Eip712Sign(Eip712SignArgs),
    /// Recover and verify an EIP-712 signer address.
    Eip712Verify(Eip712VerifyArgs),
    /// Print an EIP-712 digest, optionally requiring an expected value.
    Eip712Digest(Eip712DigestArgs),
    /// Compute a V10 public triple/Merkle commitment.
    V10Merkle(V10MerkleArgs),
    /// Sign a node finalize response as V10 AuthorAttestation typed data.
    Eip712SignFinalize(Eip712SignFinalizeArgs),
}

#[derive(Debug, Args)]
struct Eip712SignFinalizeArgs {
    /// JSON body returned by /wm/finalize.
    #[arg(long)]
    finalize: PathBuf,
    /// Private key file (secp256k1, 64 hex characters).
    #[arg(long)]
    key: PathBuf,
    /// Output 65-byte 0x signature.
    #[arg(long)]
    out: PathBuf,
}

#[derive(Debug, Args)]
struct V10MerkleArgs {
    /// JSON array of quads or `{ "quads": [...] }`.
    #[arg(long)]
    quads: PathBuf,
    /// Optional comma-separated 32-byte private sub-roots.
    #[arg(long)]
    private_roots: Option<String>,
    /// Optional private quads JSON (array or `{ "quads": [...] }`).
    #[arg(long)]
    private_quads: Option<PathBuf>,
    /// Optional expected 0x root; exit non-zero on mismatch.
    #[arg(long)]
    expect: Option<String>,
}

#[derive(Debug, Args)]
struct Eip712DigestArgs {
    /// EIP-712 typed-data JSON.
    #[arg(long)]
    typed_data: PathBuf,
    /// Optional expected 0x digest; exit non-zero on mismatch.
    #[arg(long)]
    expect: Option<String>,
}

#[derive(Debug, Args)]
struct Eip712KeygenArgs {
    /// New private key file (64 hex characters). Never printed.
    #[arg(long)]
    out: PathBuf,
}

#[derive(Debug, Args)]
struct Eip712SignArgs {
    /// Private key file (64 hex characters).
    #[arg(long)]
    key: PathBuf,
    /// EIP-712 typed-data JSON.
    #[arg(long)]
    typed_data: PathBuf,
    /// Output 65-byte 0x signature.
    #[arg(long)]
    out: PathBuf,
}

#[derive(Debug, Args)]
struct Eip712VerifyArgs {
    /// Expected 0x signer address.
    #[arg(long)]
    address: String,
    /// EIP-712 typed-data JSON.
    #[arg(long)]
    typed_data: PathBuf,
    /// 65-byte 0x signature file.
    #[arg(long)]
    signature: PathBuf,
}

#[derive(Debug, Args)]
struct SignJsonArgs {
    #[arg(long)]
    key: PathBuf,
    #[arg(long)]
    input: PathBuf,
    #[arg(long)]
    out: PathBuf,
}

#[derive(Debug, Args)]
struct VerifyJsonArgs {
    #[arg(long)]
    public_key: String,
    #[arg(long)]
    input: PathBuf,
    #[arg(long)]
    signature: PathBuf,
}

#[derive(Debug, Args)]
struct RegistryArgs {
    /// Pinned registry JSON file.
    #[arg(long)]
    registry: PathBuf,

    #[command(subcommand)]
    action: RegistryAction,
}

#[derive(Debug, Subcommand)]
enum RegistryAction {
    /// List pinned keys and revocation state.
    Status,
    /// Add or replace a public key.
    Add(RegistryAddArgs),
    /// Mark a key revoked.
    Revoke(RegistryRevokeArgs),
}

#[derive(Debug, Args)]
struct RegistryAddArgs {
    #[arg(long)]
    key_id: String,
    #[arg(long)]
    public_key: String,
    /// Replace an existing key ID.
    #[arg(long)]
    force: bool,
}

#[derive(Debug, Args)]
struct RegistryRevokeArgs {
    #[arg(long)]
    key_id: String,
}

#[derive(Debug, Args)]
struct KeygenArgs {
    /// Curator key ID recorded in every manifest.
    #[arg(long)]
    key_id: String,

    /// New private PKCS#8 key file. Never printed or overwritten.
    #[arg(long)]
    out: PathBuf,

    /// Optional new registry JSON file containing only the public key.
    #[arg(long)]
    registry_out: Option<PathBuf>,

    /// Optional existing registry to append this public key to.
    #[arg(long)]
    registry: Option<PathBuf>,
}

#[derive(Debug, Args)]
struct SignArgs {
    /// Private PKCS#8 curator key file.
    #[arg(long)]
    key: PathBuf,

    /// Key ID matching the pinned registry entry.
    #[arg(long)]
    key_id: String,

    /// Monotonic snapshot version.
    #[arg(long)]
    version: i64,

    /// JSON array of records, or an object with a `records` array.
    #[arg(long)]
    records: PathBuf,

    /// Output compressed bundle.
    #[arg(long)]
    out: PathBuf,

    /// Optional RFC 3339 issue time.
    #[arg(long)]
    issued_at: Option<String>,

    /// Optional RFC 3339 expiry time.
    #[arg(long)]
    expires_at: Option<String>,

    /// Full baseline or delta over an applied version.
    #[arg(long, value_enum, default_value_t = BundleKindArg::Full)]
    kind: BundleKindArg,

    /// Active version this delta applies to.
    #[arg(long)]
    base_version: Option<i64>,
}

#[derive(Debug, Clone, Copy, ValueEnum)]
enum BundleKindArg {
    Full,
    Delta,
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("membridge-sign: {error:#}");
            ExitCode::FAILURE
        }
    }
}

fn run() -> Result<()> {
    match Cli::parse().command {
        Command::Keygen(args) => keygen(&args),
        Command::Sign(args) => sign(&args),
        Command::Registry(args) => registry(&args),
        Command::SignJson(args) => sign_json(&args),
        Command::VerifyJson(args) => verify_json(&args),
        Command::Eip712Keygen(args) => eip712_keygen(&args),
        Command::Eip712Sign(args) => eip712_sign(&args),
        Command::Eip712Verify(args) => eip712_verify(&args),
        Command::Eip712Digest(args) => eip712_digest(&args),
        Command::V10Merkle(args) => v10_merkle(&args),
        Command::Eip712SignFinalize(args) => eip712_sign_finalize(&args),
    }
}

fn eip712_sign_finalize(args: &Eip712SignFinalizeArgs) -> Result<()> {
    let value: Value = serde_json::from_slice(
        &fs::read(&args.finalize).with_context(|| format!("read {}", args.finalize.display()))?,
    )
    .context("parse finalize response")?;
    let typed_data = finalize_typed_data(&value)?;
    let key = read_secp256k1_key(&args.key)?;
    let (signature, address) = eip712::sign(key.as_slice(), &typed_data)?;
    let expected = value
        .get("authorAddress")
        .and_then(Value::as_str)
        .context("finalize response missing authorAddress")?;
    if !address.eq_ignore_ascii_case(expected) {
        bail!("signing key address {address} does not match author {expected}");
    }
    fs::write(&args.out, format!("{signature}\n"))
        .with_context(|| format!("write {}", args.out.display()))?;
    println!("address: {address}");
    println!("digest: {}", eip712::digest_hex(&typed_data)?);
    println!("signature: {}", args.out.display());
    Ok(())
}

/// Rebuild the V10 AuthorAttestation typed data from a finalize response.
pub fn finalize_typed_data(finalize: &Value) -> Result<Value> {
    let merkle_root = value_str(finalize, "merkleRoot")?;
    let author_address = value_str(finalize, "authorAddress")?;
    let kav10_address = value_str(finalize, "kav10Address")?;
    let ka_ual = value_str(finalize, "kaUal")?;
    let scheme_version = finalize
        .get("schemeVersion")
        .and_then(Value::as_u64)
        .context("finalize response missing schemeVersion")?;
    let chain_id = finalize
        .get("chainId")
        .and_then(|value| {
            value
                .as_u64()
                .or_else(|| value.as_str().and_then(|text| text.parse().ok()))
        })
        .context("finalize response missing chainId")?;
    let ual_number = ka_ual
        .rsplit('/')
        .next()
        .and_then(|value| value.parse::<u128>().ok())
        .context("finalize kaUal has no numeric suffix")?;
    let reserved = reserved_ka_id_hex(author_address, ual_number)?;

    Ok(serde_json::json!({
        "types": {
            "AuthorAttestation": [
                {"name": "merkleRoot", "type": "bytes32"},
                {"name": "authorAddress", "type": "address"},
                {"name": "schemeVersion", "type": "uint8"},
                {"name": "reservedKaId", "type": "uint256"}
            ]
        },
        "primaryType": "AuthorAttestation",
        "domain": {
            "name": "KnowledgeAssetsLifecycle",
            "version": "3.0.0",
            "chainId": chain_id,
            "verifyingContract": kav10_address
        },
        "message": {
            "merkleRoot": merkle_root,
            "authorAddress": author_address,
            "schemeVersion": scheme_version,
            "reservedKaId": reserved
        }
    }))
}

fn value_str<'a>(value: &'a Value, key: &str) -> Result<&'a str> {
    value
        .get(key)
        .and_then(Value::as_str)
        .with_context(|| format!("finalize response missing {key}"))
}

/// `(uint160(author) << 96) | uint96(number)`, as 32-byte hex.
pub fn reserved_ka_id_hex(author_address: &str, number: u128) -> Result<String> {
    if number >= (1_u128 << 96) {
        bail!("KA number does not fit uint96");
    }
    let address =
        hex::decode(author_address.trim_start_matches("0x")).context("authorAddress is not hex")?;
    if address.len() != 20 {
        bail!("authorAddress must be 20 bytes");
    }
    let mut reserved = [0_u8; 32];
    reserved[..20].copy_from_slice(&address);
    let number_bytes = number.to_be_bytes();
    reserved[20..].copy_from_slice(&number_bytes[4..]);
    Ok(format!("0x{}", hex::encode(reserved)))
}

fn v10_merkle(args: &V10MerkleArgs) -> Result<()> {
    if args.private_roots.is_some() && args.private_quads.is_some() {
        bail!("use either --private-roots or --private-quads, not both");
    }
    let quads = read_quads(&args.quads)?;
    let private_quads = args.private_quads.as_deref().map(read_quads).transpose()?;
    let mut private_roots = Vec::new();
    if let Some(raw) = &args.private_roots {
        for part in raw.split(',').filter(|part| !part.trim().is_empty()) {
            let bytes = hex::decode(part.trim().trim_start_matches("0x"))
                .context("private root is not hex")?;
            if bytes.len() != 32 {
                bail!("private roots must be 32 bytes");
            }
            private_roots.push(bytes.try_into().expect("checked 32 bytes"));
        }
    }
    let commitment = if let Some(private_quads) = &private_quads {
        v10_merkle::commit_with_private_quads(&quads, private_quads)?
    } else if private_roots.is_empty() {
        v10_merkle::commit(&quads)?
    } else {
        v10_merkle::commit_with_private(&quads, &private_roots)?
    };
    println!("merkleRoot: {}", commitment.root);
    println!("leafCount: {}", commitment.leaf_count);
    println!("privateDataHash: {}", commitment.private_data_hash);
    if let Some(expected) = &args.expect
        && !commitment.root.eq_ignore_ascii_case(expected.trim())
    {
        bail!(
            "merkle root {} does not match expected {expected}",
            commitment.root
        );
    }
    Ok(())
}

fn read_quads(path: &Path) -> Result<Vec<v10_merkle::Quad>> {
    let value: Value = serde_json::from_slice(
        &fs::read(path).with_context(|| format!("read {}", path.display()))?,
    )
    .context("parse quads JSON")?;
    let quads_value = match value {
        Value::Array(quads) => Value::Array(quads),
        Value::Object(mut object) => object
            .remove("quads")
            .context("quads object must contain a quads array")?,
        _ => bail!("quads must be a JSON array or an object with a quads array"),
    };
    serde_json::from_value(quads_value).context("invalid quads")
}

fn eip712_digest(args: &Eip712DigestArgs) -> Result<()> {
    let typed_data: Value = serde_json::from_slice(
        &fs::read(&args.typed_data)
            .with_context(|| format!("read {}", args.typed_data.display()))?,
    )
    .context("parse typed data")?;
    let digest = eip712::digest_hex(&typed_data)?;
    println!("digest: {digest}");
    if let Some(expected) = &args.expect
        && !digest.eq_ignore_ascii_case(expected.trim())
    {
        bail!("digest {digest} does not match expected {expected}");
    }
    Ok(())
}

fn eip712_keygen(args: &Eip712KeygenArgs) -> Result<()> {
    use ring::rand::{SecureRandom, SystemRandom};

    let mut key = Zeroizing::new(vec![0_u8; 32]);
    SystemRandom::new()
        .fill(key.as_mut_slice())
        .map_err(|_| anyhow::anyhow!("secure random generation failed"))?;
    let address = eip712::address_for_key(key.as_slice())?;
    membridge::keystore::write_private_file_once(&args.out, hex::encode(key.as_slice()).as_bytes())
        .context("write private key file")?;
    println!("address: {address}");
    println!("private key file: {}", args.out.display());
    Ok(())
}

fn eip712_sign(args: &Eip712SignArgs) -> Result<()> {
    let key = read_secp256k1_key(&args.key)?;
    let typed_data: Value = serde_json::from_slice(
        &fs::read(&args.typed_data)
            .with_context(|| format!("read {}", args.typed_data.display()))?,
    )
    .context("parse typed data")?;
    let (signature, address) = eip712::sign(key.as_slice(), &typed_data)?;
    fs::write(&args.out, format!("{signature}\n"))
        .with_context(|| format!("write {}", args.out.display()))?;
    println!("address: {address}");
    println!("digest: {}", eip712::digest_hex(&typed_data)?);
    println!("signature: {}", args.out.display());
    Ok(())
}

fn eip712_verify(args: &Eip712VerifyArgs) -> Result<()> {
    let typed_data: Value = serde_json::from_slice(
        &fs::read(&args.typed_data)
            .with_context(|| format!("read {}", args.typed_data.display()))?,
    )
    .context("parse typed data")?;
    let signature = fs::read_to_string(&args.signature)
        .with_context(|| format!("read {}", args.signature.display()))?;
    let recovered = eip712::recover_address(&typed_data, signature.trim())?;
    if !recovered.eq_ignore_ascii_case(args.address.trim()) {
        bail!("signature recovers {recovered}, expected {}", args.address);
    }
    println!("signature valid for {recovered}");
    Ok(())
}

fn read_secp256k1_key(path: &Path) -> Result<Zeroizing<Vec<u8>>> {
    let text = fs::read_to_string(path).with_context(|| format!("read {}", path.display()))?;
    let text = text.trim().trim_start_matches("0x");
    let key = hex::decode(text).context("private key is not hex")?;
    if key.len() != 32 {
        bail!("private key must be 32 bytes");
    }
    Ok(Zeroizing::new(key))
}

#[cfg(test)]
#[allow(clippy::items_after_test_module)]
mod tests {
    use serde_json::json;

    use super::{finalize_typed_data, reserved_ka_id_hex};

    #[test]
    fn packs_the_reserved_ka_id() {
        assert_eq!(
            reserved_ka_id_hex("0x3Af6b30B0e08b73aD605ff2842Ce60Ea673274b4", 46).unwrap(),
            "0x3af6b30b0e08b73ad605ff2842ce60ea673274b400000000000000000000002e"
        );
    }

    #[test]
    fn signs_a_finalize_response_for_the_author_key() {
        let key = [0x11_u8; 32];
        let address = crate::eip712::address_for_key(&key).unwrap();
        let finalize = json!({
            "merkleRoot": "0x1a304360198043748abd56663655e30b83be3962570d5477333af4c9a7715daa",
            "authorAddress": address,
            "schemeVersion": 1,
            "chainId": "84532",
            "kav10Address": "0x835F921A0fC8D6365C34A0bB9b37D10C98C1B8c3",
            "kaUal": "did:dkg:base:84532/0x0000000000000000000000000000000000000000/46"
        });
        let typed = finalize_typed_data(&finalize).unwrap();
        let (signature, recovered) = crate::eip712::sign(&key, &typed).unwrap();
        assert_eq!(recovered, address);
        assert_eq!(
            crate::eip712::recover_address(&typed, &signature).unwrap(),
            address
        );
    }

    #[test]
    fn builds_typed_data_from_a_finalize_response() {
        let finalize = json!({
            "merkleRoot": "0x1a304360198043748abd56663655e30b83be3962570d5477333af4c9a7715daa",
            "authorAddress": "0x3Af6b30B0e08b73aD605ff2842Ce60Ea673274b4",
            "schemeVersion": 1,
            "chainId": "84532",
            "kav10Address": "0x835F921A0fC8D6365C34A0bB9b37D10C98C1B8c3",
            "kaUal": "did:dkg:base:84532/0x3af6b30b0e08b73ad605ff2842ce60ea673274b4/46"
        });
        let typed = finalize_typed_data(&finalize).unwrap();
        assert_eq!(typed["primaryType"], "AuthorAttestation");
        assert_eq!(typed["domain"]["name"], "KnowledgeAssetsLifecycle");
        assert_eq!(typed["domain"]["version"], "3.0.0");
        assert_eq!(typed["domain"]["chainId"], 84532);
        assert_eq!(
            typed["message"]["reservedKaId"],
            "0x3af6b30b0e08b73ad605ff2842ce60ea673274b400000000000000000000002e"
        );
    }
}

fn sign_json(args: &SignJsonArgs) -> Result<()> {
    let private = Zeroizing::new(
        fs::read(&args.key).with_context(|| format!("read {}", args.key.display()))?,
    );
    let key_pair = load_keypair(private.as_slice()).context("load private key")?;
    let value: Value = serde_json::from_slice(
        &fs::read(&args.input).with_context(|| format!("read {}", args.input.display()))?,
    )
    .context("parse JSON input")?;
    let canonical = jcs::canonicalize(&value).context("canonicalize JSON")?;
    let signature = key_pair.sign(canonical.as_bytes());
    fs::write(&args.out, format!("{}\n", hex::encode(signature.as_ref())))
        .with_context(|| format!("write {}", args.out.display()))?;
    println!("signature: {}", args.out.display());
    Ok(())
}

fn verify_json(args: &VerifyJsonArgs) -> Result<()> {
    let value: Value = serde_json::from_slice(
        &fs::read(&args.input).with_context(|| format!("read {}", args.input.display()))?,
    )
    .context("parse JSON input")?;
    let canonical = jcs::canonicalize(&value).context("canonicalize JSON")?;
    let public = hex::decode(&args.public_key).context("public key is not hex")?;
    if public.len() != 32 {
        bail!("public key must be 32 bytes");
    }
    let signature_text = fs::read_to_string(&args.signature)
        .with_context(|| format!("read {}", args.signature.display()))?;
    let signature = hex::decode(signature_text.trim()).context("signature is not hex")?;
    UnparsedPublicKey::new(&ED25519, public)
        .verify(canonical.as_bytes(), &signature)
        .map_err(|_| anyhow::anyhow!("signature is invalid"))?;
    println!("signature valid");
    Ok(())
}

fn keygen(args: &KeygenArgs) -> Result<()> {
    if args.key_id.trim().is_empty() {
        bail!("key id must not be empty");
    }
    let (private, public) = generate_keypair().context("generate Ed25519 key")?;
    membridge::keystore::write_private_file_once(&args.out, private.as_slice())
        .context("write private key file")?;

    if args.registry_out.is_some() && args.registry.is_some() {
        bail!("use either --registry-out or --registry, not both");
    }
    if let Some(path) = &args.registry {
        let mut registry = load_registry(path)?;
        if registry.key(&args.key_id).is_some() {
            bail!("key id already exists in registry: {}", args.key_id);
        }
        registry.keys.push(RegistryKey {
            key_id: args.key_id.clone(),
            public_key: public.clone(),
            revoked: false,
        });
        save_registry(path, &registry)?;
    } else if let Some(path) = &args.registry_out {
        let registry = KeyRegistry {
            keys: vec![RegistryKey {
                key_id: args.key_id.clone(),
                public_key: public.clone(),
                revoked: false,
            }],
        };
        save_registry(path, &registry)?;
    }

    println!("key id: {}", args.key_id);
    println!("public key: {public}");
    println!("private key file: {}", args.out.display());
    if let Some(path) = &args.registry {
        println!("registry file: {}", path.display());
    } else if let Some(path) = &args.registry_out {
        println!("registry file: {}", path.display());
    }
    Ok(())
}

fn registry(args: &RegistryArgs) -> Result<()> {
    match &args.action {
        RegistryAction::Status => {
            let registry = load_registry(&args.registry)?;
            if registry.keys.is_empty() {
                println!("no keys");
            }
            for key in &registry.keys {
                println!(
                    "{} {} {}",
                    key.key_id,
                    if key.revoked { "revoked" } else { "active" },
                    key.public_key
                );
            }
            Ok(())
        }
        RegistryAction::Add(add) => {
            if add.key_id.trim().is_empty() {
                bail!("key id must not be empty");
            }
            let public = hex::decode(&add.public_key).context("public key is not hex")?;
            if public.len() != 32 {
                bail!("public key must be 32 bytes (64 hex characters)");
            }
            let mut registry = load_registry(&args.registry)?;
            match registry
                .keys
                .iter_mut()
                .find(|key| key.key_id == add.key_id)
            {
                Some(key) if add.force => {
                    key.public_key = add.public_key.clone();
                    key.revoked = false;
                }
                Some(_) => bail!("key id already exists; pass --force to replace"),
                None => registry.keys.push(RegistryKey {
                    key_id: add.key_id.clone(),
                    public_key: add.public_key.clone(),
                    revoked: false,
                }),
            }
            save_registry(&args.registry, &registry)?;
            println!("registry updated: {}", add.key_id);
            Ok(())
        }
        RegistryAction::Revoke(revoke) => {
            let mut registry = load_registry(&args.registry)?;
            let key = registry
                .keys
                .iter_mut()
                .find(|key| key.key_id == revoke.key_id)
                .with_context(|| format!("unknown key id {}", revoke.key_id))?;
            key.revoked = true;
            save_registry(&args.registry, &registry)?;
            println!("revoked: {}", revoke.key_id);
            Ok(())
        }
    }
}

fn load_registry(path: &Path) -> Result<KeyRegistry> {
    if !path.exists() {
        return Ok(KeyRegistry::default());
    }
    let bytes = fs::read(path).with_context(|| format!("read {}", path.display()))?;
    KeyRegistry::from_json(&bytes).context("parse key registry")
}

fn save_registry(path: &Path, registry: &KeyRegistry) -> Result<()> {
    let temp = path.with_extension(format!("tmp-{}", std::process::id()));
    fs::write(
        &temp,
        format!("{}\n", serde_json::to_string_pretty(registry)?),
    )
    .with_context(|| format!("write {}", temp.display()))?;
    fs::rename(&temp, path).with_context(|| format!("replace {}", path.display()))?;
    Ok(())
}

fn sign(args: &SignArgs) -> Result<()> {
    if args.out.exists() {
        bail!("output bundle already exists: {}", args.out.display());
    }
    let private = Zeroizing::new(
        fs::read(&args.key).with_context(|| format!("read {}", args.key.display()))?,
    );
    let key_pair = load_keypair(private.as_slice()).context("load private key")?;
    let records = read_records(&args.records)?;
    let kind = match args.kind {
        BundleKindArg::Full => SnapshotKind::Full,
        BundleKindArg::Delta => SnapshotKind::Delta,
    };
    let bundle = sign_bundle_with_options(
        &key_pair,
        &args.key_id,
        args.version,
        kind,
        args.base_version,
        records,
        args.issued_at.clone(),
        args.expires_at.clone(),
    )
    .context("sign snapshot")?;

    let mut options = fs::OpenOptions::new();
    options.write(true).create_new(true);
    let mut file = options
        .open(&args.out)
        .with_context(|| format!("create {}", args.out.display()))?;
    file.write_all(&bundle)?;
    file.sync_all()?;
    println!("bundle: {}", args.out.display());
    println!("bytes: {}", bundle.len());
    Ok(())
}

fn read_records(path: &Path) -> Result<Vec<SnapshotRecord>> {
    let bytes = fs::read(path).with_context(|| format!("read {}", path.display()))?;
    let value: Value = serde_json::from_slice(&bytes).context("parse records JSON")?;
    let records = match value {
        Value::Array(records) => records,
        Value::Object(mut object) => object
            .remove("records")
            .and_then(|records| records.as_array().cloned())
            .context("records object must contain a records array")?,
        _ => bail!("records must be a JSON array or an object with a records array"),
    };
    records
        .into_iter()
        .map(|record| serde_json::from_value(record).context("invalid snapshot record"))
        .collect()
}
