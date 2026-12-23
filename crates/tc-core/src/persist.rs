//! Private, atomic file writes (FR-L5): data goes to a temporary file in the same folder, is
//! flushed to disk, and replaces the target with a rename, so a crash leaves either the old or
//! the new file, never half of one. Files are readable by the user only.

use std::fs::{self, OpenOptions};
use std::io::{self, Write};
#[cfg(unix)]
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};

use serde::Serialize;
use serde::de::DeserializeOwned;

/// Creates `dir` (and parents) readable by the user only.
pub fn ensure_private_dir(dir: &Path) -> io::Result<()> {
    fs::create_dir_all(dir)?;
    #[cfg(unix)]
    fs::set_permissions(dir, fs::Permissions::from_mode(0o700))?;
    Ok(())
}

pub fn write_private(path: &Path, data: &[u8]) -> io::Result<()> {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    // Never let autosave overwrite the only copy after a recovery failure.
    if is_protected(path) {
        return Err(io::Error::other("Saving this file is disabled for the current session"));
    }
    let mut resolved = path.to_owned();
    for depth in 0..=40 {
        match fs::symlink_metadata(&resolved) {
            Ok(m) if m.is_symlink() => {
                if depth == 40 {
                    return Err(io::Error::other("Too many symbolic links"));
                }
                let target = fs::read_link(&resolved)?;
                resolved = resolved.parent().unwrap_or(Path::new(".")).join(target);
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                if depth > 0 && resolved.parent().is_some_and(|p| !p.as_os_str().is_empty() && !p.is_dir()) {
                    return Err(e);
                }
                break;
            }
            Err(e) => return Err(e),
            Ok(_) => break,
        }
    }
    let path = resolved.as_path();
    // A file that exists keeps its permissions; a new one is readable by the user only.
    #[cfg(unix)]
    let keep_mode = fs::metadata(path).ok().map(|m| m.permissions().mode() & 0o7777);
    let dir = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    fs::create_dir_all(dir)?;
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let mut opts = OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    opts.mode(0o600);
    let (tmp, mut f) = loop {
        let tmp = dir.join(format!(".{name}.{}.{}.tmp", std::process::id(), COUNTER.fetch_add(1, Ordering::Relaxed)));
        match opts.open(&tmp) {
            Ok(f) => break (tmp, f),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
    };
    let result = (|| {
        f.write_all(data)?;
        f.sync_all()?;
        // Close the write handle before renaming so Windows filesystems without open-rename
        // support (FAT32/exFAT, SMB, VM shared folders, minifilters) do not fail with sharing error.
        drop(f);
        #[cfg(unix)]
        if let Some(mode) = keep_mode {
            fs::set_permissions(&tmp, fs::Permissions::from_mode(mode))?;
        }
        fs::rename(&tmp, path)
    })();
    if result.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    result
}

pub fn save_json<T: Serialize>(path: &Path, value: &T) -> io::Result<()> {
    let data = serde_json::to_vec_pretty(value).map_err(io::Error::other)?;
    write_private(path, &data)
}

/// Loads a JSON file. A missing file gives the default. A file that does not fully read (a
/// field from a newer version, a hand edit gone wrong) keeps what it can: each field and list
/// item that reads is kept, the rest takes its default; the file as it was is kept aside as
/// `<name>.broken[-N]` so nothing is lost.
pub fn load_json<T: DeserializeOwned + Serialize + Default>(path: &Path) -> T {
    let data = match fs::read(path) {
        Ok(data) => data,
        Err(e) => {
            if e.kind() != io::ErrorKind::NotFound {
                eprintln!("Cannot read {}: {e}", path.display());
                protect(path);
            }
            return T::default();
        }
    };
    match serde_json::from_slice(&data) {
        Ok(v) => v,
        Err(_) => {
            let kept: T = serde_json::from_slice::<serde_json::Value>(&data)
                .ok()
                .and_then(|v| salvage::<T>(v))
                .unwrap_or_default();
            // What was kept is the file from now on (whoever reads it next gets the same).
            if !is_protected(path) {
                match keep_aside(path, &data) {
                    Ok(()) => { let _ = save_json(path, &kept); }
                    Err(e) => {
                        eprintln!("Cannot back up {}: {e}", path.display());
                        protect(path);
                    }
                }
            }
            kept
        }
    }
}

// Preserve failed recoveries for the rest of the process, including on shutdown.
static PROTECTED: Mutex<std::collections::BTreeSet<PathBuf>> = Mutex::new(std::collections::BTreeSet::new());

/// Keep a file read-only in this process, including any automatic repair at load time.
pub fn protect(path: &Path) {
    PROTECTED.lock().unwrap_or_else(|e| e.into_inner()).insert(path.to_owned());
}

pub fn is_protected(path: &Path) -> bool {
    PROTECTED.lock().unwrap_or_else(|e| e.into_inner()).contains(path)
}

fn keep_aside(path: &Path, data: &[u8]) -> io::Result<()> {
    let mut opts = OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    opts.mode(0o600);
    for n in 0..=1000 {
        let mut name = path.as_os_str().to_owned();
        name.push(if n == 0 { ".broken".to_string() } else { format!(".broken-{n}") });
        match opts.open(&name) {
            Ok(mut f) => {
                let result = f.write_all(data).and_then(|()| f.sync_all());
                if result.is_err() {
                    drop(f);
                    let _ = fs::remove_file(name);
                }
                return result;
            }
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
    }
    Err(io::Error::other("No free backup name"))
}

/// The default value with each top-level field of `found` put in when it reads, and of a list,
/// each item that reads.
fn salvage<T: DeserializeOwned + Serialize + Default>(found: serde_json::Value) -> Option<T> {
    use serde_json::Value;
    let Value::Object(fields) = found else { return None };
    let mut base = serde_json::to_value(T::default()).ok()?;
    for (key, value) in fields {
        let fits = |base: &Value, v: Value| {
            let mut candidate = base.clone();
            candidate.as_object_mut()?.insert(key.clone(), v);
            serde_json::from_value::<T>(candidate.clone()).ok().map(|_| candidate)
        };
        if let Some(next) = fits(&base, value.clone()) {
            base = next;
        } else if let Value::Array(items) = value {
            // One bad item must not cost the others (a project, a preset).
            let mut kept = Vec::new();
            for item in items {
                kept.push(item);
                if fits(&base, Value::Array(kept.clone())).is_none() {
                    kept.pop();
                }
            }
            if let Some(next) = fits(&base, Value::Array(kept)) {
                base = next;
            }
        }
    }
    serde_json::from_value(base).ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Settings;

    #[test]
    fn writes_privately_and_atomically_and_survives_damage() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("sub/settings.json");
        let s = Settings {
            font_size: 17.0,
            ..Settings::default()
        };
        save_json(&path, &s).unwrap();
        #[cfg(unix)]
        assert_eq!(fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600);
        let back: Settings = load_json(&path);
        assert_eq!(back.font_size, 17.0);
        // No temporary files left behind.
        let names: Vec<_> = fs::read_dir(path.parent().unwrap())
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(names.len(), 1, "{names:?}");
        // A damaged file: defaults, and the bad file kept aside.
        fs::write(&path, b"{ not json").unwrap();
        let fallback: Settings = load_json(&path);
        assert_eq!(fallback.font_size, Settings::default().font_size);
        assert!(path.with_file_name("settings.json.broken").exists());
        // One bad field: the others are kept; the earlier broken file stays.
        fs::write(&path, br#"{"font_size": 15.0, "theme": "plaid", "presets": [{"id": "x"}, {"id": "y", "name": "Y", "command": "y"}]}"#).unwrap();
        let partly: Settings = load_json(&path);
        assert_eq!(partly.font_size, 15.0);
        assert_eq!(partly.theme, Settings::default().theme);
        assert_eq!(partly.presets.len(), 1);
        assert!(path.with_file_name("settings.json.broken-1").exists());
        // Missing file: defaults.
        let missing: Settings = load_json(&dir.path().join("nope.json"));
        assert_eq!(missing, Settings::default());
    }

    /// A link stays a link: the file it points at is written, also when that file is not there
    /// yet (but its folder is).
    #[cfg(unix)]
    #[test]
    fn writes_through_a_link_even_to_a_missing_file() {
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir(dir.path().join("dotfiles")).unwrap();
        let link = dir.path().join("settings.json");
        std::os::unix::fs::symlink("dotfiles/settings.json", &link).unwrap();
        write_private(&link, b"{}").unwrap();
        assert!(fs::symlink_metadata(&link).unwrap().file_type().is_symlink());
        assert_eq!(fs::read(dir.path().join("dotfiles/settings.json")).unwrap(), b"{}");
        write_private(&link, b"{\"a\": 1}").unwrap();
        assert_eq!(fs::read(&link).unwrap(), b"{\"a\": 1}");
        // Into a folder that is not there: not made.
        let far = dir.path().join("far.json");
        std::os::unix::fs::symlink("not-cloned/far.json", &far).unwrap();
        assert!(write_private(&far, b"{}").is_err());
        assert!(!dir.path().join("not-cloned").exists());
    }

    #[cfg(unix)]
    #[test]
    fn damaged_symlinked_json_preserves_symlink() {
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir(dir.path().join("dotfiles")).unwrap();
        let target = dir.path().join("dotfiles/settings.json");
        fs::write(&target, b"{ broken").unwrap();
        let link = dir.path().join("settings.json");
        std::os::unix::fs::symlink(&target, &link).unwrap();
        let loaded: Settings = load_json(&link);
        assert_eq!(loaded, Settings::default());
        assert!(fs::symlink_metadata(&link).unwrap().file_type().is_symlink());
        assert!(dir.path().join("settings.json.broken").is_file());
    }

    #[cfg(unix)]
    #[test]
    fn chained_dangling_links_survive_and_cycles_fail() {
        use std::os::unix::fs::symlink;
        let dir = tempfile::tempdir().unwrap();
        let head = dir.path().join("head");
        let mid = dir.path().join("mid");
        symlink("mid", &head).unwrap();
        symlink("target", &mid).unwrap();
        write_private(&head, b"new").unwrap();
        assert!(head.is_symlink() && mid.is_symlink());
        assert_eq!(fs::read(dir.path().join("target")).unwrap(), b"new");
        symlink("cycle", dir.path().join("cycle")).unwrap();
        assert!(write_private(&dir.path().join("cycle"), b"no").is_err());
    }

    #[test]
    fn a_read_only_session_never_repairs_a_damaged_file_on_disk() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings.json");
        fs::write(&path, b"{bad").unwrap();
        protect(&path);
        let settings: Settings = load_json(&path);
        assert!(save_json(&path, &settings).is_err());
        assert_eq!(fs::read(&path).unwrap(), b"{bad");
        assert!(!dir.path().join("settings.json.broken").exists());
    }

    #[test]
    fn unreadable_files_are_protected_but_new_paths_still_save() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings.json");
        fs::create_dir(&path).unwrap();
        let _: Settings = load_json(&path);
        fs::remove_dir(&path).unwrap();
        assert!(write_private(&path, b"{}").is_err());
        let new = dir.path().join("new.json");
        let settings: Settings = load_json(&new);
        save_json(&new, &settings).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn failed_backup_protects_original_from_autosave() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("s".repeat(250));
        fs::write(&path, b"{bad").unwrap();
        let _: Settings = load_json(&path);
        assert!(write_private(&path, b"{}").is_err());
        assert_eq!(fs::read(path).unwrap(), b"{bad");
    }
}
