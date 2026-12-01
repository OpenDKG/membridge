//! Local key material: DPAPI-wrapped database key and per-session token.
//!
//! Neither the database key nor the bearer token is ever printed. Both files
//! are written with a current-user-only DACL on Windows. The data directory is
//! the only place the daemon keeps local state.

use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use argon2::Argon2;
use chacha20poly1305::aead::{Aead, KeyInit};
use chacha20poly1305::{ChaCha20Poly1305, Nonce};
use rand::RngCore;
use thiserror::Error;
use zeroize::Zeroizing;

#[cfg(windows)]
use crate::dpapi;
use crate::dpapi::DpapiError;
use crate::ids;

const PASSPHRASE_MAGIC: &[u8; 5] = b"MBRK1";
const PASSPHRASE_SALT: usize = 16;
const PASSPHRASE_NONCE: usize = 12;
const PASSPHRASE_TAG: usize = 16;

/// Errors from key and token bootstrap.
#[derive(Debug, Error)]
pub enum KeyError {
    #[error("io error: {0}")]
    Io(#[from] io::Error),

    #[error(transparent)]
    Dpapi(#[from] DpapiError),

    #[error("no local application data directory is available")]
    NoDataDirectory,

    #[error("DPAPI key material has {0} bytes, expected 32")]
    WrongKeyLength(usize),

    #[error("session token file is empty")]
    EmptyToken,

    #[error("session token contains invalid characters")]
    InvalidToken,

    #[error("recovery file already exists: {0:?}")]
    RecoveryExists(PathBuf),

    #[error("recovery file is not a valid membridge recovery artifact")]
    InvalidRecovery,

    #[error("database key already exists: {0:?}")]
    KeyExists(PathBuf),

    #[error(
        "a passphrase is required on this platform; set MEMBRIDGE_PASSPHRASE or MEMBRIDGE_PASSPHRASE_FILE"
    )]
    PassphraseRequired,

    #[error("the passphrase is invalid or the encrypted key file is corrupted")]
    InvalidPassphrase,

    #[error("the encrypted passphrase key file is malformed")]
    MalformedPassphraseKey,

    #[error("Secret Service keyring error: {0}")]
    Keyring(String),
}

/// Resolved paths under the membridge data directory.
#[derive(Debug, Clone)]
pub struct Paths {
    pub data_dir: PathBuf,
    pub db_path: PathBuf,
    pub key_path: PathBuf,
    pub passphrase_key_path: PathBuf,
    pub token_path: PathBuf,
    pub session_path: PathBuf,
}

impl Paths {
    /// Resolve an explicit data directory, or the per-user default.
    pub fn resolve(data_dir: Option<&Path>) -> Result<Self, KeyError> {
        let data_dir = match data_dir {
            Some(path) => path.to_path_buf(),
            None => default_data_dir()?,
        };
        fs::create_dir_all(&data_dir)?;

        Ok(Self {
            db_path: data_dir.join("membridge.db"),
            key_path: data_dir.join("store.key.dpapi"),
            passphrase_key_path: data_dir.join("store.key.enc"),
            token_path: data_dir.join("session.token"),
            session_path: data_dir.join("session.json"),
            data_dir,
        })
    }

    /// Key file active on this platform.
    pub fn active_key_path(&self) -> &Path {
        #[cfg(windows)]
        {
            &self.key_path
        }
        #[cfg(unix)]
        {
            &self.passphrase_key_path
        }
    }
}

/// `%LOCALAPPDATA%\membridge` on Windows, XDG data home elsewhere.
fn default_data_dir() -> Result<PathBuf, KeyError> {
    #[cfg(windows)]
    {
        let base = std::env::var_os("LOCALAPPDATA")
            .map(PathBuf::from)
            .or_else(|| {
                std::env::var_os("USERPROFILE")
                    .map(|profile| PathBuf::from(profile).join("AppData").join("Local"))
            })
            .ok_or(KeyError::NoDataDirectory)?;
        Ok(base.join("membridge"))
    }

    #[cfg(not(windows))]
    {
        if let Some(base) = std::env::var_os("XDG_DATA_HOME") {
            return Ok(PathBuf::from(base).join("membridge"));
        }
        let home = std::env::var_os("HOME").ok_or(KeyError::NoDataDirectory)?;
        Ok(PathBuf::from(home)
            .join(".local")
            .join("share")
            .join("membridge"))
    }
}

/// Read the existing DPAPI-wrapped key, or create one on first start.
#[cfg(windows)]
pub fn load_or_create_key(paths: &Paths) -> Result<Zeroizing<Vec<u8>>, KeyError> {
    if paths.key_path.exists() {
        return read_key(&paths.key_path);
    }

    let mut generated = Zeroizing::new(vec![0_u8; 32]);
    rand::rng().fill_bytes(generated.as_mut_slice());
    let wrapped = dpapi::protect(&generated)?;

    match OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&paths.key_path)
    {
        Ok(mut file) => {
            if let Err(error) = file.write_all(&wrapped).and_then(|()| file.sync_all()) {
                drop(file);
                let _ = fs::remove_file(&paths.key_path);
                return Err(KeyError::Io(error));
            }
            drop(file);
            if let Err(error) = restrict_to_current_user(&paths.key_path) {
                let _ = fs::remove_file(&paths.key_path);
                return Err(KeyError::Io(error));
            }
            Ok(generated)
        }
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => read_key(&paths.key_path),
        Err(error) => Err(KeyError::Io(error)),
    }
}

#[cfg(windows)]
fn read_key(path: &Path) -> Result<Zeroizing<Vec<u8>>, KeyError> {
    let wrapped = fs::read(path)?;
    let key = dpapi::unprotect(&wrapped)?;
    if key.len() != 32 {
        return Err(KeyError::WrongKeyLength(key.len()));
    }
    Ok(key)
}

/// Unix key backend selection.
#[cfg(unix)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyBackend {
    SecretService,
    Passphrase,
}

#[cfg(unix)]
pub fn backend_name(paths: &Paths) -> &'static str {
    match key_backend(paths) {
        KeyBackend::SecretService => "secret-service",
        KeyBackend::Passphrase => "passphrase",
    }
}

#[cfg(windows)]
pub fn backend_name(_paths: &Paths) -> &'static str {
    "dpapi"
}

/// Report whether the selected backend holds a key, without creating one.
#[cfg(windows)]
pub fn key_present(paths: &Paths) -> Result<bool, KeyError> {
    Ok(paths.active_key_path().exists())
}

/// Report whether the selected backend holds a key, without creating one.
#[cfg(unix)]
pub fn key_present(paths: &Paths) -> Result<bool, KeyError> {
    match key_backend(paths) {
        KeyBackend::SecretService => {
            let entry = keyring::Entry::new("membridge", "database-key-v1")
                .map_err(|error| KeyError::Keyring(error.to_string()))?;
            match entry.get_secret() {
                Ok(secret) if secret.len() == 32 => Ok(true),
                Ok(secret) => Err(KeyError::WrongKeyLength(secret.len())),
                Err(keyring::Error::NoEntry) => Ok(false),
                Err(error) => Err(KeyError::Keyring(error.to_string())),
            }
        }
        KeyBackend::Passphrase => Ok(paths.passphrase_key_path.exists()),
    }
}

#[cfg(unix)]
fn key_backend(paths: &Paths) -> KeyBackend {
    match std::env::var("MEMBRIDGE_KEY_BACKEND")
        .unwrap_or_default()
        .to_ascii_lowercase()
        .as_str()
    {
        "secret-service" | "keyring" => KeyBackend::SecretService,
        "passphrase" => KeyBackend::Passphrase,
        _ => auto_backend(paths),
    }
}

/// An existing passphrase key file keeps that backend unless one is selected
/// explicitly, so an upgrade does not strand a database behind a different key.
#[cfg(unix)]
fn auto_backend(paths: &Paths) -> KeyBackend {
    if passphrase_configured() || paths.passphrase_key_path.exists() {
        KeyBackend::Passphrase
    } else {
        KeyBackend::SecretService
    }
}

#[cfg(unix)]
fn passphrase_configured() -> bool {
    std::env::var("MEMBRIDGE_PASSPHRASE")
        .map(|value| !value.trim().is_empty())
        .unwrap_or(false)
        || std::env::var_os("MEMBRIDGE_PASSPHRASE_FILE")
            .is_some_and(|path| Path::new(&path).exists())
}

/// Unix key bootstrap: Secret Service by default, Argon2id passphrase fallback.
#[cfg(unix)]
pub fn load_or_create_key(paths: &Paths) -> Result<Zeroizing<Vec<u8>>, KeyError> {
    match key_backend(paths) {
        KeyBackend::SecretService => load_or_create_secret_service_key(paths),
        KeyBackend::Passphrase => load_or_create_passphrase_key(paths),
    }
}

#[cfg(unix)]
fn load_or_create_secret_service_key(paths: &Paths) -> Result<Zeroizing<Vec<u8>>, KeyError> {
    let entry = keyring::Entry::new("membridge", "database-key-v1")
        .map_err(|error| KeyError::Keyring(error.to_string()))?;
    match entry.get_secret() {
        Ok(secret) => {
            if secret.len() != 32 {
                return Err(KeyError::WrongKeyLength(secret.len()));
            }
            Ok(Zeroizing::new(secret))
        }
        Err(error) => {
            if paths.db_path.exists() {
                return Err(KeyError::Keyring(format!(
                    "no database key in Secret Service for an existing database: {error}"
                )));
            }
            let mut generated = Zeroizing::new(vec![0_u8; 32]);
            rand::rng().fill_bytes(generated.as_mut_slice());
            entry
                .set_secret(generated.as_slice())
                .map_err(|error| KeyError::Keyring(error.to_string()))?;
            Ok(generated)
        }
    }
}

#[cfg(unix)]
fn load_or_create_passphrase_key(paths: &Paths) -> Result<Zeroizing<Vec<u8>>, KeyError> {
    let passphrase = read_passphrase()?;
    if paths.passphrase_key_path.exists() {
        let blob = fs::read(&paths.passphrase_key_path)?;
        return unwrap_key_with_passphrase(&blob, passphrase.as_str());
    }

    let mut generated = Zeroizing::new(vec![0_u8; 32]);
    rand::rng().fill_bytes(generated.as_mut_slice());
    let blob = wrap_key_with_passphrase(generated.as_slice(), passphrase.as_str())?;
    match write_private_file_new(&paths.passphrase_key_path, &blob) {
        Ok(()) => Ok(generated),
        Err(KeyError::Io(error)) if error.kind() == io::ErrorKind::AlreadyExists => {
            let blob = fs::read(&paths.passphrase_key_path)?;
            unwrap_key_with_passphrase(&blob, passphrase.as_str())
        }
        Err(error) => Err(error),
    }
}

#[cfg(unix)]
fn read_passphrase() -> Result<Zeroizing<String>, KeyError> {
    if let Ok(value) = std::env::var("MEMBRIDGE_PASSPHRASE") {
        let value = value.trim().to_owned();
        if !value.is_empty() {
            return Ok(Zeroizing::new(value));
        }
    }
    if let Some(path) = std::env::var_os("MEMBRIDGE_PASSPHRASE_FILE") {
        let contents = fs::read_to_string(path)?;
        let value = contents
            .lines()
            .map(str::trim)
            .find(|line| !line.is_empty() && !line.starts_with('#'))
            .ok_or(KeyError::PassphraseRequired)?;
        return Ok(Zeroizing::new(value.to_owned()));
    }
    Err(KeyError::PassphraseRequired)
}

/// Wrap a 32-byte database key with Argon2id + ChaCha20-Poly1305.
pub fn wrap_key_with_passphrase(key: &[u8], passphrase: &str) -> Result<Vec<u8>, KeyError> {
    if key.len() != 32 {
        return Err(KeyError::WrongKeyLength(key.len()));
    }
    let mut salt = [0_u8; PASSPHRASE_SALT];
    let mut nonce_bytes = [0_u8; PASSPHRASE_NONCE];
    rand::rng().fill_bytes(&mut salt);
    rand::rng().fill_bytes(&mut nonce_bytes);

    let mut derived = Zeroizing::new([0_u8; 32]);
    Argon2::default()
        .hash_password_into(passphrase.as_bytes(), &salt, derived.as_mut())
        .map_err(|_| KeyError::InvalidPassphrase)?;
    let cipher = ChaCha20Poly1305::new_from_slice(derived.as_ref())
        .map_err(|_| KeyError::InvalidPassphrase)?;
    let nonce = Nonce::from_slice(&nonce_bytes);
    let ciphertext = cipher
        .encrypt(nonce, key)
        .map_err(|_| KeyError::InvalidPassphrase)?;

    let mut blob = Vec::with_capacity(5 + PASSPHRASE_SALT + PASSPHRASE_NONCE + ciphertext.len());
    blob.extend_from_slice(PASSPHRASE_MAGIC);
    blob.extend_from_slice(&salt);
    blob.extend_from_slice(&nonce_bytes);
    blob.extend_from_slice(&ciphertext);
    Ok(blob)
}

/// Unwrap a passphrase-encrypted database key.
pub fn unwrap_key_with_passphrase(
    blob: &[u8],
    passphrase: &str,
) -> Result<Zeroizing<Vec<u8>>, KeyError> {
    let minimum = 5 + PASSPHRASE_SALT + PASSPHRASE_NONCE + 32 + PASSPHRASE_TAG;
    if blob.len() != minimum || &blob[..5] != PASSPHRASE_MAGIC {
        return Err(KeyError::MalformedPassphraseKey);
    }
    let salt = &blob[5..5 + PASSPHRASE_SALT];
    let nonce_bytes = &blob[5 + PASSPHRASE_SALT..5 + PASSPHRASE_SALT + PASSPHRASE_NONCE];
    let ciphertext = &blob[5 + PASSPHRASE_SALT + PASSPHRASE_NONCE..];

    let mut derived = Zeroizing::new([0_u8; 32]);
    Argon2::default()
        .hash_password_into(passphrase.as_bytes(), salt, derived.as_mut())
        .map_err(|_| KeyError::InvalidPassphrase)?;
    let cipher = ChaCha20Poly1305::new_from_slice(derived.as_ref())
        .map_err(|_| KeyError::InvalidPassphrase)?;
    let plaintext = cipher
        .decrypt(Nonce::from_slice(nonce_bytes), ciphertext)
        .map_err(|_| KeyError::InvalidPassphrase)?;
    if plaintext.len() != 32 {
        return Err(KeyError::WrongKeyLength(plaintext.len()));
    }
    Ok(Zeroizing::new(plaintext))
}

/// Create a fresh 256-bit bearer token and persist it for the current user.
///
/// The token itself is returned to the daemon in memory; only the file path is
/// ever printed or logged.
pub fn create_session_token(paths: &Paths) -> Result<Zeroizing<String>, KeyError> {
    let mut bytes = Zeroizing::new(vec![0_u8; 32]);
    rand::rng().fill_bytes(bytes.as_mut_slice());
    let token = Zeroizing::new(hex::encode(bytes.as_slice()));
    write_private_file(&paths.token_path, token.as_bytes())?;
    Ok(token)
}

/// Read a token file, ignoring blank lines and comments.
pub fn read_token(path: &Path) -> Result<Zeroizing<String>, KeyError> {
    let contents = fs::read_to_string(path)?;
    let line = contents
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty() && !line.starts_with('#'))
        .ok_or(KeyError::EmptyToken)?;

    if line.len() < 16 || !line.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err(KeyError::InvalidToken);
    }

    Ok(Zeroizing::new(line.to_owned()))
}

/// Export the database key as an explicit recovery artifact.
///
/// The file contains the raw key and is therefore as sensitive as the database.
/// It is written once, with a current-user-only DACL, and is never printed.
pub fn export_recovery(paths: &Paths, out: &Path) -> Result<(), KeyError> {
    if out.exists() {
        return Err(KeyError::RecoveryExists(out.to_path_buf()));
    }
    let key = load_or_create_key(paths)?;
    let body = format!("membridge-recovery-v1\n{}\n", hex::encode(key.as_slice()));
    write_private_file_new(out, body.as_bytes())
}

/// Read a recovery artifact and re-wrap the key with DPAPI.
#[cfg(windows)]
pub fn restore_recovery(paths: &Paths, recovery_file: &Path, force: bool) -> Result<(), KeyError> {
    if paths.key_path.exists() && !force {
        return Err(KeyError::KeyExists(paths.key_path.clone()));
    }
    let key = read_recovery_file(recovery_file)?;
    let wrapped = dpapi::protect(key.as_slice())?;
    write_private_file(&paths.key_path, &wrapped)?;
    Ok(())
}

/// Read a recovery artifact and store it in the selected Linux backend.
#[cfg(unix)]
pub fn restore_recovery(paths: &Paths, recovery_file: &Path, force: bool) -> Result<(), KeyError> {
    let key = read_recovery_file(recovery_file)?;
    match key_backend(paths) {
        KeyBackend::SecretService => {
            let entry = keyring::Entry::new("membridge", "database-key-v1")
                .map_err(|error| KeyError::Keyring(error.to_string()))?;
            if entry.get_secret().is_ok() && !force {
                return Err(KeyError::Keyring(
                    "database key already exists in Secret Service; pass --force to replace"
                        .to_owned(),
                ));
            }
            entry
                .set_secret(key.as_slice())
                .map_err(|error| KeyError::Keyring(error.to_string()))?;
        }
        KeyBackend::Passphrase => {
            if paths.passphrase_key_path.exists() && !force {
                return Err(KeyError::KeyExists(paths.passphrase_key_path.clone()));
            }
            let passphrase = read_passphrase()?;
            let wrapped = wrap_key_with_passphrase(key.as_slice(), passphrase.as_str())?;
            write_private_file(&paths.passphrase_key_path, &wrapped)?;
        }
    }
    Ok(())
}

/// Read a recovery artifact into zeroizing memory.
pub fn read_recovery_file(path: &Path) -> Result<Zeroizing<Vec<u8>>, KeyError> {
    let contents = fs::read_to_string(path)?;
    let mut lines = contents.lines().map(str::trim);
    if lines.next() != Some("membridge-recovery-v1") {
        return Err(KeyError::InvalidRecovery);
    }
    let hex_key = lines.next().ok_or(KeyError::InvalidRecovery)?;
    if hex_key.len() != 64 || !hex_key.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err(KeyError::InvalidRecovery);
    }
    let bytes = hex::decode(hex_key).map_err(|_| KeyError::InvalidRecovery)?;
    if bytes.len() != 32 {
        return Err(KeyError::InvalidRecovery);
    }
    Ok(Zeroizing::new(bytes))
}

/// Atomically replace a private file and apply the current-user DACL.
fn write_private_file(path: &Path, bytes: &[u8]) -> Result<(), KeyError> {
    let temp = path.with_extension(format!("tmp-{}", ids::ulid()));
    let result = (|| -> Result<(), KeyError> {
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut file = options.open(&temp)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        drop(file);
        restrict_to_current_user(&temp)?;

        match fs::rename(&temp, path) {
            Ok(()) => Ok(()),
            Err(_) if path.exists() => {
                // Windows normally replaces on rename; fall back defensively.
                fs::remove_file(path)?;
                fs::rename(&temp, path)?;
                Ok(())
            }
            Err(error) => Err(KeyError::Io(error)),
        }
    })();

    if result.is_err() {
        let _ = fs::remove_file(&temp);
    }
    result
}

/// Public wrapper for writing a new current-user-only file.
pub fn write_private_file_once(path: &Path, bytes: &[u8]) -> Result<(), KeyError> {
    write_private_file_new(path, bytes)
}

/// Create a new private file without overwriting an existing artifact.
fn write_private_file_new(path: &Path, bytes: &[u8]) -> Result<(), KeyError> {
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(path)?;
    let result = (|| -> io::Result<()> {
        file.write_all(bytes)?;
        file.sync_all()?;
        drop(file);
        restrict_to_current_user(path)?;
        Ok(())
    })();
    if let Err(error) = result {
        let _ = fs::remove_file(path);
        return Err(KeyError::Io(error));
    }
    Ok(())
}

#[cfg(windows)]
fn restrict_to_current_user(path: &Path) -> io::Result<()> {
    use std::ffi::c_void;
    use std::os::windows::ffi::OsStrExt;
    use std::ptr;

    use windows_sys::Win32::Foundation::LocalFree;
    use windows_sys::Win32::Security::Authorization::{
        ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1,
    };
    use windows_sys::Win32::Security::{DACL_SECURITY_INFORMATION, SetFileSecurityW};

    // Owner Rights (OW) resolves to the object's owner. System and
    // Administrators retain their inherent ability to take ownership, but no
    // other interactive account gets access through this DACL.
    let sddl: Vec<u16> = "D:P(A;;FA;;;OW)\0".encode_utf16().collect();
    let mut descriptor: *mut c_void = ptr::null_mut();
    let ok = unsafe {
        ConvertStringSecurityDescriptorToSecurityDescriptorW(
            sddl.as_ptr(),
            SDDL_REVISION_1,
            &mut descriptor,
            ptr::null_mut(),
        )
    };
    if ok == 0 {
        return Err(io::Error::last_os_error());
    }

    let wide_path: Vec<u16> = path
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    let ok = unsafe { SetFileSecurityW(wide_path.as_ptr(), DACL_SECURITY_INFORMATION, descriptor) };
    let set_error = (ok == 0).then(io::Error::last_os_error);
    unsafe {
        LocalFree(descriptor);
    }

    match set_error {
        Some(error) => Err(error),
        None => Ok(()),
    }
}

#[cfg(unix)]
fn restrict_to_current_user(path: &Path) -> io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(path, fs::Permissions::from_mode(0o600))
}

#[cfg(not(any(windows, unix)))]
fn restrict_to_current_user(_path: &Path) -> io::Result<()> {
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::{
        Paths, create_session_token, read_recovery_file, read_token, unwrap_key_with_passphrase,
        wrap_key_with_passphrase,
    };
    #[cfg(windows)]
    use super::{export_recovery, load_or_create_key, restore_recovery};
    use crate::ids;

    fn temp_paths() -> Paths {
        let dir = std::env::temp_dir().join(format!("membridge-keys-{}", ids::ulid()));
        Paths::resolve(Some(&dir)).unwrap()
    }

    #[cfg(windows)]
    #[test]
    fn dpapi_key_is_stable_and_not_plaintext() {
        let paths = temp_paths();
        let first = load_or_create_key(&paths).unwrap();
        let second = load_or_create_key(&paths).unwrap();
        assert_eq!(first.as_slice(), second.as_slice());
        assert_eq!(first.len(), 32);

        let stored = fs::read(&paths.key_path).unwrap();
        assert_ne!(stored.as_slice(), first.as_slice());
        assert!(stored.len() > first.len());
    }

    #[test]
    fn token_round_trip() {
        let paths = temp_paths();
        let token = create_session_token(&paths).unwrap();
        assert_eq!(token.len(), 64);
        let read = read_token(&paths.token_path).unwrap();
        assert_eq!(token.as_str(), read.as_str());
    }

    #[cfg(windows)]
    #[test]
    fn recovery_export_and_restore_round_trip() {
        let paths = temp_paths();
        let original = load_or_create_key(&paths).unwrap();
        let recovery = paths.data_dir.join("recovery.key");
        export_recovery(&paths, &recovery).unwrap();
        assert!(recovery.exists());
        assert!(export_recovery(&paths, &recovery).is_err());

        fs::remove_file(&paths.key_path).unwrap();
        restore_recovery(&paths, &recovery, false).unwrap();
        let restored = load_or_create_key(&paths).unwrap();
        assert_eq!(original.as_slice(), restored.as_slice());

        assert!(restore_recovery(&paths, &recovery, false).is_err());
        restore_recovery(&paths, &recovery, true).unwrap();
    }

    #[test]
    fn passphrase_wrap_round_trip_and_wrong_passphrase() {
        let key = [0x42_u8; 32];
        let blob = wrap_key_with_passphrase(&key, "correct horse battery staple").unwrap();
        assert_ne!(blob.as_slice(), key.as_slice());
        let restored = unwrap_key_with_passphrase(&blob, "correct horse battery staple").unwrap();
        assert_eq!(restored.as_slice(), key.as_slice());
        assert!(unwrap_key_with_passphrase(&blob, "wrong passphrase").is_err());

        let mut tampered = blob;
        let last = tampered.len() - 1;
        tampered[last] ^= 0xff;
        assert!(unwrap_key_with_passphrase(&tampered, "correct horse battery staple").is_err());
    }

    #[test]
    fn rejects_malformed_recovery_file() {
        let paths = temp_paths();
        let recovery = paths.data_dir.join("bad.key");
        fs::write(&recovery, "not-a-recovery-file\n").unwrap();
        assert!(read_recovery_file(&recovery).is_err());
    }
}
