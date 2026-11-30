//! Windows DPAPI key protection.
//!
//! The SQLite master key is random and never stored in plaintext. DPAPI wraps
//! it for the current Windows user, so a copied database plus key file is not
//! usable from another account or offline on another machine. While the daemon
//! is running the key is in process memory; this protects data at rest, not an
//! active compromise of the user's session.

use thiserror::Error;

#[derive(Debug, Error)]
pub enum DpapiError {
    #[error("DPAPI operation failed with Windows error {0}")]
    Windows(u32),

    #[error("DPAPI returned malformed data")]
    Malformed,

    #[error("plaintext is too large for DPAPI")]
    TooLarge,
}

#[cfg(windows)]
mod platform {
    use std::ffi::c_void;
    use std::ptr;

    use windows_sys::Win32::Foundation::{GetLastError, LocalFree};
    use windows_sys::Win32::Security::Cryptography::{
        CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptProtectData, CryptUnprotectData,
    };
    use zeroize::Zeroizing;

    use super::DpapiError;

    pub fn protect(plaintext: &[u8]) -> Result<Vec<u8>, DpapiError> {
        if u32::try_from(plaintext.len()).is_err() {
            return Err(DpapiError::TooLarge);
        }

        let input = CRYPT_INTEGER_BLOB {
            cbData: plaintext.len() as u32,
            pbData: plaintext.as_ptr().cast_mut(),
        };
        let mut output = CRYPT_INTEGER_BLOB {
            cbData: 0,
            pbData: ptr::null_mut(),
        };

        let ok = unsafe {
            CryptProtectData(
                &input,
                ptr::null(),
                ptr::null(),
                ptr::null(),
                ptr::null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut output,
            )
        };

        if ok == 0 {
            return Err(DpapiError::Windows(unsafe { GetLastError() }));
        }

        let bytes = if output.pbData.is_null() || output.cbData == 0 {
            Vec::new()
        } else {
            unsafe { std::slice::from_raw_parts(output.pbData, output.cbData as usize).to_vec() }
        };

        if !output.pbData.is_null() {
            unsafe {
                LocalFree(output.pbData.cast::<c_void>());
            }
        }

        Ok(bytes)
    }

    pub fn unprotect(ciphertext: &[u8]) -> Result<Zeroizing<Vec<u8>>, DpapiError> {
        if u32::try_from(ciphertext.len()).is_err() {
            return Err(DpapiError::TooLarge);
        }

        let input = CRYPT_INTEGER_BLOB {
            cbData: ciphertext.len() as u32,
            pbData: ciphertext.as_ptr().cast_mut(),
        };
        let mut output = CRYPT_INTEGER_BLOB {
            cbData: 0,
            pbData: ptr::null_mut(),
        };

        let ok = unsafe {
            CryptUnprotectData(
                &input,
                ptr::null_mut(),
                ptr::null(),
                ptr::null(),
                ptr::null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut output,
            )
        };

        if ok == 0 {
            return Err(DpapiError::Windows(unsafe { GetLastError() }));
        }

        if output.pbData.is_null() || output.cbData == 0 {
            return Err(DpapiError::Malformed);
        }

        let bytes = unsafe {
            Zeroizing::new(
                std::slice::from_raw_parts(output.pbData, output.cbData as usize).to_vec(),
            )
        };

        unsafe {
            LocalFree(output.pbData.cast::<c_void>());
        }

        Ok(bytes)
    }
}

#[cfg(not(windows))]
mod platform {
    use zeroize::Zeroizing;

    use super::DpapiError;

    pub fn protect(_plaintext: &[u8]) -> Result<Vec<u8>, DpapiError> {
        Err(DpapiError::Windows(0))
    }

    pub fn unprotect(_ciphertext: &[u8]) -> Result<Zeroizing<Vec<u8>>, DpapiError> {
        Err(DpapiError::Windows(0))
    }
}

pub use platform::{protect, unprotect};
