//! Single-instance Unix domain socket IPC for instant warm window relaunches.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

/// Target folder location sent over IPC when requesting a new window.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum IpcLocation {
    /// Open the "This PC" / Drives overview.
    ThisPc,
    /// Open the virtual Trash view.
    Trash,
    /// Open a filesystem folder.
    Folder(PathBuf),
}

/// Request sent from a secondary `arke-pilot` invocation to the resident instance.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum IpcRequest {
    /// Open a new window (optionally focused on `location`).
    Open {
        /// Initial folder location for the new window, if specified via CLI.
        location: Option<IpcLocation>,
    },
    /// Shut down the resident instance cleanly.
    Quit,
}

#[cfg(unix)]
mod imp {
    use std::io::{BufRead, BufReader, Write};
    use std::os::unix::net::{UnixListener, UnixStream};
    use std::path::{Path, PathBuf};
    use std::time::Duration;

    use super::IpcRequest;

    const IO_TIMEOUT: Duration = Duration::from_millis(500);

    /// RAII guard that removes the bound Unix socket file on drop.
    pub struct IpcServerGuard {
        path: PathBuf,
    }

    impl Drop for IpcServerGuard {
        fn drop(&mut self) {
            if let Err(err) = std::fs::remove_file(&self.path)
                && err.kind() != std::io::ErrorKind::NotFound
            {
                log::debug!("failed to remove IPC socket {}: {err}", self.path.display());
            }
        }
    }

    /// Returns the per-user Unix domain socket path for single-instance coordination.
    pub fn socket_path() -> PathBuf {
        if let Some(dir) = std::env::var_os("XDG_RUNTIME_DIR").filter(|v| !v.is_empty()) {
            return PathBuf::from(dir).join("arke-pilot.sock");
        }
        // SAFETY: `libc::getuid()` is a thread-safe, side-effect-free POSIX call with no pointers.
        let uid = unsafe { libc::getuid() };
        std::env::temp_dir().join(format!("arke-pilot-{uid}.sock"))
    }

    /// Sends `req` to an existing resident instance on `path`, returning `true` if acknowledged.
    pub fn try_send_to(path: &Path, req: &IpcRequest) -> bool {
        let Ok(mut stream) = UnixStream::connect(path) else {
            return false;
        };
        let _ = stream.set_read_timeout(Some(IO_TIMEOUT));
        let _ = stream.set_write_timeout(Some(IO_TIMEOUT));

        let Ok(mut payload) = serde_json::to_string(req) else {
            return false;
        };
        payload.push('\n');
        if stream.write_all(payload.as_bytes()).is_err() || stream.flush().is_err() {
            return false;
        }

        let mut reader = BufReader::new(stream);
        let mut ack = String::new();
        reader.read_line(&mut ack).is_ok() && ack.trim() == "ok"
    }

    /// Sends `req` to the default per-user socket path.
    pub fn try_send(req: &IpcRequest) -> bool {
        try_send_to(&socket_path(), req)
    }

    /// Binds a Unix socket listener at `path` and forwards incoming [`IpcRequest`]s to `tx`.
    pub fn start_server_at(
        path: PathBuf,
        tx: flume::Sender<IpcRequest>,
    ) -> Option<IpcServerGuard> {
        if path.exists() {
            if let Err(err) = std::fs::remove_file(&path)
                && err.kind() != std::io::ErrorKind::NotFound
            {
                log::warn!("failed to clean stale IPC socket {}: {err}", path.display());
                return None;
            }
        } else if let Some(parent) = path.parent()
            && let Err(err) = std::fs::create_dir_all(parent)
        {
            log::warn!("failed to create IPC socket dir {}: {err}", parent.display());
            return None;
        }

        let listener = match UnixListener::bind(&path) {
            Ok(l) => l,
            Err(err) => {
                log::warn!("failed to bind IPC socket {}: {err}", path.display());
                return None;
            }
        };

        let guard = IpcServerGuard { path };
        let spawn = std::thread::Builder::new()
            .name("pilot-ipc".to_owned())
            .spawn(move || {
                for incoming in listener.incoming() {
                    let Ok(stream) = incoming else {
                        break;
                    };
                    let _ = stream.set_read_timeout(Some(IO_TIMEOUT));
                    let _ = stream.set_write_timeout(Some(IO_TIMEOUT));
                    let mut reader = BufReader::new(stream);
                    let mut line = String::new();
                    if reader.read_line(&mut line).is_err() {
                        continue;
                    }
                    let Ok(req) = serde_json::from_str::<IpcRequest>(line.trim()) else {
                        continue;
                    };
                    let is_quit = matches!(req, IpcRequest::Quit);
                    if tx.send(req).is_err() {
                        break;
                    }
                    let mut stream = reader.into_inner();
                    let _ = stream.write_all(b"ok\n");
                    let _ = stream.flush();
                    if is_quit {
                        break;
                    }
                }
            });
        if let Err(err) = spawn {
            log::warn!("failed to spawn IPC server thread: {err}");
            return None;
        }

        Some(guard)
    }

    /// Binds the default per-user IPC socket listener.
    pub fn start_server(tx: flume::Sender<IpcRequest>) -> Option<IpcServerGuard> {
        start_server_at(socket_path(), tx)
    }
}

#[cfg(not(unix))]
mod imp {
    use super::IpcRequest;

    /// No-op IPC server guard on non-Unix platforms.
    pub struct IpcServerGuard;

    /// Always returns `false` on non-Unix platforms.
    pub fn try_send(_req: &IpcRequest) -> bool {
        false
    }

    /// Always returns `None` on non-Unix platforms.
    pub fn start_server(_tx: flume::Sender<IpcRequest>) -> Option<IpcServerGuard> {
        None
    }
}

pub use imp::{start_server, try_send};

#[cfg(all(test, unix))]
mod tests {
    use std::path::PathBuf;
    use std::time::{Duration, SystemTime, UNIX_EPOCH};

    use super::{IpcLocation, IpcRequest, imp};

    #[test]
    fn unix_ipc_roundtrip_and_cleanup() {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos());
        let sock = std::env::temp_dir().join(format!(
            "arke-pilot-ipc-test-{}-{nanos}.sock",
            std::process::id()
        ));
        let (tx, rx) = flume::unbounded();

        let guard = imp::start_server_at(sock.clone(), tx).expect("start IPC server");
        let open_req = IpcRequest::Open {
            location: Some(IpcLocation::Folder(PathBuf::from("/tmp"))),
        };
        assert!(imp::try_send_to(&sock, &open_req));
        assert_eq!(rx.recv_timeout(Duration::from_secs(1)).expect("recv open"), open_req);

        assert!(imp::try_send_to(&sock, &IpcRequest::Quit));
        assert_eq!(
            rx.recv_timeout(Duration::from_secs(1)).expect("recv quit"),
            IpcRequest::Quit
        );

        drop(guard);
        assert!(!sock.exists());
    }
}
