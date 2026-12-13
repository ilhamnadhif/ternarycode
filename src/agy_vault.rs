//! Cross-platform OS keyring vault for manual Antigravity CLI (`agy`) account switching.
//!
//! Strictly manual (never used for automatic failover or quota pooling):
//! - Saves the active `agy` OS keyring credential (`service: "gemini"`, `account: "antigravity"`)
//!   into TernaryCode's own OS keyring vault (`service: "com.ternarycode.agy-accounts"`,
//!   `account: "<slot_id>"`) so secrets never touch plaintext JSON on disk.
//! - Before switching from Account A to Account B, automatically refreshes Account A's saved
//!   snapshot from the live `agy` entry so rotated OAuth refresh tokens stay up to date.
//! - On macOS, reads, writes, and deletes Keychain entries via Apple's `/usr/bin/security` CLI
//!   (piping `add-generic-password` over stdin via `security -i` so secrets stay off `argv`
//!   whenever within its 4 KB line buffer), so items receive `PartitionID = ["apple-tool:"]`
//!   and share seamless silent access with `agy` (`go-keyring`) across rebuilt/ad-hoc-signed
//!   TernaryCode builds; automatically migrates legacy `SecItemAdd` entries lacking `apple-tool:`.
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
    LiveAclMigrated {
        migrated: bool,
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
    let Some(bytes) = store.read(VAULT_SERVICE, old_id)?.filter(|v| !v.is_empty()) else {
        return Err(crate::i18n::tf("No saved login found for {}. The account was not renamed.", &[old_id]));
    };
    match store.read(VAULT_SERVICE, new_id)? {
        Some(existing) if existing != bytes => {
            return Err(crate::i18n::tf("A different login is already saved under {}. Choose another ID.", &[new_id]));
        }
        // A previous attempt may have copied the slot but failed to remove the old one.
        Some(_) => {}
        None => store.write(VAULT_SERVICE, new_id, &bytes)?,
    }
    store.delete(VAULT_SERVICE, old_id)
}

/// Deletes a saved account snapshot from `VAULT_SERVICE` without touching the live `agy` login.
pub fn delete_saved_account(store: &dyn KeyringStore, slot_id: &str) -> Result<(), String> {
    store.delete(VAULT_SERVICE, slot_id)
}

/// Returns `true` when the live macOS `gemini / antigravity` Keychain item exists with a
/// `PartitionID` ACL that lacks `apple-tool:` (e.g. written by legacy `SecItemAdd`), which
/// would otherwise cause `/usr/bin/security` and `agy` to prompt for the keychain password.
pub fn live_agy_needs_macos_acl_migration() -> bool {
    #[cfg(debug_assertions)]
    if std::env::var_os("TERNARYCODE_DEV_KEYRING_DIR")
        .filter(|v| !v.is_empty())
        .is_some()
    {
        return false;
    }
    #[cfg(target_os = "macos")]
    {
        macos_keychain::item_needs_apple_tool_migration(AGY_SERVICE, AGY_ACCOUNT)
    }
    #[cfg(not(target_os = "macos"))]
    {
        false
    }
}

/// Migrates a legacy macOS live `gemini / antigravity` Keychain entry lacking `apple-tool:` in
/// a single serialized read/write pass before multiple `agy` child processes fan out.
pub fn migrate_live_agy_acl(store: &dyn KeyringStore) -> Result<bool, String> {
    if !live_agy_needs_macos_acl_migration() {
        return Ok(false);
    }
    let Some(bytes) = store.read(AGY_SERVICE, AGY_ACCOUNT)? else {
        return Ok(false);
    };
    if bytes.is_empty() {
        return Ok(false);
    }
    // `PlatformKeyring::read` already rewrites the entry if it still lacks `apple-tool:`
    // (e.g. user clicked `Allow` instead of `Always Allow`). Ensure it is rewritten if needed.
    if live_agy_needs_macos_acl_migration() {
        store.write(AGY_SERVICE, AGY_ACCOUNT, &bytes)?;
    }
    Ok(true)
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

/// Repairs `(AGY_SERVICE, AGY_ACCOUNT)` from vault if invalid, or migrates a legacy macOS ACL
/// lacking `apple-tool:` so subsequent `agy` runs succeed without Keychain password prompts.
pub fn repair_live_or_migrate_acl(
    store: &dyn KeyringStore,
    active_id: &str,
) -> Result<bool, String> {
    let needed_migration = live_agy_needs_macos_acl_migration();
    if repair_live_from_vault_if_invalid(store, active_id)? {
        return Ok(true);
    }
    Ok(needed_migration && !live_agy_needs_macos_acl_migration())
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
const SECURITY_INTERACTIVE_MAX_CMD_BYTES: usize = 4000;

#[cfg(any(target_os = "macos", test))]
fn hex_encode_lower(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        out.push(HEX[(b >> 4) as usize] as char);
        out.push(HEX[(b & 0x0f) as usize] as char);
    }
    out
}

#[cfg(any(target_os = "macos", test))]
fn hex_decode_bytes(s: &str) -> Option<Vec<u8>> {
    let bytes = s.as_bytes();
    if bytes.is_empty() || !bytes.len().is_multiple_of(2) || !bytes.iter().all(u8::is_ascii_hexdigit) {
        return None;
    }
    let mut out = Vec::with_capacity(bytes.len() / 2);
    let (chunks, _) = bytes.as_chunks::<2>();
    for pair in chunks {
        let pair_str = std::str::from_utf8(pair).ok()?;
        out.push(u8::from_str_radix(pair_str, 16).ok()?);
    }
    Some(out)
}

#[cfg(any(target_os = "macos", test))]
fn partition_desc_contains_apple_tool(desc: &str) -> bool {
    if desc.contains("apple-tool:") {
        return true;
    }
    hex_decode_bytes(desc.trim())
        .and_then(|raw| String::from_utf8(raw).ok())
        .is_some_and(|xml| xml.contains("apple-tool:"))
}

#[cfg(any(target_os = "macos", test))]
fn escape_security_interactive_arg(s: &str) -> Option<String> {
    if s.bytes().any(|b| matches!(b, b'\0' | b'\r' | b'\n')) {
        return None;
    }
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        if matches!(ch, '\\' | '"') {
            out.push('\\');
        }
        out.push(ch);
    }
    Some(out)
}

/// Builds a single-line `/usr/bin/security -i` `add-generic-password` command when the payload
/// fits within `security -i`'s 4 KB stdin line buffer, keeping secrets off `argv`.
/// Prefers `-X "<hex>"` for arbitrary bytes, falling back to `-w "<escaped>"` for long
/// printable ASCII payloads (e.g. `go-keyring-base64:...` up to ~3.9 KB). Returns `None` when
/// the command would exceed the line buffer or arguments contain control newlines/NULs.
#[cfg(any(target_os = "macos", test))]
fn build_security_interactive_add_command(
    service: &str,
    account: &str,
    secret: &[u8],
) -> Option<String> {
    let svc = escape_security_interactive_arg(service)?;
    let acct = escape_security_interactive_arg(account)?;
    let hex = hex_encode_lower(secret);
    let hex_cmd = format!("add-generic-password -U -s \"{svc}\" -a \"{acct}\" -X \"{hex}\"\n");
    if hex_cmd.len() <= SECURITY_INTERACTIVE_MAX_CMD_BYTES {
        return Some(hex_cmd);
    }
    if !secret.is_empty() && secret.iter().all(|&b| (0x20..=0x7e).contains(&b)) {
        let raw = std::str::from_utf8(secret).ok()?;
        let sec_esc = escape_security_interactive_arg(raw)?;
        let raw_cmd =
            format!("add-generic-password -U -s \"{svc}\" -a \"{acct}\" -w \"{sec_esc}\"\n");
        if raw_cmd.len() <= SECURITY_INTERACTIVE_MAX_CMD_BYTES {
            return Some(raw_cmd);
        }
    }
    None
}

#[cfg(any(target_os = "macos", test))]
fn is_security_duplicate_or_owner_err(code: Option<i32>, stderr: &[u8]) -> bool {
    if matches!(code, Some(45 | 100)) {
        return true;
    }
    let msg = String::from_utf8_lossy(stderr);
    msg.contains("-25299")
        || msg.contains("-25244")
        || msg.contains("already exists")
        || msg.contains("Invalid attempt to change the owner")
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
    use std::ffi::c_void;
    use std::io::Write;
    use std::process::{Command, Output, Stdio};
    use std::ptr;

    use super::{
        KeyringStore, build_security_interactive_add_command, hex_encode_lower,
        is_security_duplicate_or_owner_err, parse_security_generic_password_stderr,
        partition_desc_contains_apple_tool,
    };

    type CFTypeRef = *const c_void;
    type CFAllocatorRef = *const c_void;
    type CFStringRef = *const c_void;
    type CFArrayRef = *const c_void;
    type CFDictionaryRef = *const c_void;
    type CFIndex = isize;
    type CFTypeID = usize;
    type OSStatus = i32;

    const K_CF_STRING_ENCODING_UTF8: u32 = 0x0800_0100;
    const ERR_SEC_SUCCESS: OSStatus = 0;
    const SECURITY_BIN: &str = "/usr/bin/security";

    #[repr(C)]
    struct CFRange {
        location: CFIndex,
        length: CFIndex,
    }

    #[repr(C)]
    struct OpaqueCallback(u8);

    #[link(name = "CoreFoundation", kind = "framework")]
    unsafe extern "C" {
        static kCFBooleanTrue: CFTypeRef;
        static kCFTypeDictionaryKeyCallBacks: OpaqueCallback;
        static kCFTypeDictionaryValueCallBacks: OpaqueCallback;

        fn CFRelease(cf: CFTypeRef);
        fn CFGetTypeID(cf: CFTypeRef) -> CFTypeID;
        fn CFStringGetTypeID() -> CFTypeID;
        fn CFArrayGetTypeID() -> CFTypeID;
        fn CFStringCreateWithBytes(
            alloc: CFAllocatorRef,
            bytes: *const u8,
            num_bytes: CFIndex,
            encoding: u32,
            is_external_representation: u8,
        ) -> CFStringRef;
        fn CFStringGetLength(the_string: CFStringRef) -> CFIndex;
        fn CFStringGetBytes(
            the_string: CFStringRef,
            range: CFRange,
            encoding: u32,
            loss_byte: u8,
            is_external_representation: u8,
            buffer: *mut u8,
            max_buf_len: CFIndex,
            used_buf_len: *mut CFIndex,
        ) -> CFIndex;
        fn CFArrayGetCount(the_array: CFArrayRef) -> CFIndex;
        fn CFArrayGetValueAtIndex(the_array: CFArrayRef, idx: CFIndex) -> *const c_void;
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
        static kSecReturnRef: CFStringRef;
        static kSecUseAuthenticationUI: CFStringRef;
        static kSecUseAuthenticationUIFail: CFStringRef;

        fn SecItemCopyMatching(query: CFDictionaryRef, result: *mut CFTypeRef) -> OSStatus;
        fn SecKeychainItemCopyAccess(item_ref: CFTypeRef, access: *mut CFTypeRef) -> OSStatus;
        fn SecAccessCopyACLList(access_ref: CFTypeRef, acl_list: *mut CFArrayRef) -> OSStatus;
        fn SecACLCopyAuthorizations(acl: CFTypeRef) -> CFArrayRef;
        fn SecACLCopyContents(
            acl: CFTypeRef,
            application_list: *mut CFArrayRef,
            description: *mut CFStringRef,
            prompt_selector: *mut u16,
        ) -> OSStatus;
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

    fn read_cf_string(ptr: CFStringRef) -> Option<String> {
        if ptr.is_null() || unsafe { CFGetTypeID(ptr) != CFStringGetTypeID() } {
            return None;
        }
        let len = unsafe { CFStringGetLength(ptr) };
        if len <= 0 {
            return Some(String::new());
        }
        let range = CFRange {
            location: 0,
            length: len,
        };
        let mut needed: CFIndex = 0;
        unsafe {
            CFStringGetBytes(
                ptr,
                range,
                K_CF_STRING_ENCODING_UTF8,
                0,
                0,
                ptr::null_mut(),
                0,
                &mut needed,
            );
        }
        if needed <= 0 {
            return Some(String::new());
        }
        let mut buf = vec![0u8; needed as usize];
        let mut used: CFIndex = 0;
        let copied = unsafe {
            CFStringGetBytes(
                ptr,
                CFRange {
                    location: 0,
                    length: len,
                },
                K_CF_STRING_ENCODING_UTF8,
                0,
                0,
                buf.as_mut_ptr(),
                buf.len() as CFIndex,
                &mut used,
            )
        };
        if copied != len || used < 0 {
            return None;
        }
        buf.truncate(used as usize);
        String::from_utf8(buf).ok()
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

    /// Inspects the existing Keychain item's `ACLAuthorizationPartitionID` without decrypting
    /// secret bytes and with `kSecUseAuthenticationUIFail` (never triggering a UI prompt).
    /// Returns `true` when an existing item has a `PartitionID` ACL that omits `apple-tool:`.
    pub(super) fn item_needs_apple_tool_migration(service: &str, account: &str) -> bool {
        let Ok(svc) = cf_string(service) else {
            return false;
        };
        let Ok(acct) = cf_string(account) else {
            return false;
        };
        let Ok(query) = (unsafe {
            cf_dict(&[
                (kSecClass, kSecClassGenericPassword),
                (kSecAttrService, svc.0),
                (kSecAttrAccount, acct.0),
                (kSecUseAuthenticationUI, kSecUseAuthenticationUIFail),
                (kSecReturnRef, kCFBooleanTrue),
            ])
        }) else {
            return false;
        };

        let mut item_raw: CFTypeRef = ptr::null();
        let st = unsafe { SecItemCopyMatching(query.0, &mut item_raw) };
        if st != ERR_SEC_SUCCESS || item_raw.is_null() {
            return false;
        }
        let item = CfOwned(item_raw);

        let mut access_raw: CFTypeRef = ptr::null();
        let acc_st = unsafe { SecKeychainItemCopyAccess(item.0, &mut access_raw) };
        if acc_st != ERR_SEC_SUCCESS || access_raw.is_null() {
            return false;
        }
        let access = CfOwned(access_raw);

        let mut acls_raw: CFArrayRef = ptr::null();
        let acls_st = unsafe { SecAccessCopyACLList(access.0, &mut acls_raw) };
        if acls_st != ERR_SEC_SUCCESS || acls_raw.is_null() {
            return false;
        }
        let acls = CfOwned(acls_raw);
        if unsafe { CFGetTypeID(acls.0) != CFArrayGetTypeID() } {
            return false;
        }

        let mut saw_partition_acl = false;
        let mut has_apple_tool = false;
        let count = unsafe { CFArrayGetCount(acls.0) };
        for i in 0..count {
            let acl = unsafe { CFArrayGetValueAtIndex(acls.0, i) };
            if acl.is_null() {
                continue;
            }
            let auths_raw = unsafe { SecACLCopyAuthorizations(acl) };
            if auths_raw.is_null() {
                continue;
            }
            let auths = CfOwned(auths_raw);
            if unsafe { CFGetTypeID(auths.0) != CFArrayGetTypeID() } {
                continue;
            }
            let mut is_partition_acl = false;
            let auth_count = unsafe { CFArrayGetCount(auths.0) };
            for j in 0..auth_count {
                let tag = unsafe { CFArrayGetValueAtIndex(auths.0, j) };
                if let Some(s) = read_cf_string(tag)
                    && s.contains("PartitionID")
                {
                    is_partition_acl = true;
                    break;
                }
            }
            if !is_partition_acl {
                continue;
            }
            saw_partition_acl = true;
            let mut apps_raw: CFArrayRef = ptr::null();
            let mut desc_raw: CFStringRef = ptr::null();
            let mut sel: u16 = 0;
            let cst = unsafe { SecACLCopyContents(acl, &mut apps_raw, &mut desc_raw, &mut sel) };
            let _apps = CfOwned(apps_raw);
            let desc = CfOwned(desc_raw);
            if cst == ERR_SEC_SUCCESS
                && let Some(desc_str) = read_cf_string(desc.0)
                && partition_desc_contains_apple_tool(&desc_str)
            {
                has_apple_tool = true;
                break;
            }
        }
        saw_partition_acl && !has_apple_tool
    }

    fn run_security_add(service: &str, account: &str, secret: &[u8]) -> Result<Output, String> {
        if let Some(cmd) = build_security_interactive_add_command(service, account, secret) {
            let mut child = Command::new(SECURITY_BIN)
                .arg("-i")
                .stdin(Stdio::piped())
                .stdout(Stdio::null())
                .stderr(Stdio::piped())
                .spawn()
                .map_err(|e| format!("Failed to run `{SECURITY_BIN}`: {e}"))?;
            if let Some(mut stdin) = child.stdin.take() {
                stdin
                    .write_all(cmd.as_bytes())
                    .map_err(|e| format!("Failed to write Keychain command to `{SECURITY_BIN}`: {e}"))?;
            }
            return child
                .wait_with_output()
                .map_err(|e| format!("Failed waiting for `{SECURITY_BIN}`: {e}"));
        }

        // Only reached for oversized secrets (> ~3.9 KB) exceeding `security -i`'s 4 KB stdin buffer.
        let hex = hex_encode_lower(secret);
        Command::new(SECURITY_BIN)
            .args(["add-generic-password", "-U", "-s", service, "-a", account, "-X", &hex])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .output()
            .map_err(|e| format!("Failed to run `{SECURITY_BIN}`: {e}"))
    }

    impl KeyringStore for super::PlatformKeyring {
        fn read(&self, service: &str, account: &str) -> Result<Option<Vec<u8>>, String> {
            let out = Command::new(SECURITY_BIN)
                .args(["find-generic-password", "-s", service, "-a", account, "-g"])
                .stdin(Stdio::null())
                .output()
                .map_err(|e| format!("Failed to run `{SECURITY_BIN}`: {e}"))?;
            if out.status.success() {
                let bytes = parse_security_generic_password_stderr(&out.stderr)?;
                // If this entry was created by legacy `SecItemAdd` without `apple-tool:` and the
                // user only clicked `Allow` (not `Always Allow`), rewrite it via `/usr/bin/security`
                // now so it receives `PartitionID = ["apple-tool:"]` and stops prompting.
                if item_needs_apple_tool_migration(service, account) {
                    let _ = self.write(service, account, &bytes);
                }
                return Ok(Some(bytes));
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
            // Legacy `SecItemAdd` entries lacking `apple-tool:` cause `/usr/bin/security -U` to
            // fail with `errSecDuplicateItem` (45) or `errSecInvalidOwnerEdit` (100); remove first.
            if item_needs_apple_tool_migration(service, account) {
                self.delete(service, account)?;
            }
            let mut out = run_security_add(service, account, secret)?;
            if !out.status.success()
                && is_security_duplicate_or_owner_err(out.status.code(), &out.stderr)
            {
                self.delete(service, account)?;
                out = run_security_add(service, account, secret)?;
            }
            if out.status.success() {
                Ok(())
            } else {
                Err(format_security_cli_status(
                    "save",
                    out.status.code(),
                    &out.stderr,
                ))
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
    fn rename_preserves_both_accounts_on_conflict_and_can_retry_after_partial_copy() {
        let store = MemoryStore::default();
        store.write(VAULT_SERVICE, "one", b"first").unwrap();
        store.write(VAULT_SERVICE, "two", b"second").unwrap();
        assert!(rename_saved_account(&store, "missing", "one").is_err());
        assert!(rename_saved_account(&store, "one", "two").is_err());
        assert_eq!(store.read(VAULT_SERVICE, "two").unwrap().as_deref(), Some(b"second".as_slice()));
        store.write(VAULT_SERVICE, "copy", b"first").unwrap();
        rename_saved_account(&store, "one", "copy").unwrap();
        assert_eq!(store.read(VAULT_SERVICE, "one").unwrap(), None);
        assert_eq!(store.read(VAULT_SERVICE, "copy").unwrap().as_deref(), Some(b"first".as_slice()));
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

    #[test]
    fn security_interactive_add_command_encodes_safely_and_respects_line_limit() {
        let cmd = build_security_interactive_add_command(
            "com.ternarycode.agy-accounts",
            "agy\"1 \\test",
            b"go-keyring-base64:abc",
        )
        .unwrap();
        assert_eq!(
            cmd,
            "add-generic-password -U -s \"com.ternarycode.agy-accounts\" -a \"agy\\\"1 \\\\test\" -X \"676f2d6b657972696e672d6261736536343a616263\"\n"
        );

        // Secrets around 2.5 KB exceed hex line limit so `-w` ASCII mode keeps them off argv.
        let med = format!("go-keyring-base64:{}", "A".repeat(2500));
        let med_cmd =
            build_security_interactive_add_command("gemini", "antigravity", med.as_bytes()).unwrap();
        assert!(med_cmd.len() <= SECURITY_INTERACTIVE_MAX_CMD_BYTES);
        assert!(med_cmd.contains(" -w \"go-keyring-base64:"));

        // Control characters in long secrets or oversized secrets >4 KB fall back cleanly to None.
        let bin_long = vec![0x0au8; 2500];
        assert_eq!(
            build_security_interactive_add_command("gemini", "antigravity", &bin_long),
            None
        );
        let huge = vec![b'A'; 4500];
        assert_eq!(
            build_security_interactive_add_command("gemini", "antigravity", &huge),
            None
        );
        assert_eq!(
            build_security_interactive_add_command("bad\nsvc", "acct", b"x"),
            None
        );
    }

    #[test]
    fn partition_desc_detects_apple_tool_in_hex_plist_and_raw_text() {
        let plist = b"<?xml version=\"1.0\"?><plist><dict><key>Partitions</key><array><string>apple-tool:</string></array></dict></plist>";
        let hex = hex_encode_lower(plist);
        assert!(partition_desc_contains_apple_tool(&hex));
        assert!(partition_desc_contains_apple_tool("apple-tool:"));

        let cdhash_only = b"<?xml version=\"1.0\"?><plist><dict><key>Partitions</key><array><string>cdhash:710f09b6</string></array></dict></plist>";
        assert!(!partition_desc_contains_apple_tool(&hex_encode_lower(cdhash_only)));
    }

    #[test]
    fn recognizes_security_duplicate_or_owner_errors() {
        assert!(is_security_duplicate_or_owner_err(Some(45), b""));
        assert!(is_security_duplicate_or_owner_err(Some(100), b""));
        assert!(is_security_duplicate_or_owner_err(
            Some(1),
            b"security: SecKeychainItemCreateFromContent (<NULL>): The specified item already exists in the keychain. (-25299)"
        ));
        assert!(is_security_duplicate_or_owner_err(
            Some(1),
            b"Invalid attempt to change the owner of this item (-25244)"
        ));
        assert!(!is_security_duplicate_or_owner_err(Some(36), b"User canceled"));
    }

    #[cfg(target_os = "macos")]
    #[test]
    #[ignore = "touches real macOS login keychain"]
    fn macos_keychain_roundtrip_smoke_shares_apple_tool_partition() {
        let store = OsKeyringStore;
        let svc = "dev.ternarycode.unit-smoke";
        let cases: &[(&str, Vec<u8>)] = &[
            ("small", b"go-keyring-base64:eyJ0ZXN0IjoxfQ==".to_vec()),
            ("med_ascii", format!("go-keyring-base64:{}", "A".repeat(2500)).into_bytes()),
            ("large_5k", format!("go-keyring-base64:{}", "B".repeat(5000)).into_bytes()),
            ("binary_nl", b"{\"a\":1}\n\x00\xff".to_vec()),
        ];
        for (acct, payload) in cases {
            store.delete(svc, acct).unwrap();
            store.write(svc, acct, payload).unwrap();
            assert!(
                !macos_keychain::item_needs_apple_tool_migration(svc, acct),
                "written entry for {acct} must include apple-tool: partition"
            );
            assert_eq!(store.read(svc, acct).unwrap().as_deref(), Some(payload.as_slice()));

            // Simulate `agy` (`go-keyring`) updating via `/usr/bin/security add-generic-password -U`.
            let up = std::process::Command::new("/usr/bin/security")
                .args(["add-generic-password", "-U", "-s", svc, "-a", acct, "-w", "updated-by-agy"])
                .status()
                .unwrap();
            assert!(up.success(), "security -U update failed for {acct}: {up}");
            assert_eq!(
                store.read(svc, acct).unwrap().as_deref(),
                Some(b"updated-by-agy".as_slice())
            );
            store.delete(svc, acct).unwrap();
            assert_eq!(store.read(svc, acct).unwrap(), None);
        }
    }
}
