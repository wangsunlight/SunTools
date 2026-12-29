use crate::state::{ActiveTool, AppEvent};
use async_channel::Sender;
use interprocess::ConnectWaitMode;
use interprocess::local_socket::{
    ConnectOptions, ListenerOptions, Name, prelude::*, traits::ListenerExt,
};
use std::io::{ErrorKind, Read, Write};
#[cfg(unix)]
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

/// The wire format admits exactly one action byte. No file names, command lines
/// or tool input can be supplied by the sender.
#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum LaunchAction {
    #[default]
    Show = b'S',
    Settings = b'P',
    Screenshot = b'C',
    Silent = b'-',
    Json = b'j',
    Crypto = b'e',
    Hash = b'h',
    Cipher = b'c',
    Jwt = b'w',
    Timestamp = b't',
    Cron = b'n',
    Qr = b'q',
    Password = b'p',
    Ip = b'i',
    Curl = b'r',
}

impl LaunchAction {
    const ALL: [Self; 15] = [
        Self::Show,
        Self::Settings,
        Self::Screenshot,
        Self::Silent,
        Self::Json,
        Self::Crypto,
        Self::Hash,
        Self::Cipher,
        Self::Jwt,
        Self::Timestamp,
        Self::Cron,
        Self::Qr,
        Self::Password,
        Self::Ip,
        Self::Curl,
    ];

    fn decode(byte: u8) -> Option<Self> {
        Self::ALL.into_iter().find(|a| *a as u8 == byte)
    }

    pub fn tool(name: &str) -> Option<Self> {
        if matches!(name.to_ascii_lowercase().as_str(), "settings" | "prefs") {
            return Some(Self::Settings);
        }
        let spec = suntools_plugin::builtin::by_cli_name(name)?;
        Self::decode(spec.ipc_byte?)
    }

    pub fn event(self) -> Option<AppEvent> {
        use suntools_plugin::builtin::ToolRoute;
        let route = match self {
            Self::Show => return Some(AppEvent::ShowLauncher),
            Self::Screenshot => return Some(AppEvent::StartScreenshot),
            Self::Settings => return Some(AppEvent::OpenSettings),
            Self::Silent => return None,
            Self::Json => ToolRoute::Json,
            Self::Crypto => ToolRoute::Crypto,
            Self::Hash => ToolRoute::Hash,
            Self::Cipher => ToolRoute::Cipher,
            Self::Jwt => ToolRoute::Jwt,
            Self::Timestamp => ToolRoute::Timestamp,
            Self::Cron => ToolRoute::Cron,
            Self::Qr => ToolRoute::Qr,
            Self::Password => ToolRoute::Password,
            Self::Ip => ToolRoute::Ip,
            Self::Curl => ToolRoute::Curl,
        };
        ActiveTool::from_route(route, &serde_json::Value::Null).map(AppEvent::OpenTool)
    }
}

pub enum InstanceRole {
    /// Forwarded the action to an already-running SunTools instance; caller should exit.
    Forwarded,
    /// This process is the primary instance. Keep the guard alive until shutdown so the IPC
    /// listener stops cleanly and removes its socket file on exit.
    Primary(Option<InstanceGuard>),
}

pub struct InstanceGuard {
    shutdown: Arc<AtomicBool>,
    wake_name: Name<'static>,
    #[cfg(unix)]
    sock_path: Option<PathBuf>,
    handle: Option<std::thread::JoinHandle<()>>,
}

impl Drop for InstanceGuard {
    fn drop(&mut self) {
        self.shutdown.store(true, Ordering::SeqCst);
        // Windows discards a pipe connection that closes before accept(). Keep
        // the wake-up client alive while the listener finishes its current read.
        let wake = ConnectOptions::new()
            .name(self.wake_name.clone())
            .wait_mode(ConnectWaitMode::Timeout(Duration::from_millis(500)))
            .connect_sync();
        if let Some(handle) = self.handle.take() {
            match wake {
                Ok(_client) => {
                    let _ = handle.join();
                }
                Err(err) => tracing::warn!("could not wake instance listener: {err}"),
            }
        }
        #[cfg(unix)]
        if let Some(path) = &self.sock_path {
            let _ = std::fs::remove_file(path);
        }
    }
}

struct IpcEndpoint {
    name: Name<'static>,
    #[cfg(unix)]
    sock_path: PathBuf,
}

#[cfg(windows)]
fn resolve_endpoint() -> Option<IpcEndpoint> {
    use interprocess::local_socket::{GenericNamespaced, NameType};
    if !GenericNamespaced::is_supported() {
        return None;
    }
    let user_id = suntools_platform::current_user_ipc_id();
    let label = format!("dev.suntools.app.ipc.{user_id}");
    let name = label.to_ns_name::<GenericNamespaced>().ok()?;
    Some(IpcEndpoint { name })
}

#[cfg(unix)]
fn current_euid() -> u32 {
    unsafe extern "C" {
        fn geteuid() -> u32;
    }
    // SAFETY: POSIX `geteuid` has no preconditions and is thread-safe.
    unsafe { geteuid() }
}

#[cfg(unix)]
fn ensure_private_ipc_dir(dir: &std::path::Path) -> Option<()> {
    use std::os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt};

    let euid = current_euid();
    if let Some(parent) = dir.parent() {
        std::fs::create_dir_all(parent).ok()?;
    }
    match std::fs::DirBuilder::new().mode(0o700).create(dir) {
        Ok(()) => {}
        Err(err) if err.kind() == ErrorKind::AlreadyExists => {}
        Err(err) => {
            tracing::warn!("failed to create IPC dir {}: {err}", dir.display());
            return None;
        }
    }
    let meta = std::fs::symlink_metadata(dir).ok()?;
    if meta.file_type().is_symlink() || !meta.is_dir() || meta.uid() != euid {
        tracing::warn!(
            "refusing unsafe IPC directory {} (symlink={}, is_dir={}, uid={}, euid={euid})",
            dir.display(),
            meta.file_type().is_symlink(),
            meta.is_dir(),
            meta.uid()
        );
        return None;
    }
    if let Err(err) = std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700)) {
        tracing::warn!(
            "failed to tighten IPC dir permissions {}: {err}",
            dir.display()
        );
        return None;
    }
    Some(())
}

#[cfg(unix)]
fn resolve_endpoint() -> Option<IpcEndpoint> {
    use interprocess::local_socket::GenericFilePath;

    // Unix domain socket paths have a 104-byte limit on macOS (`sun_path`). Prefer the user's
    // cache directory when short enough, falling back to a per-uid directory in `$TMPDIR`.
    let candidate_dir = suntools_platform::AppPaths::resolve()
        .ok()
        .map(|p| p.cache_dir.join("run"))
        .filter(|dir| dir.join("ipc.sock").as_os_str().len() <= 96)
        .unwrap_or_else(|| std::env::temp_dir().join(format!("suntools-ipc-{}", current_euid())));

    ensure_private_ipc_dir(&candidate_dir)?;
    let sock_path = candidate_dir.join("ipc.sock");
    let name = sock_path.clone().to_fs_name::<GenericFilePath>().ok()?;
    Some(IpcEndpoint { name, sock_path })
}

#[cfg(not(any(windows, unix)))]
fn resolve_endpoint() -> Option<IpcEndpoint> {
    None
}

// Named pipes do not support receive timeouts. Poll only while the launch
// request is in flight, so an idle connection cannot stall subsequent launches.
fn receive(mut stream: LocalSocketStream, shutdown: &AtomicBool) -> Option<LaunchAction> {
    stream.set_nonblocking(true).ok()?;
    let deadline = Instant::now() + Duration::from_millis(500);
    let mut byte = [0];
    loop {
        match stream.read(&mut byte) {
            Ok(1) => return LaunchAction::decode(byte[0]),
            Err(e) if e.kind() == ErrorKind::WouldBlock || e.raw_os_error() == Some(232) => {}
            // A connected, empty Windows pipe may return a zero-byte read.
            Ok(0) if cfg!(windows) => {}
            _ => return None,
        }
        if shutdown.load(Ordering::SeqCst) || Instant::now() >= deadline {
            return None;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn try_forward(name: &Name<'static>, action: LaunchAction) -> std::io::Result<()> {
    let mut stream = ConnectOptions::new()
        .name(name.clone())
        .wait_mode(ConnectWaitMode::Timeout(Duration::from_millis(750)))
        .connect_sync()?;
    stream.write_all(&[action as u8])?;
    let _ = stream.flush();
    Ok(())
}

fn bind_listener(endpoint: &IpcEndpoint) -> std::io::Result<LocalSocketListener> {
    #[cfg(windows)]
    {
        use interprocess::os::windows::local_socket::ListenerOptionsExt as _;
        use interprocess::os::windows::security_descriptor::{
            AsSecurityDescriptorExt as _, BorrowedSecurityDescriptor,
        };
        let mut opts = ListenerOptions::new().name(endpoint.name.clone());
        if let Some(sd) = suntools_platform::with_current_user_security_descriptor(|ptr| unsafe {
            BorrowedSecurityDescriptor::from_ptr(ptr).to_owned_sd().ok()
        })
        .flatten()
        {
            opts = opts.security_descriptor(sd);
        }
        opts.create_sync()
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        // Note: `interprocess` 2.4's `ListenerOptionsExt::mode()` returns `Unsupported` on macOS
        // because `fchmod` on unbound sockets is not supported there. The parent dir is already
        // `0700`, and we immediately restrict the socket file itself to `0600` upon bind.
        let listener = ListenerOptions::new()
            .name(endpoint.name.clone())
            .create_sync()?;
        if let Err(err) =
            std::fs::set_permissions(&endpoint.sock_path, std::fs::Permissions::from_mode(0o600))
        {
            drop(listener);
            let _ = std::fs::remove_file(&endpoint.sock_path);
            return Err(err);
        }
        Ok(listener)
    }
    #[cfg(not(any(windows, unix)))]
    {
        ListenerOptions::new()
            .name(endpoint.name.clone())
            .create_sync()
    }
}

const MAX_CONSECUTIVE_ACCEPT_ERRORS: u32 = 16;

fn spawn_listener(
    listener: LocalSocketListener,
    endpoint: IpcEndpoint,
    events_tx: Sender<AppEvent>,
) -> Option<InstanceGuard> {
    spawn_listener_inner(
        listener,
        endpoint,
        events_tx,
        #[cfg(test)]
        None,
    )
}

fn spawn_listener_inner(
    listener: LocalSocketListener,
    endpoint: IpcEndpoint,
    events_tx: Sender<AppEvent>,
    #[cfg(test)] on_accept: Option<std::sync::mpsc::Sender<()>>,
) -> Option<InstanceGuard> {
    let shutdown = Arc::new(AtomicBool::new(false));
    let shutdown_bg = Arc::clone(&shutdown);
    let handle = std::thread::Builder::new()
        .name("suntools-single-instance".into())
        .spawn(move || {
            let mut consecutive_errors: u32 = 0;
            for conn in listener.incoming() {
                if shutdown_bg.load(Ordering::SeqCst) {
                    break;
                }
                let conn = match conn {
                    Ok(conn) => {
                        consecutive_errors = 0;
                        conn
                    }
                    Err(err) => {
                        consecutive_errors = consecutive_errors.saturating_add(1);
                        tracing::warn!(
                            "single-instance accept error ({consecutive_errors}/{MAX_CONSECUTIVE_ACCEPT_ERRORS}): {err}"
                        );
                        if consecutive_errors >= MAX_CONSECUTIVE_ACCEPT_ERRORS {
                            tracing::error!(
                                "stopping single-instance listener after repeated accept errors"
                            );
                            break;
                        }
                        let backoff_ms = u64::from(consecutive_errors).min(10) * 20;
                        std::thread::sleep(Duration::from_millis(backoff_ms));
                        continue;
                    }
                };
                #[cfg(test)]
                if let Some(ref notify) = on_accept {
                    let _ = notify.send(());
                }
                if let Some(event) = receive(conn, &shutdown_bg).and_then(LaunchAction::event)
                    && events_tx.try_send(event).is_err()
                {
                    break;
                }
            }
            drop(listener);
        })
        .ok()?;
    Some(InstanceGuard {
        shutdown,
        wake_name: endpoint.name,
        #[cfg(unix)]
        sock_path: Some(endpoint.sock_path),
        handle: Some(handle),
    })
}

pub fn forward_or_listen(action: LaunchAction, events_tx: Sender<AppEvent>) -> InstanceRole {
    let Some(endpoint) = resolve_endpoint() else {
        return InstanceRole::Primary(None);
    };

    match try_forward(&endpoint.name, action) {
        Ok(()) => return InstanceRole::Forwarded,
        #[cfg(unix)]
        Err(err) if err.kind() == ErrorKind::ConnectionRefused => {
            // Stale socket left behind by an unclean exit or crash: remove ONLY when connect()
            // actively refused (confirming no live process is listening on it).
            let _ = std::fs::remove_file(&endpoint.sock_path);
        }
        Err(_) => {}
    }

    match bind_listener(&endpoint) {
        Ok(listener) => InstanceRole::Primary(spawn_listener(listener, endpoint, events_tx)),
        Err(_) => {
            // Another instance may have won a startup race between connect() and bind(),
            // or may still be creating/accepting its pipe/socket. Retry with short backoff.
            for delay_ms in [25u64, 60, 120] {
                if try_forward(&endpoint.name, action).is_ok() {
                    return InstanceRole::Forwarded;
                }
                std::thread::sleep(Duration::from_millis(delay_ms));
                if let Ok(listener) = bind_listener(&endpoint) {
                    return InstanceRole::Primary(spawn_listener(listener, endpoint, events_tx));
                }
            }
            if try_forward(&endpoint.name, action).is_ok() {
                InstanceRole::Forwarded
            } else {
                InstanceRole::Primary(None)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn secondary_launch_dispatches_only_known_actions() {
        for action in LaunchAction::ALL {
            assert_eq!(LaunchAction::decode(action as u8), Some(action));
        }
        assert_eq!(LaunchAction::decode(0), None);
        let launch = |arg: &str| crate::parse_launch_args([arg.to_owned()]).action.event();
        assert!(matches!(
            launch("--open=qr"),
            Some(AppEvent::OpenTool(ActiveTool::Qr {
                initial: None,
                scan: false
            }))
        ));
        assert!(matches!(
            launch("--open=password"),
            Some(AppEvent::OpenTool(ActiveTool::Password))
        ));
        assert!(matches!(
            launch("--open=ip"),
            Some(AppEvent::OpenTool(ActiveTool::Ip { initial: None }))
        ));
        assert!(matches!(
            launch("--open=curl"),
            Some(AppEvent::OpenTool(ActiveTool::Curl { initial: None }))
        ));
        assert!(matches!(
            launch("--open=http"),
            Some(AppEvent::OpenTool(ActiveTool::Curl { initial: None }))
        ));
        assert!(matches!(
            launch("--open=hash"),
            Some(AppEvent::OpenTool(ActiveTool::Crypto {
                initial_tab: 1,
                ..
            }))
        ));
        assert!(matches!(
            launch("--open=prefs"),
            Some(AppEvent::OpenSettings)
        ));
        assert!(matches!(launch("--settings"), Some(AppEvent::OpenSettings)));
        assert!(matches!(
            launch("--screenshot"),
            Some(AppEvent::StartScreenshot)
        ));
        assert!(launch("--silent").is_none());
    }

    #[test]
    fn local_socket_round_trip() {
        #[cfg(windows)]
        let name = {
            use interprocess::local_socket::GenericNamespaced;
            format!("dev.suntools.test.{}", std::process::id())
                .to_ns_name::<GenericNamespaced>()
                .unwrap()
        };
        #[cfg(unix)]
        let (name, sock_path) = {
            use interprocess::local_socket::GenericFilePath;
            let p = std::env::temp_dir().join(format!("suntools-test-{}.sock", std::process::id()));
            let _ = std::fs::remove_file(&p);
            (p.clone().to_fs_name::<GenericFilePath>().unwrap(), p)
        };

        let listener = ListenerOptions::new()
            .name(name.clone())
            .create_sync()
            .unwrap();
        let (accepted_tx, accepted_rx) = std::sync::mpsc::channel();
        let client_name = name.clone();
        let sender = std::thread::spawn(move || {
            let mut client = LocalSocketStream::connect(client_name).unwrap();
            accepted_rx
                .recv_timeout(Duration::from_secs(2))
                .expect("server should accept before client sends");
            client.write_all(&[LaunchAction::Json as u8]).unwrap();
        });
        let conn = listener.accept().unwrap();
        accepted_tx.send(()).unwrap();
        assert_eq!(
            receive(conn, &AtomicBool::new(false)),
            Some(LaunchAction::Json)
        );
        sender.join().unwrap();
        drop(listener);
        #[cfg(unix)]
        let _ = std::fs::remove_file(sock_path);
    }

    #[test]
    fn instance_guard_shuts_down_listener_cleanly() {
        #[cfg(windows)]
        let endpoint = {
            use interprocess::local_socket::GenericNamespaced;
            let name = format!("dev.suntools.shutdown.{}", std::process::id())
                .to_ns_name::<GenericNamespaced>()
                .unwrap();
            IpcEndpoint { name }
        };
        #[cfg(unix)]
        let endpoint = {
            use interprocess::local_socket::GenericFilePath;
            let sock_path =
                std::env::temp_dir().join(format!("suntools-shutdown-{}.sock", std::process::id()));
            let _ = std::fs::remove_file(&sock_path);
            let name = sock_path.clone().to_fs_name::<GenericFilePath>().unwrap();
            IpcEndpoint { name, sock_path }
        };

        let listener = bind_listener(&endpoint).unwrap();
        let (tx, rx) = async_channel::unbounded();
        let wake_name = endpoint.name.clone();
        let guard = spawn_listener(listener, endpoint, tx).unwrap();
        try_forward(&wake_name, LaunchAction::Settings).unwrap();
        let ev = rx.recv_blocking().unwrap();
        assert!(matches!(ev, AppEvent::OpenSettings));
        drop(guard);
        // After clean shutdown, connecting should fail instead of hanging.
        assert!(try_forward(&wake_name, LaunchAction::Show).is_err());
    }

    #[cfg(windows)]
    #[test]
    fn shutdown_while_another_client_is_still_sending() {
        use interprocess::local_socket::GenericNamespaced;
        use std::sync::mpsc;

        let name = format!("dev.suntools.busy.{}", std::process::id())
            .to_ns_name::<GenericNamespaced>()
            .unwrap();
        let endpoint = IpcEndpoint { name: name.clone() };
        let listener = bind_listener(&endpoint).unwrap();
        let (tx, _rx) = async_channel::unbounded();
        let (accepted_tx, accepted_rx) = mpsc::channel();
        let guard = spawn_listener_inner(listener, endpoint, tx, Some(accepted_tx)).unwrap();
        // Leave the listener reading the first client when shutdown starts.
        let _busy = LocalSocketStream::connect(name).unwrap();
        accepted_rx
            .recv_timeout(Duration::from_secs(2))
            .expect("listener should accept busy client");
        let (done, wait) = mpsc::channel();
        std::thread::spawn(move || {
            drop(guard);
            let _ = done.send(());
        });
        wait.recv_timeout(Duration::from_secs(3))
            .expect("shutdown blocked waiting for a second wake-up");
    }

    #[test]
    fn launch_action_stays_in_sync_with_builtin_tool_specs() {
        for spec in suntools_plugin::builtin::TOOLS {
            if let Some(byte) = spec.ipc_byte {
                let decoded = LaunchAction::decode(byte).expect("missing LaunchAction byte");
                assert!(decoded.event().is_some(), "no event for {}", spec.key);
                for &alias in spec.cli_names {
                    assert_eq!(LaunchAction::tool(alias), Some(decoded), "alias {alias}");
                }
            } else {
                assert!(
                    spec.cli_names.is_empty(),
                    "tool {} has CLI aliases without an IPC byte",
                    spec.key
                );
            }
        }
    }
}
