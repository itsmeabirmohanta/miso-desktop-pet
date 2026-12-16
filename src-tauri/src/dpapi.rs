//! Windows DPAPI (current-user scope). Other platforms report storage as
//! unavailable until a keyring backend is added (see docs/RUST-PORT.md).

#[derive(Debug, PartialEq, Eq)]
pub struct DpapiError;

#[cfg(windows)]
mod imp {
    use super::DpapiError;
    use windows_sys::Win32::Foundation::LocalFree;
    use windows_sys::Win32::Security::Cryptography::{
        CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptProtectData, CryptUnprotectData,
    };

    fn blob(data: &[u8]) -> Result<CRYPT_INTEGER_BLOB, DpapiError> {
        Ok(CRYPT_INTEGER_BLOB {
            cbData: u32::try_from(data.len()).map_err(|_| DpapiError)?,
            pbData: data.as_ptr() as *mut u8,
        })
    }

    /// Copy a DPAPI-allocated output blob and free it.
    ///
    /// SAFETY: `out` must come from a successful DPAPI call.
    unsafe fn take(out: CRYPT_INTEGER_BLOB) -> Vec<u8> {
        unsafe {
            let bytes = std::slice::from_raw_parts(out.pbData, out.cbData as usize).to_vec();
            LocalFree(out.pbData as _);
            bytes
        }
    }

    pub fn protect(data: &[u8], entropy: &[u8]) -> Result<Vec<u8>, DpapiError> {
        let input = blob(data)?;
        let extra = blob(entropy)?;
        let mut out = CRYPT_INTEGER_BLOB {
            cbData: 0,
            pbData: std::ptr::null_mut(),
        };
        // SAFETY: input/entropy borrow live slices for the call; `out` is freed in `take`.
        unsafe {
            let ok = CryptProtectData(
                &input,
                std::ptr::null(),
                if entropy.is_empty() {
                    std::ptr::null()
                } else {
                    &extra
                },
                std::ptr::null(),
                std::ptr::null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut out,
            );
            if ok == 0 || out.pbData.is_null() {
                return Err(DpapiError);
            }
            Ok(take(out))
        }
    }

    pub fn unprotect(data: &[u8], entropy: &[u8]) -> Result<Vec<u8>, DpapiError> {
        let input = blob(data)?;
        let extra = blob(entropy)?;
        let mut out = CRYPT_INTEGER_BLOB {
            cbData: 0,
            pbData: std::ptr::null_mut(),
        };
        // SAFETY: as in `protect`.
        unsafe {
            let ok = CryptUnprotectData(
                &input,
                std::ptr::null_mut(),
                if entropy.is_empty() {
                    std::ptr::null()
                } else {
                    &extra
                },
                std::ptr::null(),
                std::ptr::null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut out,
            );
            if ok == 0 || out.pbData.is_null() {
                return Err(DpapiError);
            }
            Ok(take(out))
        }
    }
}

#[cfg(not(windows))]
mod imp {
    use super::DpapiError;
    pub fn protect(_: &[u8], _: &[u8]) -> Result<Vec<u8>, DpapiError> {
        Err(DpapiError)
    }
    pub fn unprotect(_: &[u8], _: &[u8]) -> Result<Vec<u8>, DpapiError> {
        Err(DpapiError)
    }
}

pub use imp::{protect, unprotect};

#[cfg(all(test, windows))]
mod tests {
    #[test]
    fn round_trip_requires_matching_entropy() {
        let sealed = super::protect(b"secret", b"miso").unwrap();
        assert_ne!(sealed, b"secret");
        assert_eq!(super::unprotect(&sealed, b"miso").unwrap(), b"secret");
        assert!(super::unprotect(&sealed, b"other").is_err());
    }
}
