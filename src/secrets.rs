//! Secrets kept in the Windows Credential Manager ("Administrador de
//! credenciales"), never in the artifact store.
//!
//! Each secret is a generic credential named `proyector/<name>`, encrypted by
//! Windows with the user's logon (DPAPI) and visible in Control Panel →
//! Credential Manager → Windows Credentials. The value is stored as UTF-16,
//! like the Credential Manager UI and PowerShell's credential modules expect.
//!
//! Agents ask the user for a secret with a `secret` artifact: the user types it
//! in the window, it goes straight to the Credential Manager, and the agent is
//! only told that it is there. The agent then uses it with
//! `proyector secret run --env VAR=name -- <command>`, so the value never
//! passes through the agent's transcript.

use crate::{
    error::{Error, Result},
    protocol::artifact::is_valid_id,
};

/// Prefix of every credential this program owns.
pub const PREFIX: &str = "proyector/";
/// Values shorter than this are never redacted from artifacts: they would
/// match ordinary words.
pub const MIN_REDACT_CHARS: usize = 6;
/// The Credential Manager stores at most 2560 bytes; UTF-16 halves that.
pub const MAX_VALUE_CHARS: usize = 1280;

#[derive(Debug, Clone, PartialEq)]
pub struct SecretInfo {
    pub name: String,
    pub comment: Option<String>,
    /// RFC 3339, when Windows last wrote it.
    pub updated_at: String,
}

fn check_name(name: &str) -> Result<()> {
    if is_valid_id(name) {
        Ok(())
    } else {
        Err(Error::Invalid(format!("secret name '{name}' must be 1..=64 chars of [A-Za-z0-9._-]")))
    }
}

fn check_value(value: &str) -> Result<()> {
    if value.is_empty() {
        return Err(Error::invalid("the secret is empty"));
    }
    if value.encode_utf16().count() > MAX_VALUE_CHARS {
        return Err(Error::TooLarge(format!("secrets are limited to {MAX_VALUE_CHARS} characters")));
    }
    Ok(())
}

/// Overwrite a string's bytes before it is dropped.
pub fn wipe(value: &mut String) {
    // SAFETY: zero bytes are valid UTF-8.
    for byte in unsafe { value.as_bytes_mut() } {
        unsafe { std::ptr::write_volatile(byte, 0) };
    }
    value.clear();
}

/// Replace every stored secret's value found in `text` with a mask.
pub fn redact(text: &str, values: &[String]) -> Option<String> {
    let mut out = None::<String>;
    let mut values: Vec<&String> = values.iter().filter(|v| v.chars().count() >= MIN_REDACT_CHARS).collect();
    // Longest first: when one secret is the start of another, masking the
    // short one first would leave the rest of the long one readable.
    values.sort_by_key(|v| std::cmp::Reverse(v.len()));
    for value in values {
        let current = out.as_deref().unwrap_or(text);
        if current.contains(value.as_str()) {
            out = Some(current.replace(value.as_str(), "••••••"));
        }
    }
    out
}

pub use imp::{delete, get, is_supported, list, set, values};

#[cfg(windows)]
mod imp {
    use std::{ptr, slice};

    use windows_sys::Win32::{
        Foundation::{ERROR_NOT_FOUND, FILETIME},
        Security::Credentials::{
            CRED_PERSIST_LOCAL_MACHINE, CRED_TYPE_GENERIC, CREDENTIALW, CredDeleteW, CredEnumerateW, CredFree,
            CredReadW, CredWriteW,
        },
    };

    use super::*;

    pub fn is_supported() -> bool {
        true
    }

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(Some(0)).collect()
    }

    fn target(name: &str) -> Vec<u16> {
        wide(&format!("{PREFIX}{name}"))
    }

    fn os_error(what: &str) -> Error {
        Error::Io(format!("Credential Manager: {what}: {}", std::io::Error::last_os_error()))
    }

    fn not_found() -> bool {
        std::io::Error::last_os_error().raw_os_error() == Some(ERROR_NOT_FOUND as i32)
    }

    /// Read a NUL-terminated wide string owned by Windows.
    unsafe fn from_wide(p: *const u16) -> Option<String> {
        if p.is_null() {
            return None;
        }
        let mut len = 0;
        while unsafe { *p.add(len) } != 0 {
            len += 1;
        }
        Some(String::from_utf16_lossy(unsafe { slice::from_raw_parts(p, len) }))
    }

    /// The blob is UTF-16 (written by us or the Credential Manager UI); a blob
    /// of odd length was written as UTF-8 by some other tool.
    fn decode_blob(blob: &[u8]) -> String {
        if blob.len() % 2 == 0 {
            let units: Vec<u16> = blob.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
            if let Ok(s) = String::from_utf16(&units) {
                return s;
            }
        }
        String::from_utf8_lossy(blob).into_owned()
    }

    fn filetime_rfc3339(t: FILETIME) -> String {
        let ticks = (u64::from(t.dwHighDateTime) << 32) | u64::from(t.dwLowDateTime);
        // 100 ns ticks since 1601-01-01.
        let millis = (ticks / 10_000).saturating_sub(11_644_473_600_000);
        crate::time::rfc3339(millis / 1000)
    }

    pub fn set(name: &str, value: &str, comment: Option<&str>) -> Result<()> {
        check_name(name)?;
        check_value(value)?;
        let mut target = target(name);
        let mut user = wide("proyector");
        let mut comment = comment.map(wide);
        let mut blob: Vec<u8> = value.encode_utf16().flat_map(u16::to_le_bytes).collect();
        let credential = CREDENTIALW {
            Type: CRED_TYPE_GENERIC,
            TargetName: target.as_mut_ptr(),
            Comment: comment.as_mut().map_or(ptr::null_mut(), |c| c.as_mut_ptr()),
            CredentialBlobSize: blob.len() as u32,
            CredentialBlob: blob.as_mut_ptr(),
            Persist: CRED_PERSIST_LOCAL_MACHINE,
            UserName: user.as_mut_ptr(),
            ..Default::default()
        };
        // SAFETY: every pointer in `credential` outlives the call.
        let ok = unsafe { CredWriteW(&credential, 0) } != 0;
        for byte in &mut blob {
            unsafe { ptr::write_volatile(byte, 0) };
        }
        if ok { Ok(()) } else { Err(os_error("could not save the secret")) }
    }

    pub fn get(name: &str) -> Result<Option<String>> {
        check_name(name)?;
        let target = target(name);
        let mut credential: *mut CREDENTIALW = ptr::null_mut();
        // SAFETY: on success Windows allocates `credential`; it is freed below.
        if unsafe { CredReadW(target.as_ptr(), CRED_TYPE_GENERIC, 0, &mut credential) } == 0 {
            return if not_found() { Ok(None) } else { Err(os_error("could not read the secret")) };
        }
        let value = unsafe {
            let c = &*credential;
            let blob = if c.CredentialBlob.is_null() {
                &[][..]
            } else {
                slice::from_raw_parts(c.CredentialBlob, c.CredentialBlobSize as usize)
            };
            decode_blob(blob)
        };
        unsafe { CredFree(credential.cast()) };
        Ok(Some(value))
    }

    pub fn delete(name: &str) -> Result<bool> {
        check_name(name)?;
        let target = target(name);
        if unsafe { CredDeleteW(target.as_ptr(), CRED_TYPE_GENERIC, 0) } != 0 {
            return Ok(true);
        }
        if not_found() { Ok(false) } else { Err(os_error("could not delete the secret")) }
    }

    /// Every credential under [`PREFIX`], with the value read only if `values`.
    fn enumerate(mut each: impl FnMut(&CREDENTIALW, String)) -> Result<()> {
        let filter = wide(&format!("{PREFIX}*"));
        let mut count = 0u32;
        let mut list: *mut *mut CREDENTIALW = ptr::null_mut();
        if unsafe { CredEnumerateW(filter.as_ptr(), 0, &mut count, &mut list) } == 0 {
            return if not_found() { Ok(()) } else { Err(os_error("could not list secrets")) };
        }
        for i in 0..count as usize {
            let c = unsafe { &**list.add(i) };
            if c.Type != CRED_TYPE_GENERIC {
                continue;
            }
            let Some(name) = (unsafe { from_wide(c.TargetName) }).and_then(|t| t.strip_prefix(PREFIX).map(str::to_string))
            else {
                continue;
            };
            each(c, name);
        }
        unsafe { CredFree(list.cast()) };
        Ok(())
    }

    pub fn list() -> Result<Vec<super::SecretInfo>> {
        let mut out = Vec::new();
        enumerate(|c, name| {
            out.push(super::SecretInfo {
                name,
                comment: unsafe { from_wide(c.Comment) }.filter(|s| !s.is_empty()),
                updated_at: filetime_rfc3339(c.LastWritten),
            });
        })?;
        out.sort_by(|a, b| a.name.cmp(&b.name));
        Ok(out)
    }

    /// Every stored value, to keep them out of published artifacts.
    pub fn values() -> Vec<String> {
        let mut out = Vec::new();
        let _ = enumerate(|c, _| {
            if !c.CredentialBlob.is_null() {
                let blob = unsafe { slice::from_raw_parts(c.CredentialBlob, c.CredentialBlobSize as usize) };
                out.push(decode_blob(blob));
            }
        });
        out
    }
}

#[cfg(not(windows))]
mod imp {
    use super::*;

    fn unsupported() -> Error {
        Error::invalid("secrets live in the Windows Credential Manager, which this platform does not have")
    }

    pub fn is_supported() -> bool {
        false
    }
    pub fn set(name: &str, value: &str, _comment: Option<&str>) -> Result<()> {
        check_name(name)?;
        check_value(value)?;
        Err(unsupported())
    }
    pub fn get(name: &str) -> Result<Option<String>> {
        check_name(name)?;
        Err(unsupported())
    }
    pub fn delete(name: &str) -> Result<bool> {
        check_name(name)?;
        Err(unsupported())
    }
    pub fn list() -> Result<Vec<super::SecretInfo>> {
        Err(unsupported())
    }
    pub fn values() -> Vec<String> {
        Vec::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_secret_that_starts_like_another_leaves_no_tail() {
        let values = ["hunter22".to_string(), "hunter22-and-more".to_string()];
        assert_eq!(redact("a hunter22-and-more b hunter22", &values).unwrap(), "a •••••• b ••••••");
    }

    #[test]
    fn redaction_masks_long_values_only() {
        let values = vec!["ghp_secret123".to_string(), "abc".to_string()];
        assert_eq!(redact("token=ghp_secret123 abc", &values).as_deref(), Some("token=•••••• abc"));
        assert_eq!(redact("nothing here abc", &values), None);
    }

    #[test]
    fn names_and_values_are_checked() {
        assert!(check_name("github-token").is_ok());
        assert!(check_name("../x").is_err());
        assert!(check_value("").is_err());
        assert!(check_value(&"x".repeat(MAX_VALUE_CHARS + 1)).is_err());
    }

    #[test]
    fn wipe_clears() {
        let mut s = String::from("hunter22");
        wipe(&mut s);
        assert!(s.is_empty());
    }

    /// Writes a real credential; Windows only.
    #[cfg(windows)]
    #[test]
    fn roundtrip_in_the_credential_manager() {
        let name = format!("test-{}", crate::storage::random_hex(4));
        set(&name, "valor-ñ-秘密", Some("proyector test")).unwrap();
        assert_eq!(get(&name).unwrap().as_deref(), Some("valor-ñ-秘密"));
        let listed = list().unwrap();
        let info = listed.iter().find(|s| s.name == name).expect("listed");
        assert_eq!(info.comment.as_deref(), Some("proyector test"));
        assert!(values().iter().any(|v| v == "valor-ñ-秘密"));
        assert!(delete(&name).unwrap());
        assert!(!delete(&name).unwrap());
        assert_eq!(get(&name).unwrap(), None);
    }
}
