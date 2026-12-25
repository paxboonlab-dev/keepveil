//! Biometric (macOS Touch ID) master password storage backed by the macOS Data Protection
//! Keychain and `SecAccessControl` (`kSecAccessControlBiometryCurrentSet`).
//!
//! Enrolling or removing biometrics invalidates stored items automatically at the OS layer.
//! Unsigned local dev builds lack the `keychain-access-groups` entitlement and receive
//! `errSecMissingEntitlement` (-34018), which we probe non-interactively and report cleanly.

use std::fmt;

use serde::Serialize;
use sha2::{Digest, Sha256};
use zeroize::Zeroizing;

use crate::settings::{Settings, SyncMode};

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BiometricStatus {
    pub supported: bool,
    pub available: bool,
    pub needs_signing: bool,
    pub enabled: bool,
    pub invalidated: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub biometry_name: Option<String>,
}

#[derive(Debug, Clone)]
pub struct ProbeResult {
    pub supported: bool,
    pub hardware_available: bool,
    pub biometry_name: Option<String>,
    pub entitled: bool,
    pub has_item: bool,
}

#[derive(Debug, Clone)]
pub enum BiometricError {
    NotSupported,
    Unavailable(String),
    MissingEntitlement,
    Cancelled,
    NotFound,
    AuthFailed(String),
    Other(String),
}

impl fmt::Display for BiometricError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            BiometricError::NotSupported => write!(f, "biometric unlock is not supported on this platform"),
            BiometricError::Unavailable(msg) => write!(f, "biometric authentication unavailable: {msg}"),
            BiometricError::MissingEntitlement => {
                write!(f, "macOS Data Protection Keychain requires a signed build with a provisioning profile")
            }
            BiometricError::Cancelled => write!(f, "biometric authentication cancelled"),
            BiometricError::NotFound => write!(f, "biometric credential not found"),
            BiometricError::AuthFailed(msg) => write!(f, "biometric authentication failed: {msg}"),
            BiometricError::Other(msg) => write!(f, "{msg}"),
        }
    }
}

impl std::error::Error for BiometricError {}

/// Compute a stable, per-vault Keychain account key from the current settings.
pub fn vault_key(settings: &Settings) -> Option<String> {
    match settings.vault.mode {
        SyncMode::Folder => {
            let raw = settings.vault.path.as_deref()?.trim();
            if raw.is_empty() {
                return None;
            }
            let path = std::fs::canonicalize(raw)
                .map(|p| p.to_string_lossy().into_owned())
                .unwrap_or_else(|_| raw.to_string());
            let mut hasher = Sha256::new();
            hasher.update(b"folder\0");
            hasher.update(path.as_bytes());
            Some(format!("v1:{:x}", hasher.finalize()))
        }
        SyncMode::Webdav => {
            let w = settings.vault.webdav.as_ref()?;
            let url = w.url.trim().trim_end_matches('/');
            if url.is_empty() {
                return None;
            }
            let mut hasher = Sha256::new();
            hasher.update(b"webdav\0");
            hasher.update(url.as_bytes());
            hasher.update(b"\0");
            hasher.update(w.username.as_bytes());
            hasher.update(b"\0");
            hasher.update(w.remote_path.trim_start_matches('/').as_bytes());
            Some(format!("v1:{:x}", hasher.finalize()))
        }
    }
}

pub fn probe(account: Option<&str>) -> ProbeResult {
    imp::probe(account)
}

pub fn authenticate_and_store(account: &str, password: &str, reason: &str) -> Result<(), BiometricError> {
    imp::authenticate_and_store(account, password, reason)
}

pub fn store(account: &str, password: &str) -> Result<(), BiometricError> {
    imp::store(account, password)
}

pub fn retrieve(account: &str, reason: &str) -> Result<Zeroizing<String>, BiometricError> {
    imp::retrieve(account, reason)
}

pub fn delete(account: &str) -> Result<(), BiometricError> {
    imp::delete(account)
}

#[cfg(target_os = "macos")]
mod imp {
    use std::ffi::c_void;
    use std::sync::mpsc;

    use block2::RcBlock;
    use objc2::rc::Retained;
    use objc2::runtime::{AnyObject, Bool};
    use objc2::{class, msg_send};
    use objc2_foundation::NSString;
    use zeroize::Zeroizing;

    use super::{BiometricError, ProbeResult};

    const SERVICE: &str = "com.keepveil.app.biometric";
    const PROBE_ACCOUNT: &str = "__keepveil_entitlement_probe__";

    const LA_POLICY_BIOMETRICS: isize = 1;
    const LA_BIOMETRY_TOUCH_ID: isize = 1;
    const LA_BIOMETRY_FACE_ID: isize = 2;
    const LA_BIOMETRY_OPTIC_ID: isize = 4;

    const LA_ERR_USER_CANCEL: isize = -2;
    const LA_ERR_USER_FALLBACK: isize = -3;
    const LA_ERR_SYSTEM_CANCEL: isize = -4;
    const LA_ERR_APP_CANCEL: isize = -9;

    const K_CF_STRING_ENCODING_UTF8: u32 = 0x0800_0100;
    const K_SEC_ACCESS_CONTROL_BIOMETRY_CURRENT_SET: usize = 1 << 3;

    const ERR_SEC_SUCCESS: i32 = 0;
    const ERR_SEC_USER_CANCELED: i32 = -128;
    const ERR_SEC_AUTH_FAILED: i32 = -25293;
    const ERR_SEC_ITEM_NOT_FOUND: i32 = -25300;
    const ERR_SEC_INTERACTION_NOT_ALLOWED: i32 = -25308;
    const ERR_SEC_MISSING_ENTITLEMENT: i32 = -34018;

    #[link(name = "CoreFoundation", kind = "framework")]
    extern "C" {
        static kCFTypeDictionaryKeyCallBacks: c_void;
        static kCFTypeDictionaryValueCallBacks: c_void;
        static kCFBooleanTrue: *const c_void;

        fn CFRelease(cf: *const c_void);
        fn CFDictionaryCreate(
            allocator: *const c_void,
            keys: *const *const c_void,
            values: *const *const c_void,
            num_values: isize,
            key_callbacks: *const c_void,
            value_callbacks: *const c_void,
        ) -> *const c_void;
        fn CFStringCreateWithBytes(
            allocator: *const c_void,
            bytes: *const u8,
            num_bytes: isize,
            encoding: u32,
            is_external_representation: u8,
        ) -> *const c_void;
        fn CFDataCreate(allocator: *const c_void, bytes: *const u8, length: isize) -> *const c_void;
        fn CFDataGetBytePtr(the_data: *const c_void) -> *const u8;
        fn CFDataGetLength(the_data: *const c_void) -> isize;
        fn CFErrorGetCode(err: *const c_void) -> isize;
    }

    #[link(name = "Security", kind = "framework")]
    extern "C" {
        static kSecClass: *const c_void;
        static kSecClassGenericPassword: *const c_void;
        static kSecAttrService: *const c_void;
        static kSecAttrAccount: *const c_void;
        static kSecValueData: *const c_void;
        static kSecReturnData: *const c_void;
        static kSecMatchLimit: *const c_void;
        static kSecMatchLimitOne: *const c_void;
        static kSecAttrAccessControl: *const c_void;
        static kSecAttrAccessibleWhenPasscodeSetThisDeviceOnly: *const c_void;
        static kSecUseAuthenticationContext: *const c_void;
        static kSecUseDataProtectionKeychain: *const c_void;

        fn SecAccessControlCreateWithFlags(
            allocator: *const c_void,
            protection: *const c_void,
            flags: usize,
            error: *mut *const c_void,
        ) -> *const c_void;
        fn SecItemAdd(attributes: *const c_void, result: *mut *const c_void) -> i32;
        fn SecItemCopyMatching(query: *const c_void, result: *mut *const c_void) -> i32;
        fn SecItemDelete(query: *const c_void) -> i32;
    }

    #[link(name = "LocalAuthentication", kind = "framework")]
    extern "C" {}

    struct CfRef(*const c_void);

    impl CfRef {
        fn new(ptr: *const c_void) -> Self {
            Self(ptr)
        }

        fn as_ptr(&self) -> *const c_void {
            self.0
        }
    }

    impl Drop for CfRef {
        fn drop(&mut self) {
            if !self.0.is_null() {
                unsafe { CFRelease(self.0) };
            }
        }
    }

    fn cf_string(s: &str) -> Result<CfRef, BiometricError> {
        let ptr = unsafe {
            CFStringCreateWithBytes(
                std::ptr::null(),
                s.as_ptr(),
                s.len() as isize,
                K_CF_STRING_ENCODING_UTF8,
                0,
            )
        };
        if ptr.is_null() {
            Err(BiometricError::Other("failed to allocate CFString".into()))
        } else {
            Ok(CfRef::new(ptr))
        }
    }

    fn cf_data(bytes: &[u8]) -> Result<CfRef, BiometricError> {
        let ptr = unsafe { CFDataCreate(std::ptr::null(), bytes.as_ptr(), bytes.len() as isize) };
        if ptr.is_null() {
            Err(BiometricError::Other("failed to allocate CFData".into()))
        } else {
            Ok(CfRef::new(ptr))
        }
    }

    fn cf_dict(pairs: &[(*const c_void, *const c_void)]) -> Result<CfRef, BiometricError> {
        let keys: Vec<*const c_void> = pairs.iter().map(|(k, _)| *k).collect();
        let vals: Vec<*const c_void> = pairs.iter().map(|(_, v)| *v).collect();
        let ptr = unsafe {
            CFDictionaryCreate(
                std::ptr::null(),
                keys.as_ptr(),
                vals.as_ptr(),
                pairs.len() as isize,
                &kCFTypeDictionaryKeyCallBacks,
                &kCFTypeDictionaryValueCallBacks,
            )
        };
        if ptr.is_null() {
            Err(BiometricError::Other("failed to allocate CFDictionary".into()))
        } else {
            Ok(CfRef::new(ptr))
        }
    }

    fn create_la_context() -> Result<Retained<AnyObject>, BiometricError> {
        let cls = class!(LAContext);
        unsafe {
            let raw: *mut AnyObject = msg_send![cls, new];
            Retained::from_raw(raw).ok_or_else(|| BiometricError::Other("failed to create LAContext".into()))
        }
    }

    fn biometry_name(kind: isize) -> Option<String> {
        match kind {
            LA_BIOMETRY_TOUCH_ID => Some("Touch ID".into()),
            LA_BIOMETRY_FACE_ID => Some("Face ID".into()),
            LA_BIOMETRY_OPTIC_ID => Some("Optic ID".into()),
            _ => None,
        }
    }

    fn hardware_biometry() -> (bool, Option<String>) {
        let Ok(ctx) = create_la_context() else {
            return (false, None);
        };
        let can: Bool = unsafe {
            msg_send![
                &*ctx,
                canEvaluatePolicy: LA_POLICY_BIOMETRICS,
                error: std::ptr::null_mut::<*mut AnyObject>()
            ]
        };
        let kind: isize = unsafe { msg_send![&*ctx, biometryType] };
        (can.as_bool(), biometry_name(kind))
    }

    fn map_os_status(status: i32) -> BiometricError {
        match status {
            ERR_SEC_USER_CANCELED => BiometricError::Cancelled,
            ERR_SEC_ITEM_NOT_FOUND => BiometricError::NotFound,
            ERR_SEC_MISSING_ENTITLEMENT => BiometricError::MissingEntitlement,
            ERR_SEC_AUTH_FAILED => BiometricError::AuthFailed(format!("OSStatus {status}")),
            _ => BiometricError::Other(format!("Keychain error (OSStatus {status})")),
        }
    }

    fn base_query_pairs(
        service: &CfRef,
        account: &CfRef,
    ) -> [(*const c_void, *const c_void); 4] {
        unsafe {
            [
                (kSecClass, kSecClassGenericPassword),
                (kSecAttrService, service.as_ptr()),
                (kSecAttrAccount, account.as_ptr()),
                (kSecUseDataProtectionKeychain, kCFBooleanTrue),
            ]
        }
    }

    pub fn probe(account: Option<&str>) -> ProbeResult {
        let (hardware_available, biometry_name) = hardware_biometry();
        let Ok(ctx) = create_la_context() else {
            return ProbeResult {
                supported: true,
                hardware_available,
                biometry_name,
                entitled: false,
                has_item: false,
            };
        };
        unsafe {
            let _: () = msg_send![&*ctx, setInteractionNotAllowed: Bool::YES];
        }
        let Ok(service) = cf_string(SERVICE) else {
            return ProbeResult {
                supported: true,
                hardware_available,
                biometry_name,
                entitled: false,
                has_item: false,
            };
        };
        let Ok(acct) = cf_string(account.unwrap_or(PROBE_ACCOUNT)) else {
            return ProbeResult {
                supported: true,
                hardware_available,
                biometry_name,
                entitled: false,
                has_item: false,
            };
        };

        let ctx_ptr = Retained::as_ptr(&ctx) as *const c_void;
        let base = base_query_pairs(&service, &acct);
        let pairs = unsafe {
            [
                base[0],
                base[1],
                base[2],
                base[3],
                (kSecReturnData, kCFBooleanTrue),
                (kSecMatchLimit, kSecMatchLimitOne),
                (kSecUseAuthenticationContext, ctx_ptr),
            ]
        };
        let Ok(query) = cf_dict(&pairs) else {
            return ProbeResult {
                supported: true,
                hardware_available,
                biometry_name,
                entitled: false,
                has_item: false,
            };
        };

        let mut out: *const c_void = std::ptr::null();
        let status = unsafe { SecItemCopyMatching(query.as_ptr(), &mut out) };
        let _out_guard = CfRef::new(out);

        match status {
            ERR_SEC_MISSING_ENTITLEMENT => ProbeResult {
                supported: true,
                hardware_available,
                biometry_name,
                entitled: false,
                has_item: false,
            },
            ERR_SEC_ITEM_NOT_FOUND => ProbeResult {
                supported: true,
                hardware_available,
                biometry_name,
                entitled: true,
                has_item: false,
            },
            ERR_SEC_INTERACTION_NOT_ALLOWED | ERR_SEC_SUCCESS => ProbeResult {
                supported: true,
                hardware_available,
                biometry_name,
                entitled: true,
                has_item: account.is_some(),
            },
            other => {
                tracing::warn!("unexpected OSStatus during Data Protection Keychain probe: {other}");
                ProbeResult {
                    supported: true,
                    hardware_available,
                    biometry_name,
                    entitled: true,
                    has_item: false,
                }
            }
        }
    }

    pub fn authenticate_and_store(account: &str, password: &str, reason: &str) -> Result<(), BiometricError> {
        let ctx = create_la_context()?;
        let empty = NSString::from_str("");
        let ns_reason = NSString::from_str(reason);
        unsafe {
            let _: () = msg_send![&*ctx, setLocalizedFallbackTitle: &*empty];
            let can: Bool = msg_send![
                &*ctx,
                canEvaluatePolicy: LA_POLICY_BIOMETRICS,
                error: std::ptr::null_mut::<*mut AnyObject>()
            ];
            if !can.as_bool() {
                return Err(BiometricError::Unavailable("biometry is not available or enrolled".into()));
            }
        }

        let (tx, rx) = mpsc::channel::<Result<(), BiometricError>>();
        let block = RcBlock::new(move |success: Bool, err: *mut AnyObject| {
            let res = if success.as_bool() {
                Ok(())
            } else if !err.is_null() {
                let code: isize = unsafe { msg_send![err, code] };
                match code {
                    LA_ERR_USER_CANCEL | LA_ERR_USER_FALLBACK | LA_ERR_SYSTEM_CANCEL | LA_ERR_APP_CANCEL => {
                        Err(BiometricError::Cancelled)
                    }
                    _ => Err(BiometricError::AuthFailed(format!("LAError {code}"))),
                }
            } else {
                Err(BiometricError::AuthFailed("unknown error".into()))
            };
            let _ = tx.send(res);
        });

        unsafe {
            let _: () = msg_send![
                &*ctx,
                evaluatePolicy: LA_POLICY_BIOMETRICS,
                localizedReason: &*ns_reason,
                reply: &*block
            ];
        }

        rx.recv()
            .map_err(|_| BiometricError::Other("biometric evaluation channel closed".into()))??;

        store_with_context(account, password, Some(&ctx))
    }

    pub fn store(account: &str, password: &str) -> Result<(), BiometricError> {
        store_with_context(account, password, None)
    }

    fn store_with_context(
        account: &str,
        password: &str,
        ctx: Option<&Retained<AnyObject>>,
    ) -> Result<(), BiometricError> {
        let service = cf_string(SERVICE)?;
        let acct = cf_string(account)?;
        let data = cf_data(password.as_bytes())?;

        // Delete any existing entry first so SecItemAdd replaces cleanly.
        let del_pairs = base_query_pairs(&service, &acct);
        let del_query = cf_dict(&del_pairs)?;
        unsafe {
            let _ = SecItemDelete(del_query.as_ptr());
        }

        let mut cf_err: *const c_void = std::ptr::null();
        let ac_ptr = unsafe {
            SecAccessControlCreateWithFlags(
                std::ptr::null(),
                kSecAttrAccessibleWhenPasscodeSetThisDeviceOnly,
                K_SEC_ACCESS_CONTROL_BIOMETRY_CURRENT_SET,
                &mut cf_err,
            )
        };
        let _err_guard = CfRef::new(cf_err);
        if ac_ptr.is_null() {
            let code = if !cf_err.is_null() {
                unsafe { CFErrorGetCode(cf_err) }
            } else {
                0
            };
            return Err(BiometricError::Other(format!(
                "SecAccessControlCreateWithFlags failed (code {code})"
            )));
        }
        let access_control = CfRef::new(ac_ptr);

        let base = base_query_pairs(&service, &acct);
        let mut pairs = Vec::with_capacity(7);
        pairs.extend_from_slice(&base);
        unsafe {
            pairs.push((kSecAttrAccessControl, access_control.as_ptr()));
            pairs.push((kSecValueData, data.as_ptr()));
            if let Some(c) = ctx {
                pairs.push((kSecUseAuthenticationContext, Retained::as_ptr(c) as *const c_void));
            }
        }
        let attrs = cf_dict(&pairs)?;

        let status = unsafe { SecItemAdd(attrs.as_ptr(), std::ptr::null_mut()) };
        if status == ERR_SEC_SUCCESS {
            Ok(())
        } else {
            Err(map_os_status(status))
        }
    }

    pub fn retrieve(account: &str, reason: &str) -> Result<Zeroizing<String>, BiometricError> {
        let ctx = create_la_context()?;
        let ns_reason = NSString::from_str(reason);
        let empty = NSString::from_str("");
        unsafe {
            let _: () = msg_send![&*ctx, setLocalizedReason: &*ns_reason];
            let _: () = msg_send![&*ctx, setLocalizedFallbackTitle: &*empty];
        }

        let service = cf_string(SERVICE)?;
        let acct = cf_string(account)?;
        let base = base_query_pairs(&service, &acct);
        let pairs = unsafe {
            [
                base[0],
                base[1],
                base[2],
                base[3],
                (kSecReturnData, kCFBooleanTrue),
                (kSecMatchLimit, kSecMatchLimitOne),
                (kSecUseAuthenticationContext, Retained::as_ptr(&ctx) as *const c_void),
            ]
        };
        let query = cf_dict(&pairs)?;

        let mut out: *const c_void = std::ptr::null();
        let status = unsafe { SecItemCopyMatching(query.as_ptr(), &mut out) };
        let out_guard = CfRef::new(out);

        if status != ERR_SEC_SUCCESS {
            return Err(map_os_status(status));
        }
        if out_guard.as_ptr().is_null() {
            return Err(BiometricError::NotFound);
        }

        let bytes = unsafe {
            let len = CFDataGetLength(out_guard.as_ptr());
            let ptr = CFDataGetBytePtr(out_guard.as_ptr());
            if len < 0 || (len > 0 && ptr.is_null()) {
                return Err(BiometricError::Other("invalid CFData returned from Keychain".into()));
            }
            let slice = if len == 0 {
                &[]
            } else {
                std::slice::from_raw_parts(ptr, len as usize)
            };
            Zeroizing::new(slice.to_vec())
        };

        let s = std::str::from_utf8(&bytes)
            .map_err(|_| BiometricError::Other("stored biometric password is not valid UTF-8".into()))?;
        Ok(Zeroizing::new(s.to_owned()))
    }

    pub fn delete(account: &str) -> Result<(), BiometricError> {
        let service = cf_string(SERVICE)?;
        let acct = cf_string(account)?;
        let del_pairs = base_query_pairs(&service, &acct);
        let query = cf_dict(&del_pairs)?;
        let status = unsafe { SecItemDelete(query.as_ptr()) };
        match status {
            ERR_SEC_SUCCESS | ERR_SEC_ITEM_NOT_FOUND | ERR_SEC_MISSING_ENTITLEMENT => Ok(()),
            _ => Err(map_os_status(status)),
        }
    }
}

#[cfg(not(target_os = "macos"))]
mod imp {
    use zeroize::Zeroizing;

    use super::{BiometricError, ProbeResult};

    pub fn probe(_account: Option<&str>) -> ProbeResult {
        ProbeResult {
            supported: false,
            hardware_available: false,
            biometry_name: None,
            entitled: false,
            has_item: false,
        }
    }

    pub fn authenticate_and_store(_account: &str, _password: &str, _reason: &str) -> Result<(), BiometricError> {
        Err(BiometricError::NotSupported)
    }

    pub fn store(_account: &str, _password: &str) -> Result<(), BiometricError> {
        Err(BiometricError::NotSupported)
    }

    pub fn retrieve(_account: &str, _reason: &str) -> Result<Zeroizing<String>, BiometricError> {
        Err(BiometricError::NotSupported)
    }

    pub fn delete(_account: &str) -> Result<(), BiometricError> {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::WebDavSettings;

    #[test]
    fn vault_key_folder_and_empty() {
        let mut s = Settings::default();
        assert_eq!(vault_key(&s), None);

        s.vault.mode = SyncMode::Folder;
        s.vault.path = Some("   ".into());
        assert_eq!(vault_key(&s), None);

        s.vault.path = Some("/nonexistent/test/Keepveil.kdbx".into());
        let k1 = vault_key(&s).expect("folder key");
        assert!(k1.starts_with("v1:"));
        assert_eq!(k1.len(), 3 + 64);
        assert_eq!(vault_key(&s).as_deref(), Some(k1.as_str()));
    }

    #[test]
    fn vault_key_webdav_normalizes_slashes() {
        let mut s1 = Settings::default();
        s1.vault.mode = SyncMode::Webdav;
        s1.vault.webdav = Some(WebDavSettings {
            url: "https://dav.example.com/dav/".into(),
            username: "alice".into(),
            remote_path: "/Keepveil/Keepveil.kdbx".into(),
        });

        let mut s2 = Settings::default();
        s2.vault.mode = SyncMode::Webdav;
        s2.vault.webdav = Some(WebDavSettings {
            url: "https://dav.example.com/dav".into(),
            username: "alice".into(),
            remote_path: "Keepveil/Keepveil.kdbx".into(),
        });

        let k1 = vault_key(&s1).expect("webdav key 1");
        let k2 = vault_key(&s2).expect("webdav key 2");
        assert_eq!(k1, k2);
        assert!(k1.starts_with("v1:"));

        s2.vault.webdav = Some(WebDavSettings {
            url: "   ".into(),
            username: "alice".into(),
            remote_path: "Keepveil/Keepveil.kdbx".into(),
        });
        assert_eq!(vault_key(&s2), None);
    }

    #[test]
    fn probe_none_does_not_panic() {
        let res = probe(None);
        assert_eq!(res.supported, cfg!(target_os = "macos"));
        assert!(!res.has_item);
    }
}
