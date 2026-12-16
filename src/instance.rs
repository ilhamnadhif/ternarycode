//! One app instance per user. A second launch (for example `ternarycode open .` from a terminal
//! while the app is open) hands its arguments to the running instance and exits, so two
//! processes never edit the same workspace and settings files.
//!
//! The arguments travel over a Unix socket on macOS and Linux. On Windows the running instance
//! listens on a loopback port and writes the port with a random token into the private data
//! folder; a later launch has to present the token, so other users' programs can't send it
//! connections to open.

use std::fs::{File, OpenOptions, TryLockError};
use std::io::{Read, Write};
#[cfg(unix)]
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::PathBuf;
use std::sync::{Arc, mpsc};
use std::time::Duration;

use eframe::egui;
use parking_lot::Mutex;

use crate::paths;

/// Largest message accepted from another launch.
const MAX_MESSAGE: u64 = 64 * 1024;

pub enum Instance {
    /// This process runs the app. `lock` is held for the process lifetime; `inbox` receives
    /// the arguments of later launches.
    Primary {
        lock: Option<File>,
        inbox: Option<Inbox>,
    },
    /// Another instance is running and took over the arguments.
    Forwarded,
    /// Never allow two independent writers to the same Windows workspace.
    #[cfg(windows)]
    Unavailable,
}

fn lock_path() -> PathBuf {
    paths::data_dir().join("instance.lock")
}

/// The socket lives in a private per-user folder: socket paths are limited to about 100 bytes,
/// which a long home folder path can exceed. On macOS the per-user temp dir is private; on Linux
/// we use `$XDG_RUNTIME_DIR` or `/tmp/ternarycode-<uid>` (`0o700`) so other users on a shared
/// machine cannot squat on or connect to the socket.
#[cfg(unix)]
fn socket_path() -> PathBuf {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for b in paths::data_dir().as_os_str().as_encoded_bytes() {
        hash = (hash ^ *b as u64).wrapping_mul(0x0100_0000_01b3);
    }
    let base = if cfg!(target_os = "macos") {
        std::env::temp_dir()
    } else {
        std::env::var_os("XDG_RUNTIME_DIR")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| {
                // SAFETY: getuid never fails.
                PathBuf::from(format!("/tmp/ternarycode-{}", unsafe { libc::getuid() }))
            })
    };
    base.join(format!("ternarycode-{hash:016x}.sock"))
}

/// Whether TernaryCode already runs for this user (its lock is held).
pub fn is_running() -> bool {
    let _ = paths::ensure_private_dir(paths::data_dir());
    let Ok(lock) = OpenOptions::new().create(true).write(true).truncate(false).open(lock_path()) else {
        return false;
    };
    match lock.try_lock() {
        // Free: let go of it at once (the app about to start takes it).
        Ok(()) => {
            let _ = lock.unlock();
            false
        }
        Err(TryLockError::WouldBlock) => true,
        Err(_) => false,
    }
}

/// Becomes the primary instance, or forwards `args` to the running one.
pub fn acquire(args: &[String]) -> Instance {
    let _ = paths::ensure_private_dir(paths::data_dir());
    let lock = match OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(false)
        .open(lock_path())
    {
        Ok(f) => f,
        #[cfg(windows)]
        Err(_) => return Instance::Unavailable,
        #[cfg(unix)]
        Err(_) => {
            return Instance::Primary {
                lock: None,
                inbox: None,
            };
        }
    };
    match lock.try_lock() {
        Ok(()) => Instance::Primary {
            lock: Some(lock),
            inbox: listen(),
        },
        Err(TryLockError::WouldBlock) if forward(args) => Instance::Forwarded,
        // A slow startup, stale port file or blocked loopback must not create an
        // unlocked second GUI. The owner may have exited during forwarding.
        #[cfg(windows)]
        Err(_) if lock.try_lock().is_ok() => Instance::Primary { lock: Some(lock), inbox: listen() },
        #[cfg(windows)]
        Err(_) => Instance::Unavailable,
        #[cfg(unix)]
        Err(_) => Instance::Primary {
            lock: None,
            inbox: None,
        },
    }
}

#[cfg(unix)]
fn listen() -> Option<Inbox> {
    use std::os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt};
    let path = socket_path();
    if let Some(dir) = path.parent()
        && !cfg!(target_os = "macos")
        && dir.file_name().is_some_and(|n| n.to_string_lossy().starts_with("ternarycode-"))
    {
        // SAFETY: getuid never fails.
        let me = unsafe { libc::getuid() };
        match std::fs::symlink_metadata(dir) {
            Ok(m) if m.is_dir() && m.uid() == me => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                std::fs::DirBuilder::new().mode(0o700).create(dir).ok()?;
            }
            _ => return None,
        }
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700)).ok()?;
        let m = std::fs::symlink_metadata(dir).ok()?;
        if !m.is_dir() || m.uid() != me || m.mode() & 0o077 != 0 {
            return None;
        }
    }
    let _ = std::fs::remove_file(&path);
    let listener = UnixListener::bind(&path).ok()?;
    let _ = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600));
    // Only this user can connect (the socket and its folder are private), so no token is needed.
    Some(serve(move || listener.accept().map(|(s, _)| s), |_| true))
}

/// Where the running instance on Windows leaves its port and token (in the private data folder).
#[cfg(windows)]
fn port_file() -> PathBuf {
    paths::data_dir().join("instance.port")
}

#[cfg(windows)]
const TOKEN_LEN: usize = 64;

#[cfg(windows)]
fn listen() -> Option<Inbox> {
    let listener = std::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0)).ok()?;
    let port = listener.local_addr().ok()?.port();
    let mut raw = [0u8; TOKEN_LEN / 2];
    getrandom::fill(&mut raw).ok()?;
    let token: String = raw.iter().map(|b| format!("{b:02x}")).collect();
    paths::write_private(&port_file(), format!("{port} {token}").as_bytes()).ok()?;
    Some(serve(
        move || listener.accept().map(|(s, _)| s),
        move |data: &mut Vec<u8>| {
            // The message starts with the token; what follows are the arguments.
            if data.len() < TOKEN_LEN || data[..TOKEN_LEN] != *token.as_bytes() {
                return false;
            }
            data.drain(..TOKEN_LEN);
            true
        },
    ))
}

/// Sends `args` to the running instance; true once it confirmed.
#[cfg(windows)]
fn forward(args: &[String]) -> bool {
    let Ok(json) = serde_json::to_vec(args) else {
        return false;
    };
    // The running instance may still be starting up and not listening yet.
    for _ in 0..15 {
        if let Some((port, token)) = std::fs::read_to_string(port_file()).ok().and_then(|s| {
            let (port, token) = s.trim().split_once(' ')?;
            Some((port.parse::<u16>().ok()?, token.to_string()))
        }) && let Ok(mut stream) = std::net::TcpStream::connect_timeout(
            &(std::net::Ipv4Addr::LOCALHOST, port).into(),
            Duration::from_secs(1),
        ) {
            let _ = stream.set_read_timeout(Some(Duration::from_secs(3)));
            let _ = stream.set_write_timeout(Some(Duration::from_secs(3)));
            let mut message = token.into_bytes();
            message.extend_from_slice(&json);
            let mut ack = [0u8; 1];
            if stream.write_all(&message).is_ok() && stream.shutdown(std::net::Shutdown::Write).is_ok() {
                // Don't repeat a request which may already have been accepted.
                return stream.read_exact(&mut ack).is_ok() && ack == *b"1";
            }
        }
        std::thread::sleep(Duration::from_millis(200));
    }
    false
}

/// Sends `args` to the running instance; true once it confirmed.
#[cfg(unix)]
fn forward(args: &[String]) -> bool {
    let Ok(message) = serde_json::to_vec(args) else {
        return false;
    };
    // Only a socket created by this user is trusted with the arguments.
    use std::os::unix::fs::MetadataExt;
    let Ok(me) = std::fs::metadata(paths::data_dir()).map(|m| m.uid()) else {
        return false;
    };
    let path = socket_path();
    // The running instance may still be starting up and not listening yet.
    for _ in 0..15 {
        if std::fs::symlink_metadata(&path).is_ok_and(|m| m.uid() != me) {
            return false;
        }
        if let Ok(mut stream) = UnixStream::connect(&path) {
            let _ = stream.set_read_timeout(Some(Duration::from_secs(3)));
            let _ = stream.set_write_timeout(Some(Duration::from_secs(3)));
            let mut ack = [0u8; 1];
            let ok = stream.write_all(&message).is_ok()
                && stream.shutdown(std::net::Shutdown::Write).is_ok()
                && stream.read_exact(&mut ack).is_ok();
            return ok;
        }
        std::thread::sleep(Duration::from_millis(200));
    }
    false
}

/// Arguments of later launches. They are answered from the start, while the window is still
/// being set up (a launch that waits too long for an answer would open a second instance);
/// the app picks them up once it runs.
pub struct Inbox {
    rx: mpsc::Receiver<Vec<String>>,
    ctx: Arc<Mutex<Option<egui::Context>>>,
}

impl Inbox {
    /// From now on each later launch brings the window to the front. Returns where their
    /// arguments arrive (including any that came before).
    pub fn attach(self, ctx: &egui::Context) -> mpsc::Receiver<Vec<String>> {
        *self.ctx.lock() = Some(ctx.clone());
        ctx.request_repaint();
        self.rx
    }
}

/// Answers later launches, each a connection `next` waits for; `accept` checks (and may trim)
/// each message before its arguments are taken.
fn serve<S>(
    mut next: impl FnMut() -> std::io::Result<S> + Send + 'static,
    accept: impl Fn(&mut Vec<u8>) -> bool + Send + 'static,
) -> Inbox
where
    S: Read + Write + StreamTimeout,
{
    let (tx, rx) = mpsc::channel();
    let slot: Arc<Mutex<Option<egui::Context>>> = Arc::default();
    let ctx = slot.clone();
    std::thread::Builder::new()
        .name("ternarycode-instance".into())
        .spawn(move || {
            loop {
                let Ok(mut stream) = next() else {
                    // e.g. out of file descriptors: don't spin.
                    std::thread::sleep(Duration::from_millis(200));
                    continue;
                };
                let _ = stream.set_read_timeout(Some(Duration::from_secs(3)));
                let mut data = Vec::new();
                if (&mut stream)
                    .take(MAX_MESSAGE)
                    .read_to_end(&mut data)
                    .is_err()
                {
                    continue;
                }
                if !accept(&mut data) {
                    continue;
                }
                let Ok(args) = serde_json::from_slice::<Vec<String>>(&data) else { continue };
                if tx.send(args).is_err() {
                    return;
                }
                let _ = stream.write_all(b"1");
                if let Some(ctx) = &*ctx.lock() {
                    // Back from the Dock or the taskbar when it was put away.
                    ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
                    ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
                    ctx.request_repaint();
                }
            }
        })
        .ok();
    Inbox { rx, ctx: slot }
}

/// The read timeout of a stream, for both kinds of connection.
trait StreamTimeout {
    fn set_read_timeout(&self, timeout: Option<Duration>) -> std::io::Result<()>;
}

#[cfg(unix)]
impl StreamTimeout for UnixStream {
    fn set_read_timeout(&self, timeout: Option<Duration>) -> std::io::Result<()> {
        UnixStream::set_read_timeout(self, timeout)
    }
}

#[cfg(windows)]
impl StreamTimeout for std::net::TcpStream {
    fn set_read_timeout(&self, timeout: Option<Duration>) -> std::io::Result<()> {
        std::net::TcpStream::set_read_timeout(self, timeout)
    }
}

/// What the process arguments ask to open: folders (made absolute, since the running instance
/// has another working directory) and project names (`ternarycode my-app`: a word that is not
/// a path here is passed on as it is). `open` and options are skipped, including the value of
/// macOS's `-NS…` / `-Apple…` options and the `-psn_…` serial number Finder used to pass.
pub fn targets(args: impl IntoIterator<Item = String>) -> Vec<String> {
    let mut out = Vec::new();
    let mut args = args.into_iter();
    while let Some(arg) = args.next() {
        if arg.starts_with("-NS") || arg.starts_with("-Apple") {
            args.next();
        } else if arg == "open" {
            continue;
        } else if !arg.starts_with('-') && !arg.trim().is_empty() {
            let word = !arg.contains(['/', '\\']) && !arg.starts_with('~') && arg != "." && arg != "..";
            if word && !std::path::Path::new(&arg).exists() {
                out.push(arg.trim().to_string());
            } else {
                out.push(crate::app::absolute(&arg).to_string_lossy().into_owned());
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::targets;

    #[test]
    fn options_are_not_targets_and_paths_become_absolute() {
        let args = ["-NSDocumentRevisionsDebugMode", "YES", "-psn_0_1234", "open", "/tmp", "-v"];
        let got = targets(args.iter().map(|s| s.to_string()));
        assert_eq!(got.len(), 1);
        assert!(std::path::Path::new(&got[0]).is_absolute());
        // A word that is no path here names a project.
        let got = targets(["no-such-folder-here-xyz".to_string(), ".".to_string()]);
        assert_eq!(got[0], "no-such-folder-here-xyz");
        assert!(std::path::Path::new(&got[1]).is_absolute());
    }
}
