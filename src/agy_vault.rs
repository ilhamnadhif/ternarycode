//! Cross-platform OS keyring vault for manual Antigravity CLI (`agy`) account switching.
//!
//! Strictly manual (never used for automatic failover or quota pooling):
//! - Saves the active `agy` OS keyring credential (`service: "gemini"`, `account: "antigravity"`)
//!   into TernaryCode's own OS keyring vault (`service: "com.ternarycode.agy-accounts"`,
//!   `account: "<slot_id>"`) so secrets never touch plaintext JSON on disk.
//! - Before switching from Account A to Account B, automatically refreshes Account A's saved
//!   snapshot from the live `agy` entry so rotated OAuth refresh tokens stay up to date.
//! - On macOS, writes Keychain entries via `SecItemAdd` with an explicit `SecAccessRef`
//!   trusting both TernaryCode and `/usr/bin/security` (after clearing any stale ACL entry via
//!   `/usr/bin/security delete-generic-password`), and reads via `/usr/bin/security` so `agy`
//!   (`go-keyring`) and rebuilt/ad-hoc-signed TernaryCode builds share access without re-prompting.
//! - Never deletes or overwrites the live `agy` credential unless the target exists and is valid.

/// Live Antigravity CLI OS keyring service name (`agy` / `go-keyring`).
pub const AGY_SERVICE: &str = "gemini";
/// Live Antigravity CLI OS keyring account name.
pub const AGY_ACCOUNT: &str = "antigravity";
/// TernaryCode's private OS keyring vault service name for saved Antigravity snapshots.
pub const VAULT_SERVICE: &str = "com.ternarycode.agy-accounts";

/// Known live Antigravity CLI OS keyring slots cleared when signing into a fresh account.
const AGY_LIVE_CLEANUP_SLOTS: &[(&str, &str)] = &[
    (AGY_SERVICE, AGY_ACCOUNT),
    ("antigravity-unified", AGY_ACCOUNT),
    ("antigravity-unified", "jetski-standalone-oauth-token"),
    (AGY_SERVICE, "jetski-standalone-oauth-token"),
    ("jetski-standalone-oauth-token", AGY_ACCOUNT),
    ("jetski-standalone-oauth-token", "jetski-standalone-oauth-token"),
];

/// Background result returned to the UI thread after a manual vault operation finishes.
#[derive(Clone, Debug)]
pub enum AgyVaultOutcome {
    Saved {
        id: String,
        is_update: bool,
    },
    Switched {
        id: String,
        backed_up_id: Option<String>,
    },
    PreparedProfileLogin {
        target_id: String,
        backed_up_id: Option<String>,
    },
    LoginCompleted {
        id: String,
    },
    LoginIncomplete {
        id: String,
    },
    LoginProbeNotReady {
        id: String,
    },
    Deleted {
        id: String,
    },
    Renamed {
        old_id: String,
        new_id: String,
    },
    Repaired {
        id: String,
    },
    RepairNotNeeded {
        id: String,
    },
    Failed(String),
}

/// Abstract OS keyring backend so every state transition is deterministically unit-tested.
pub trait KeyringStore: Send + Sync {
    fn read(&self, service: &str, account: &str) -> Result<Option<Vec<u8>>, String>;
    fn write(&self, service: &str, account: &str, secret: &[u8]) -> Result<(), String>;
    fn delete(&self, service: &str, account: &str) -> Result<(), String>;
    /// Deletes stale plaintext fallback token files written by `agy` (e.g.
    /// `~/.gemini/antigravity-cli/antigravity-oauth-token`) so a slow/empty OS keyring never
    /// falls back to another account's leftover file credential.
    fn clear_cli_fallback_tokens(&self) {}
}

fn clear_cli_fallback_tokens_at(home: &std::path::Path) {
    for rel in [
        ".gemini/antigravity-cli/antigravity-oauth-token",
        ".gemini/antigravity/antigravity-oauth-token",
    ] {
        let _ = std::fs::remove_file(home.join(rel));
    }
}

/// Returns the active keyring store (honors debug-only `TERNARYCODE_DEV_KEYRING_DIR` so
/// automated GUI E2E tests never touch the developer's real OS Keychain).
pub fn default_store() -> Box<dyn KeyringStore> {
    #[cfg(debug_assertions)]
    if let Some(dir) = std::env::var_os("TERNARYCODE_DEV_KEYRING_DIR")
        .filter(|v| !v.is_empty())
        .map(std::path::PathBuf::from)
    {
        return Box::new(DevFileStore { dir });
    }
    Box::new(OsKeyringStore)
}

/// Returns true when `bytes` looks like a real Antigravity CLI credential payload
/// (`go-keyring-base64:...` or a JSON object) rather than corrupted or placeholder bytes.
fn looks_like_agy_credential(bytes: &[u8]) -> bool {
    let trimmed = bytes.trim_ascii();
    trimmed.starts_with(b"go-keyring-base64:")
        || (trimmed.starts_with(b"{") && trimmed.ends_with(b"}"))
}

/// True when `live` does not look like a real credential while `VAULT_SERVICE / slot_id`
/// already holds a valid credential snapshot that must not be overwritten.
fn should_skip_corrupt_backup(
    store: &dyn KeyringStore,
    slot_id: &str,
    live: &[u8],
) -> Result<bool, String> {
    if looks_like_agy_credential(live) {
        return Ok(false);
    }
    Ok(store
        .read(VAULT_SERVICE, slot_id)?
        .is_some_and(|prev| looks_like_agy_credential(&prev)))
}

/// Backs up `live` into `VAULT_SERVICE / slot_id` unless doing so would clobber a valid
/// saved snapshot with corrupted live bytes.
fn backup_live_to_slot(
    store: &dyn KeyringStore,
    slot_id: &str,
    live: &[u8],
) -> Result<Option<String>, String> {
    if should_skip_corrupt_backup(store, slot_id, live)? {
        return Ok(None);
    }
    store.write(VAULT_SERVICE, slot_id, live)?;
    Ok(Some(slot_id.to_string()))
}

/// Snapshots the currently signed-in `agy` OS keyring credential into `VAULT_SERVICE / slot_id`.
pub fn save_current_account(store: &dyn KeyringStore, slot_id: &str) -> Result<(), String> {
    if slot_id.trim().is_empty() {
        return Err("Account slot ID cannot be empty.".into());
    }
    let Some(live) = store.read(AGY_SERVICE, AGY_ACCOUNT)? else {
        return Err(
            "No active Antigravity login found in your OS keyring. Sign in with `agy` first."
                .into(),
        );
    };
    if live.is_empty() {
        return Err("Active Antigravity credential in OS keyring is empty.".into());
    }
    if should_skip_corrupt_backup(store, slot_id, &live)? {
        return Err(
            "Active Antigravity credential in OS keyring appears corrupted; keeping existing saved snapshot."
                .into(),
        );
    }
    store.write(VAULT_SERVICE, slot_id, &live)
}

/// Switches `agy`'s live OS keyring credential to `target_id`.
///
/// Safety guarantees:
/// 1. Validates `target_id` exists & is non-empty in `VAULT_SERVICE` BEFORE touching `AGY_SERVICE`.
/// 2. If `current_active_id` is known and differs from `target_id`, refreshes `current_active_id`'s
///    snapshot with the live `AGY_SERVICE` bytes first so any rotated OAuth refresh token is preserved.
/// 3. Writes `target_bytes` into `AGY_SERVICE / AGY_ACCOUNT`.
///
/// Returns `Ok(Some(cur_id))` if the outgoing active account's live bytes were saved to vault.
pub fn switch_to_account(
    store: &dyn KeyringStore,
    target_id: &str,
    current_active_id: Option<&str>,
) -> Result<Option<String>, String> {
    let Some(target_bytes) = store.read(VAULT_SERVICE, target_id)? else {
        return Err(format!(
            "Saved credential for `{target_id}` was not found in OS keyring. Sign in to `{target_id}` first."
        ));
    };
    if target_bytes.is_empty() {
        return Err(format!(
            "Saved credential for `{target_id}` is empty. Sign in to `{target_id}` again."
        ));
    }

    // Preserve any refreshed OAuth token on the outgoing active account before overwriting.
    // If reading or backing up the live entry fails (e.g. user denied Keychain access), abort
    // BEFORE modifying the live keyring so the outgoing login is never lost.
    // Never overwrite a valid saved vault snapshot with corrupted live bytes.
    let mut backed_up_id = None;
    if let Some(cur_id) = current_active_id
        && cur_id != target_id
        && let Some(live) = store.read(AGY_SERVICE, AGY_ACCOUNT)?
        && !live.is_empty()
    {
        backed_up_id = backup_live_to_slot(store, cur_id, &live)?;
    }

    store.write(AGY_SERVICE, AGY_ACCOUNT, &target_bytes)?;
    store.clear_cli_fallback_tokens();
    Ok(backed_up_id)
}

/// Prepares the live OS keyring for signing into `target_id`:
/// - If a different Antigravity profile (`active_id`) currently holds a live login, saves its
///   live credential bytes into `VAULT_SERVICE / active_id` first so it is never lost.
/// - Clears all known live `agy` OS keyring slots so the sign-in flow always starts logged out.
pub fn prepare_login_for_profile(
    store: &dyn KeyringStore,
    active_id: Option<&str>,
    target_id: &str,
) -> Result<Option<String>, String> {
    let mut backed_up_id = None;
    if let Some(cur_id) = active_id
        && cur_id != target_id
    {
        let mut live_bytes = store.read(AGY_SERVICE, AGY_ACCOUNT)?.filter(|b| !b.is_empty());
        if live_bytes.is_none() {
            for &(svc, acct) in &AGY_LIVE_CLEANUP_SLOTS[1..] {
                if let Some(bytes) = store.read(svc, acct)?.filter(|b| !b.is_empty()) {
                    live_bytes = Some(bytes);
                    break;
                }
            }
        }
        if let Some(bytes) = live_bytes {
            backed_up_id = backup_live_to_slot(store, cur_id, &bytes)?;
        }
    }
    for &(svc, acct) in AGY_LIVE_CLEANUP_SLOTS {
        store.delete(svc, acct)?;
    }
    store.clear_cli_fallback_tokens();
    Ok(backed_up_id)
}

/// Checks if an interactive `agy acp --login` session succeeded and wrote a non-empty live token
/// into OS keyring; when found, saves it into `VAULT_SERVICE / target_id` (and ensures primary
/// `(AGY_SERVICE, AGY_ACCOUNT)` is populated) and returns `Ok(true)`. Returns `Ok(false)` when
/// the live OS keyring is still empty (e.g. login canceled or still waiting).
pub fn save_live_login_if_present(
    store: &dyn KeyringStore,
    target_id: &str,
) -> Result<bool, String> {
    if target_id.trim().is_empty() {
        return Err("Account slot ID cannot be empty.".into());
    }
    let primary = store.read(AGY_SERVICE, AGY_ACCOUNT)?.filter(|b| !b.is_empty());
    let live = if let Some(bytes) = primary {
        bytes
    } else {
        let mut found = None;
        for &(svc, acct) in &AGY_LIVE_CLEANUP_SLOTS[1..] {
            if let Some(bytes) = store.read(svc, acct)?.filter(|b| !b.is_empty()) {
                found = Some(bytes);
                break;
            }
        }
        let Some(bytes) = found else {
            return Ok(false);
        };
        store.write(AGY_SERVICE, AGY_ACCOUNT, &bytes)?;
        bytes
    };
    store.write(VAULT_SERVICE, target_id, &live)?;
    Ok(true)
}

/// Moves a saved vault snapshot from `old_id` to `new_id` when a profile is renamed.
pub fn rename_saved_account(
    store: &dyn KeyringStore,
    old_id: &str,
    new_id: &str,
) -> Result<(), String> {
    if old_id == new_id {
        return Ok(());
    }
    if let Some(bytes) = store.read(VAULT_SERVICE, old_id)?
        && !bytes.is_empty()
    {
        store.write(VAULT_SERVICE, new_id, &bytes)?;
        store.delete(VAULT_SERVICE, old_id)?;
    }
    Ok(())
}

/// Deletes a saved account snapshot from `VAULT_SERVICE` without touching the live `agy` login.
pub fn delete_saved_account(store: &dyn KeyringStore, slot_id: &str) -> Result<(), String> {
    store.delete(VAULT_SERVICE, slot_id)
}

/// Restores `(AGY_SERVICE, AGY_ACCOUNT)` from `VAULT_SERVICE / active_id` when the live `agy`
/// entry is missing or corrupted while a valid saved snapshot exists for `active_id`.
pub fn repair_live_from_vault_if_invalid(
    store: &dyn KeyringStore,
    active_id: &str,
) -> Result<bool, String> {
    if active_id.trim().is_empty() {
        return Ok(false);
    }
    if let Some(live) = store.read(AGY_SERVICE, AGY_ACCOUNT)?
        && !live.is_empty()
        && looks_like_agy_credential(&live)
    {
        return Ok(false);
    }
    let Some(saved) = store.read(VAULT_SERVICE, active_id)? else {
        return Ok(false);
    };
    if saved.is_empty() || !looks_like_agy_credential(&saved) {
        return Ok(false);
    }
    store.write(AGY_SERVICE, AGY_ACCOUNT, &saved)?;
    store.clear_cli_fallback_tokens();
    Ok(true)
}

// =============================================================================================
// Native OS keyring implementations
// =============================================================================================

struct OsKeyringStore;
struct PlatformKeyring;

impl KeyringStore for OsKeyringStore {
    fn read(&self, service: &str, account: &str) -> Result<Option<Vec<u8>>, String> {
        PlatformKeyring.read(service, account)
    }

    fn write(&self, service: &str, account: &str, secret: &[u8]) -> Result<(), String> {
        PlatformKeyring.write(service, account, secret)
    }

    fn delete(&self, service: &str, account: &str) -> Result<(), String> {
        PlatformKeyring.delete(service, account)
    }

    fn clear_cli_fallback_tokens(&self) {
        clear_cli_fallback_tokens_at(&crate::paths::home_dir());
    }
}

#[cfg(any(target_os = "macos", test))]
fn parse_security_generic_password_stderr(stderr: &[u8]) -> Result<Vec<u8>, String> {
    let mut found = None;
    for raw_line in stderr.split(|&b| b == b'\n') {
        let line = raw_line.strip_suffix(b"\r").unwrap_or(raw_line);
        if let Some(rest) = line.strip_prefix(b"password: ") {
            found = Some(rest);
            break;
        }
    }
    let Some(rest) = found else {
        return Err("macOS Keychain read returned unexpected output.".into());
    };
    if rest.is_empty() {
        return Ok(Vec::new());
    }
    if rest.starts_with(b"\"") && rest.ends_with(b"\"") && rest.len() >= 2 {
        return Ok(rest[1..rest.len() - 1].to_vec());
    }
    if let Some(hex_and_tail) = rest.strip_prefix(b"0x") {
        let hex_end = hex_and_tail
            .iter()
            .position(|b| !b.is_ascii_hexdigit())
            .unwrap_or(hex_and_tail.len());
        let hex = &hex_and_tail[..hex_end];
        if hex.is_empty() || !hex.len().is_multiple_of(2) {
            return Err("macOS Keychain read returned malformed hex data.".into());
        }
        let mut out = Vec::with_capacity(hex.len() / 2);
        let (chunks, _) = hex.as_chunks::<2>();
        for pair in chunks {
            let s = std::str::from_utf8(pair)
                .map_err(|_| "macOS Keychain read returned non-UTF-8 hex data.".to_string())?;
            let byte = u8::from_str_radix(s, 16)
                .map_err(|_| "macOS Keychain read returned invalid hex byte.".to_string())?;
            out.push(byte);
        }
        return Ok(out);
    }
    Err("macOS Keychain read returned an unsupported password format.".into())
}

#[cfg(target_os = "macos")]
mod macos_keychain {
    use std::ffi::{c_char, c_void};
    use std::process::{Command, Stdio};
    use std::ptr;

    use super::{KeyringStore, parse_security_generic_password_stderr};

    type CFTypeRef = *const c_void;
    type CFAllocatorRef = *const c_void;
    type CFStringRef = *const c_void;
    type CFDataRef = *const c_void;
    type CFArrayRef = *const c_void;
    type CFDictionaryRef = *const c_void;
    type CFIndex = isize;
    type OSStatus = i32;

    const K_CF_STRING_ENCODING_UTF8: u32 = 0x0800_0100;
    const ERR_SEC_SUCCESS: OSStatus = 0;
    const ERR_SEC_DUPLICATE_ITEM: OSStatus = -25299;
    const ERR_SEC_USER_CANCELED: OSStatus = -128;
    const ERR_SEC_AUTH_FAILED: OSStatus = -25293;
    const ERR_SEC_INTERACTION_NOT_ALLOWED: OSStatus = -25308;
    const SECURITY_BIN: &str = "/usr/bin/security";

    #[repr(C)]
    struct OpaqueCallback(u8);

    #[link(name = "CoreFoundation", kind = "framework")]
    unsafe extern "C" {
        static kCFTypeArrayCallBacks: OpaqueCallback;
        static kCFTypeDictionaryKeyCallBacks: OpaqueCallback;
        static kCFTypeDictionaryValueCallBacks: OpaqueCallback;

        fn CFRelease(cf: CFTypeRef);
        fn CFStringCreateWithBytes(
            alloc: CFAllocatorRef,
            bytes: *const u8,
            num_bytes: CFIndex,
            encoding: u32,
            is_external_representation: u8,
        ) -> CFStringRef;
        fn CFDataCreate(alloc: CFAllocatorRef, bytes: *const u8, length: CFIndex) -> CFDataRef;
        fn CFArrayCreate(
            alloc: CFAllocatorRef,
            values: *const *const c_void,
            num_values: CFIndex,
            call_backs: *const c_void,
        ) -> CFArrayRef;
        fn CFDictionaryCreate(
            alloc: CFAllocatorRef,
            keys: *const *const c_void,
            values: *const *const c_void,
            num_values: CFIndex,
            key_callbacks: *const c_void,
            value_callbacks: *const c_void,
        ) -> CFDictionaryRef;
    }

    #[link(name = "Security", kind = "framework")]
    unsafe extern "C" {
        static kSecClass: CFStringRef;
        static kSecClassGenericPassword: CFStringRef;
        static kSecAttrService: CFStringRef;
        static kSecAttrAccount: CFStringRef;
        static kSecAttrAccess: CFStringRef;
        static kSecValueData: CFStringRef;

        fn SecTrustedApplicationCreateFromPath(
            path: *const c_char,
            app: *mut CFTypeRef,
        ) -> OSStatus;
        fn SecAccessCreate(
            descriptor: CFStringRef,
            trustedlist: CFArrayRef,
            access_ref: *mut CFTypeRef,
        ) -> OSStatus;
        fn SecItemAdd(attributes: CFDictionaryRef, result: *mut CFTypeRef) -> OSStatus;
    }

    struct CfOwned(CFTypeRef);

    impl Drop for CfOwned {
        fn drop(&mut self) {
            if !self.0.is_null() {
                unsafe { CFRelease(self.0) };
            }
        }
    }

    fn cf_string(s: &str) -> Result<CfOwned, String> {
        let ptr = unsafe {
            CFStringCreateWithBytes(
                ptr::null(),
                s.as_ptr(),
                s.len() as CFIndex,
                K_CF_STRING_ENCODING_UTF8,
                0,
            )
        };
        if ptr.is_null() {
            return Err("Failed to allocate CoreFoundation string.".into());
        }
        Ok(CfOwned(ptr))
    }

    fn cf_data(bytes: &[u8]) -> Result<CfOwned, String> {
        let ptr = unsafe { CFDataCreate(ptr::null(), bytes.as_ptr(), bytes.len() as CFIndex) };
        if ptr.is_null() {
            return Err("Failed to allocate CoreFoundation data.".into());
        }
        Ok(CfOwned(ptr))
    }

    fn cf_dict(pairs: &[(CFTypeRef, CFTypeRef)]) -> Result<CfOwned, String> {
        let keys: Vec<CFTypeRef> = pairs.iter().map(|(k, _)| *k).collect();
        let vals: Vec<CFTypeRef> = pairs.iter().map(|(_, v)| *v).collect();
        let dict = unsafe {
            CFDictionaryCreate(
                ptr::null(),
                keys.as_ptr(),
                vals.as_ptr(),
                pairs.len() as CFIndex,
                &raw const kCFTypeDictionaryKeyCallBacks as *const c_void,
                &raw const kCFTypeDictionaryValueCallBacks as *const c_void,
            )
        };
        if dict.is_null() {
            return Err("Failed to allocate CoreFoundation dictionary.".into());
        }
        Ok(CfOwned(dict))
    }

    fn format_status(op: &str, status: OSStatus) -> String {
        match status {
            ERR_SEC_USER_CANCELED | ERR_SEC_AUTH_FAILED => {
                "macOS Keychain access was denied. Click 'Always Allow' when prompted so TernaryCode can switch Antigravity accounts.".into()
            }
            ERR_SEC_INTERACTION_NOT_ALLOWED => {
                "macOS Keychain is locked. Unlock your login keychain and try again.".into()
            }
            code => format!("macOS Keychain {op} failed (OSStatus {code})."),
        }
    }

    fn is_security_not_found(code: Option<i32>, stderr: &[u8]) -> bool {
        if code == Some(44) {
            return true;
        }
        let msg = String::from_utf8_lossy(stderr);
        msg.contains("could not be found") || msg.contains("-25300")
    }

    fn format_security_cli_status(op: &str, code: Option<i32>, stderr: &[u8]) -> String {
        let msg = String::from_utf8_lossy(stderr);
        if matches!(code, Some(128 | 51))
            || msg.contains("-128")
            || msg.contains("-25293")
            || msg.contains("User canceled")
            || msg.contains("passphrase")
        {
            return "macOS Keychain access was denied. Click 'Always Allow' when prompted so TernaryCode can switch Antigravity accounts.".into();
        }
        if code == Some(36)
            || msg.contains("-25308")
            || msg.contains("interaction is not allowed")
            || msg.contains("Interaction not allowed")
        {
            return "macOS Keychain is locked. Unlock your login keychain and try again.".into();
        }
        match code {
            Some(c) => format!("macOS Keychain {op} failed (exit {c})."),
            None => format!("macOS Keychain {op} failed."),
        }
    }

    /// Builds a `SecAccessRef` trusting both the current TernaryCode binary and Apple's
    /// `/usr/bin/security` CLI (used by `agy` / `go-keyring` and by TernaryCode across
    /// ad-hoc rebuilds whose own CDHash changes).
    fn build_shared_access(descriptor: &str) -> Result<CfOwned, String> {
        let desc = cf_string(descriptor)?;
        let mut trusted: Vec<CfOwned> = Vec::with_capacity(2);

        let mut app_self: CFTypeRef = ptr::null();
        let self_st = unsafe { SecTrustedApplicationCreateFromPath(ptr::null(), &mut app_self) };
        if self_st == ERR_SEC_SUCCESS && !app_self.is_null() {
            trusted.push(CfOwned(app_self));
        }

        let mut app_sec: CFTypeRef = ptr::null();
        let sec_st = unsafe {
            SecTrustedApplicationCreateFromPath(c"/usr/bin/security".as_ptr(), &mut app_sec)
        };
        if sec_st != ERR_SEC_SUCCESS || app_sec.is_null() {
            return Err(format_status("trust /usr/bin/security", sec_st));
        }
        trusted.push(CfOwned(app_sec));

        let ptrs: Vec<CFTypeRef> = trusted.iter().map(|t| t.0).collect();
        let array_ptr = unsafe {
            CFArrayCreate(
                ptr::null(),
                ptrs.as_ptr(),
                ptrs.len() as CFIndex,
                &raw const kCFTypeArrayCallBacks as *const c_void,
            )
        };
        if array_ptr.is_null() {
            return Err("Failed to allocate CoreFoundation trusted app array.".into());
        }
        let array = CfOwned(array_ptr);

        let mut access: CFTypeRef = ptr::null();
        let acc_st = unsafe { SecAccessCreate(desc.0, array.0, &mut access) };
        if acc_st != ERR_SEC_SUCCESS || access.is_null() {
            return Err(format_status("create access", acc_st));
        }
        Ok(CfOwned(access))
    }

    fn add_with_shared_access(
        service: &str,
        account: &str,
        secret: &[u8],
    ) -> Result<OSStatus, String> {
        let svc = cf_string(service)?;
        let acct = cf_string(account)?;
        let data = cf_data(secret)?;
        let access = build_shared_access(service)?;
        let add_attrs = unsafe {
            cf_dict(&[
                (kSecClass, kSecClassGenericPassword),
                (kSecAttrService, svc.0),
                (kSecAttrAccount, acct.0),
                (kSecValueData, data.0),
                (kSecAttrAccess, access.0),
            ])?
        };
        Ok(unsafe { SecItemAdd(add_attrs.0, ptr::null_mut()) })
    }

    impl KeyringStore for super::PlatformKeyring {
        fn read(&self, service: &str, account: &str) -> Result<Option<Vec<u8>>, String> {
            let out = Command::new(SECURITY_BIN)
                .args(["find-generic-password", "-s", service, "-a", account, "-g"])
                .stdin(Stdio::null())
                .output()
                .map_err(|e| format!("Failed to run `{SECURITY_BIN}`: {e}"))?;
            if out.status.success() {
                return parse_security_generic_password_stderr(&out.stderr).map(Some);
            }
            if is_security_not_found(out.status.code(), &out.stderr) {
                return Ok(None);
            }
            Err(format_security_cli_status(
                "read",
                out.status.code(),
                &out.stderr,
            ))
        }

        fn write(&self, service: &str, account: &str, secret: &[u8]) -> Result<(), String> {
            // Delete via `/usr/bin/security` first so stale ACLs (missing `/usr/bin/security`
            // from older `SecItemAdd` calls, or missing current `TernaryCode`) are replaced cleanly
            // without `errSecInvalidOwnerEdit` (-25244) and without passing secrets on argv.
            self.delete(service, account)?;
            let mut add_status = add_with_shared_access(service, account, secret)?;
            if add_status == ERR_SEC_DUPLICATE_ITEM {
                self.delete(service, account)?;
                add_status = add_with_shared_access(service, account, secret)?;
            }
            if add_status == ERR_SEC_SUCCESS {
                Ok(())
            } else {
                Err(format_status("save", add_status))
            }
        }

        fn delete(&self, service: &str, account: &str) -> Result<(), String> {
            let out = Command::new(SECURITY_BIN)
                .args(["delete-generic-password", "-s", service, "-a", account])
                .stdin(Stdio::null())
                .output()
                .map_err(|e| format!("Failed to run `{SECURITY_BIN}`: {e}"))?;
            if out.status.success() || is_security_not_found(out.status.code(), &out.stderr) {
                Ok(())
            } else {
                Err(format_security_cli_status(
                    "delete",
                    out.status.code(),
                    &out.stderr,
                ))
            }
        }
    }
}

#[cfg(target_os = "windows")]
mod windows_cred {
    use std::ptr;

    use windows_sys::Win32::Foundation::{ERROR_NOT_FOUND, GetLastError};
    use windows_sys::Win32::Security::Credentials::{
        CRED_PERSIST_ENTERPRISE, CRED_TYPE_GENERIC, CREDENTIALW, CredDeleteW, CredFree, CredReadW,
        CredWriteW,
    };

    use super::KeyringStore;

    fn wide_nul(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    fn target_name(service: &str, account: &str) -> String {
        format!("{service}:{account}")
    }

    impl KeyringStore for super::PlatformKeyring {
        fn read(&self, service: &str, account: &str) -> Result<Option<Vec<u8>>, String> {
            let target = wide_nul(&target_name(service, account));
            let mut cred_ptr: *mut CREDENTIALW = ptr::null_mut();
            let ok = unsafe { CredReadW(target.as_ptr(), CRED_TYPE_GENERIC, 0, &mut cred_ptr) };
            if ok == 0 {
                let err = unsafe { GetLastError() };
                if err == ERROR_NOT_FOUND {
                    return Ok(None);
                }
                return Err(format!("Windows Credential Manager read failed (error {err})."));
            }
            if cred_ptr.is_null() {
                return Ok(None);
            }
            let bytes = unsafe {
                let cred = &*cred_ptr;
                if cred.CredentialBlob.is_null() || cred.CredentialBlobSize == 0 {
                    Vec::new()
                } else {
                    std::slice::from_raw_parts(
                        cred.CredentialBlob,
                        cred.CredentialBlobSize as usize,
                    )
                    .to_vec()
                }
            };
            unsafe { CredFree(cred_ptr.cast()) };
            Ok(Some(bytes))
        }

        fn write(&self, service: &str, account: &str, secret: &[u8]) -> Result<(), String> {
            let mut target = wide_nul(&target_name(service, account));
            let mut user = wide_nul(account);
            let mut blob = secret.to_vec();
            let mut cred: CREDENTIALW = unsafe { std::mem::zeroed() };
            cred.Type = CRED_TYPE_GENERIC;
            cred.TargetName = target.as_mut_ptr();
            cred.UserName = user.as_mut_ptr();
            cred.CredentialBlobSize = u32::try_from(blob.len())
                .map_err(|_| "Credential payload exceeds Windows Credential Manager size limit.".to_string())?;
            cred.CredentialBlob = if blob.is_empty() { ptr::null_mut() } else { blob.as_mut_ptr() };
            cred.Persist = CRED_PERSIST_ENTERPRISE;
            let ok = unsafe { CredWriteW(&cred, 0) };
            if ok == 0 {
                let err = unsafe { GetLastError() };
                return Err(format!("Windows Credential Manager save failed (error {err})."));
            }
            Ok(())
        }

        fn delete(&self, service: &str, account: &str) -> Result<(), String> {
            let target = wide_nul(&target_name(service, account));
            let ok = unsafe { CredDeleteW(target.as_ptr(), CRED_TYPE_GENERIC, 0) };
            if ok == 0 {
                let err = unsafe { GetLastError() };
                if err != ERROR_NOT_FOUND {
                    return Err(format!("Windows Credential Manager delete failed (error {err})."));
                }
            }
            Ok(())
        }
    }
}

#[cfg(target_os = "linux")]
mod linux_secret_tool {
    use std::io::Write;
    use std::process::{Command, Stdio};

    use super::KeyringStore;

    fn lookup_attr(service: &str, key: &str, account: &str) -> Result<Option<Vec<u8>>, String> {
        let out = Command::new("secret-tool")
            .args(["lookup", "service", service, key, account])
            .stdin(Stdio::null())
            .output()
            .map_err(|e| {
                if e.kind() == std::io::ErrorKind::NotFound {
                    "Install `libsecret-tools` (`secret-tool`) to switch Antigravity accounts on Linux.".into()
                } else {
                    format!("Failed to run `secret-tool`: {e}")
                }
            })?;
        if !out.status.success() {
            return Ok(None);
        }
        if out.stdout.is_empty() {
            Ok(None)
        } else {
            Ok(Some(out.stdout))
        }
    }

    impl KeyringStore for super::PlatformKeyring {
        fn read(&self, service: &str, account: &str) -> Result<Option<Vec<u8>>, String> {
            // `go-keyring` uses `service` + `username`; fall back to `account` if stored that way.
            if let Some(bytes) = lookup_attr(service, "username", account)? {
                return Ok(Some(bytes));
            }
            lookup_attr(service, "account", account)
        }

        fn write(&self, service: &str, account: &str, secret: &[u8]) -> Result<(), String> {
            let label = format!("{service}: {account}");
            let mut child = Command::new("secret-tool")
                .args(["store", "--label", &label, "service", service, "username", account])
                .stdin(Stdio::piped())
                .stdout(Stdio::null())
                .stderr(Stdio::piped())
                .spawn()
                .map_err(|e| {
                    if e.kind() == std::io::ErrorKind::NotFound {
                        "Install `libsecret-tools` (`secret-tool`) to switch Antigravity accounts on Linux.".into()
                    } else {
                        format!("Failed to run `secret-tool`: {e}")
                    }
                })?;
            if let Some(mut stdin) = child.stdin.take() {
                stdin
                    .write_all(secret)
                    .map_err(|e| format!("Failed to write secret to `secret-tool`: {e}"))?;
            }
            let out = child
                .wait_with_output()
                .map_err(|e| format!("`secret-tool` wait failed: {e}"))?;
            if !out.status.success() {
                let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
                return Err(if err.is_empty() {
                    "Linux Secret Service store failed.".into()
                } else {
                    format!("Linux Secret Service store failed: {err}")
                });
            }
            Ok(())
        }

        fn delete(&self, service: &str, account: &str) -> Result<(), String> {
            for key in ["username", "account"] {
                let _ = Command::new("secret-tool")
                    .args(["clear", "service", service, key, account])
                    .stdin(Stdio::null())
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .status();
            }
            Ok(())
        }
    }
}

#[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
impl KeyringStore for PlatformKeyring {
    fn read(&self, _service: &str, _account: &str) -> Result<Option<Vec<u8>>, String> {
        Err("OS keyring switching is not supported on this platform.".into())
    }
    fn write(&self, _service: &str, _account: &str, _secret: &[u8]) -> Result<(), String> {
        Err("OS keyring switching is not supported on this platform.".into())
    }
    fn delete(&self, _service: &str, _account: &str) -> Result<(), String> {
        Err("OS keyring switching is not supported on this platform.".into())
    }
}

/// Debug-only local directory mock keyring enabled ONLY when `TERNARYCODE_DEV_KEYRING_DIR` is
/// explicitly set by automated E2E scripts, so tests never disturb the developer's live Keychain.
#[cfg(debug_assertions)]
struct DevFileStore {
    dir: std::path::PathBuf,
}

#[cfg(debug_assertions)]
impl DevFileStore {
    fn key_path(&self, service: &str, account: &str) -> std::path::PathBuf {
        let safe = |s: &str| -> String {
            s.chars()
                .map(|c| if c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.') { c } else { '_' })
                .collect()
        };
        self.dir.join(format!("{}__{}.bin", safe(service), safe(account)))
    }
}

#[cfg(debug_assertions)]
impl KeyringStore for DevFileStore {
    fn read(&self, service: &str, account: &str) -> Result<Option<Vec<u8>>, String> {
        let p = self.key_path(service, account);
        match std::fs::read(&p) {
            Ok(bytes) => Ok(Some(bytes)),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(format!("Dev keyring read failed: {e}")),
        }
    }

    fn write(&self, service: &str, account: &str, secret: &[u8]) -> Result<(), String> {
        let _ = std::fs::create_dir_all(&self.dir);
        let p = self.key_path(service, account);
        tc_core::persist::write_private(&p, secret)
            .map_err(|e| format!("Dev keyring write failed: {e}"))
    }

    fn delete(&self, service: &str, account: &str) -> Result<(), String> {
        let p = self.key_path(service, account);
        match std::fs::remove_file(&p) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(format!("Dev keyring delete failed: {e}")),
        }
    }

    fn clear_cli_fallback_tokens(&self) {
        if let Some(h) = std::env::var_os("TERNARYCODE_AGENT_HOME").filter(|v| !v.is_empty()) {
            clear_cli_fallback_tokens_at(std::path::Path::new(&h));
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;
    use std::sync::Mutex;

    use super::*;

    #[derive(Default)]
    struct MemoryStore(Mutex<HashMap<(String, String), Vec<u8>>>);

    impl KeyringStore for MemoryStore {
        fn read(&self, service: &str, account: &str) -> Result<Option<Vec<u8>>, String> {
            Ok(self
                .0
                .lock()
                .unwrap()
                .get(&(service.to_string(), account.to_string()))
                .cloned())
        }

        fn write(&self, service: &str, account: &str, secret: &[u8]) -> Result<(), String> {
            self.0
                .lock()
                .unwrap()
                .insert((service.to_string(), account.to_string()), secret.to_vec());
            Ok(())
        }

        fn delete(&self, service: &str, account: &str) -> Result<(), String> {
            self.0
                .lock()
                .unwrap()
                .remove(&(service.to_string(), account.to_string()));
            Ok(())
        }
    }

    #[test]
    fn save_switch_auto_refreshes_outgoing_account_token() {
        let store = MemoryStore::default();
        store.write(AGY_SERVICE, AGY_ACCOUNT, b"token-personal-v1").unwrap();
        save_current_account(&store, "personal").unwrap();

        // Simulate signing into a second account and saving it.
        store.write(AGY_SERVICE, AGY_ACCOUNT, b"token-work-v1").unwrap();
        save_current_account(&store, "work").unwrap();

        // Simulate `agy` rotating the active Work account's refresh token in the background!
        store.write(AGY_SERVICE, AGY_ACCOUNT, b"token-work-v2-refreshed").unwrap();

        // Switching from `work` -> `personal` must FIRST persist `token-work-v2-refreshed`!
        let backed = switch_to_account(&store, "personal", Some("work")).unwrap();
        assert_eq!(backed.as_deref(), Some("work"));
        assert_eq!(
            store.read(AGY_SERVICE, AGY_ACCOUNT).unwrap().as_deref(),
            Some(b"token-personal-v1".as_slice())
        );
        assert_eq!(
            store.read(VAULT_SERVICE, "work").unwrap().as_deref(),
            Some(b"token-work-v2-refreshed".as_slice())
        );

        // Switching back to `work` restores the refreshed v2 token, never the stale v1 token!
        let backed2 = switch_to_account(&store, "work", Some("personal")).unwrap();
        assert_eq!(backed2.as_deref(), Some("personal"));
        assert_eq!(
            store.read(AGY_SERVICE, AGY_ACCOUNT).unwrap().as_deref(),
            Some(b"token-work-v2-refreshed".as_slice())
        );
    }

    #[test]
    fn switch_fails_safely_without_touching_live_login_when_target_missing() {
        let store = MemoryStore::default();
        store.write(AGY_SERVICE, AGY_ACCOUNT, b"live-secret").unwrap();
        let err = switch_to_account(&store, "missing-slot", None).unwrap_err();
        assert!(err.contains("not found"));
        assert_eq!(
            store.read(AGY_SERVICE, AGY_ACCOUNT).unwrap().as_deref(),
            Some(b"live-secret".as_slice())
        );
    }

    #[test]
    fn prepare_login_for_profile_backs_up_active_before_clearing_live_keyring() {
        let store = MemoryStore::default();
        store.write(AGY_SERVICE, AGY_ACCOUNT, b"agy1-live-token").unwrap();
        let backed = prepare_login_for_profile(&store, Some("agy1"), "agy2").unwrap();
        assert_eq!(backed.as_deref(), Some("agy1"));
        assert_eq!(store.read(AGY_SERVICE, AGY_ACCOUNT).unwrap(), None);
        assert_eq!(
            store.read(VAULT_SERVICE, "agy1").unwrap().as_deref(),
            Some(b"agy1-live-token".as_slice())
        );

        // Renaming vault entry moves credentials cleanly without losing bytes.
        rename_saved_account(&store, "agy1", "agy-personal").unwrap();
        assert_eq!(store.read(VAULT_SERVICE, "agy1").unwrap(), None);
        assert_eq!(
            store.read(VAULT_SERVICE, "agy-personal").unwrap().as_deref(),
            Some(b"agy1-live-token".as_slice())
        );
    }

    #[test]
    fn prepare_login_clears_slotted_entries_even_when_primary_absent() {
        let store = MemoryStore::default();
        store
            .write("antigravity-unified", "jetski-standalone-oauth-token", b"slotted-tok")
            .unwrap();
        let backed = prepare_login_for_profile(&store, Some("agy1"), "agy2").unwrap();
        assert_eq!(backed.as_deref(), Some("agy1"));
        assert_eq!(
            store.read(VAULT_SERVICE, "agy1").unwrap().as_deref(),
            Some(b"slotted-tok".as_slice())
        );
        assert_eq!(
            store
                .read("antigravity-unified", "jetski-standalone-oauth-token")
                .unwrap(),
            None
        );
    }

    #[test]
    fn switch_aborts_without_overwriting_if_live_backup_read_denied() {
        struct DenyLiveRead(MemoryStore);
        impl KeyringStore for DenyLiveRead {
            fn read(&self, service: &str, account: &str) -> Result<Option<Vec<u8>>, String> {
                if service == AGY_SERVICE && account == AGY_ACCOUNT {
                    return Err("Keychain access was denied or canceled.".into());
                }
                self.0.read(service, account)
            }
            fn write(&self, service: &str, account: &str, secret: &[u8]) -> Result<(), String> {
                self.0.write(service, account, secret)
            }
            fn delete(&self, service: &str, account: &str) -> Result<(), String> {
                self.0.delete(service, account)
            }
        }

        let inner = MemoryStore::default();
        inner.write(VAULT_SERVICE, "agy1", b"agy1-saved").unwrap();
        inner.write(AGY_SERVICE, AGY_ACCOUNT, b"agy2-unsaved-live").unwrap();
        let store = DenyLiveRead(inner);

        let err = switch_to_account(&store, "agy1", Some("agy2")).unwrap_err();
        assert!(err.contains("denied"));
        // Outgoing live login must remain intact when backup read was denied!
        assert_eq!(
            store.0.read(AGY_SERVICE, AGY_ACCOUNT).unwrap().as_deref(),
            Some(b"agy2-unsaved-live".as_slice())
        );
    }

    #[test]
    fn switch_and_prepare_login_clear_cli_fallback_tokens_only_after_success() {
        struct HomeFallbackStore {
            mem: MemoryStore,
            home: std::path::PathBuf,
        }
        impl KeyringStore for HomeFallbackStore {
            fn read(&self, service: &str, account: &str) -> Result<Option<Vec<u8>>, String> {
                self.mem.read(service, account)
            }
            fn write(&self, service: &str, account: &str, secret: &[u8]) -> Result<(), String> {
                self.mem.write(service, account, secret)
            }
            fn delete(&self, service: &str, account: &str) -> Result<(), String> {
                self.mem.delete(service, account)
            }
            fn clear_cli_fallback_tokens(&self) {
                super::clear_cli_fallback_tokens_at(&self.home);
            }
        }

        let tmp = tempfile::tempdir().unwrap();
        let cli_tok = tmp.path().join(".gemini/antigravity-cli/antigravity-oauth-token");
        let alt_tok = tmp.path().join(".gemini/antigravity/antigravity-oauth-token");
        std::fs::create_dir_all(cli_tok.parent().unwrap()).unwrap();
        std::fs::create_dir_all(alt_tok.parent().unwrap()).unwrap();
        std::fs::write(&cli_tok, b"stale-pro-fallback").unwrap();
        std::fs::write(&alt_tok, b"stale-alt-fallback").unwrap();

        let store = HomeFallbackStore {
            mem: MemoryStore::default(),
            home: tmp.path().to_path_buf(),
        };
        store.write(AGY_SERVICE, AGY_ACCOUNT, b"agy1-live").unwrap();
        store.write(VAULT_SERVICE, "agy5", b"agy5-saved").unwrap();

        // Missing target must fail BEFORE touching fallback token files.
        assert!(switch_to_account(&store, "missing", Some("agy1")).is_err());
        assert!(cli_tok.exists());

        // Switching to `agy5` removes any leftover outgoing account file fallback tokens.
        switch_to_account(&store, "agy5", Some("agy1")).unwrap();
        assert!(!cli_tok.exists());
        assert!(!alt_tok.exists());

        // Fresh login preparation also clears any recreated file fallback token.
        std::fs::write(&cli_tok, b"agy5-fallback").unwrap();
        prepare_login_for_profile(&store, Some("agy5"), "agy6").unwrap();
        assert!(!cli_tok.exists());

        // Before completing OAuth in browser, keyring is still empty -> returns false.
        assert!(!save_live_login_if_present(&store, "agy6").unwrap());

        // Once `agy acp --login` writes a credential, `save_live_login_if_present` auto-saves it to vault!
        store.write(AGY_SERVICE, AGY_ACCOUNT, b"agy6-fresh-oauth").unwrap();
        assert!(save_live_login_if_present(&store, "agy6").unwrap());
        assert_eq!(
            store.read(VAULT_SERVICE, "agy6").unwrap().as_deref(),
            Some(b"agy6-fresh-oauth".as_slice())
        );
    }

    #[test]
    fn parse_security_generic_password_handles_ascii_quotes_hex_and_empty() {
        assert_eq!(
            parse_security_generic_password_stderr(b"password: \n").unwrap(),
            b""
        );
        assert_eq!(
            parse_security_generic_password_stderr(
                b"password: \"go-keyring-base64:eyJhIjoiYiJ9\"\n"
            )
            .unwrap(),
            b"go-keyring-base64:eyJhIjoiYiJ9"
        );
        assert_eq!(
            parse_security_generic_password_stderr(b"password: \"0x12  \"a\"\"\n").unwrap(),
            b"0x12  \"a\""
        );
        assert_eq!(
            parse_security_generic_password_stderr(
                b"password: 0x610A62  \"a\\012b\"\n"
            )
            .unwrap(),
            b"a\nb"
        );
        assert_eq!(
            parse_security_generic_password_stderr(b"password: 0x000AFF \n").unwrap(),
            b"\x00\x0a\xff"
        );
        assert!(parse_security_generic_password_stderr(b"no password line\n").is_err());
    }

    #[test]
    fn switch_and_save_do_not_clobber_valid_vault_with_corrupted_live_entry() {
        let store = MemoryStore::default();
        let agy5_valid = b"go-keyring-base64:eyJhY2Nlc3NfdG9rZW4iOiJhZ3k1In0=";
        let agy1_valid = b"{\"access_token\":\"agy1\"}";
        store.write(VAULT_SERVICE, "agy5", agy5_valid).unwrap();
        store.write(VAULT_SERVICE, "agy1", agy1_valid).unwrap();
        store.write(AGY_SERVICE, AGY_ACCOUNT, b"corrupted-value").unwrap();

        let err = save_current_account(&store, "agy5").unwrap_err();
        assert!(err.contains("corrupted"));
        assert_eq!(
            store.read(VAULT_SERVICE, "agy5").unwrap().as_deref(),
            Some(agy5_valid.as_slice())
        );

        let backed = switch_to_account(&store, "agy1", Some("agy5")).unwrap();
        assert_eq!(backed, None);
        assert_eq!(
            store.read(VAULT_SERVICE, "agy5").unwrap().as_deref(),
            Some(agy5_valid.as_slice())
        );
        assert_eq!(
            store.read(AGY_SERVICE, AGY_ACCOUNT).unwrap().as_deref(),
            Some(agy1_valid.as_slice())
        );
    }

    #[test]
    fn repair_live_from_vault_restores_missing_or_corrupted_live_entry() {
        let store = MemoryStore::default();
        let agy5_valid = b"go-keyring-base64:eyJhY2Nlc3NfdG9rZW4iOiJhZ3k1In0=";
        store.write(VAULT_SERVICE, "agy5", agy5_valid).unwrap();

        // Missing live entry -> restores from vault.
        assert!(repair_live_from_vault_if_invalid(&store, "agy5").unwrap());
        assert_eq!(
            store.read(AGY_SERVICE, AGY_ACCOUNT).unwrap().as_deref(),
            Some(agy5_valid.as_slice())
        );

        // Valid live entry -> leaves untouched and returns false.
        assert!(!repair_live_from_vault_if_invalid(&store, "agy5").unwrap());

        // Corrupted live entry -> restores from vault.
        store.write(AGY_SERVICE, AGY_ACCOUNT, b"corrupted").unwrap();
        assert!(repair_live_from_vault_if_invalid(&store, "agy5").unwrap());
        assert_eq!(
            store.read(AGY_SERVICE, AGY_ACCOUNT).unwrap().as_deref(),
            Some(agy5_valid.as_slice())
        );
    }
}
