use crate::state::AppEvent;
use async_channel::Sender;
use interprocess::local_socket::{
    GenericNamespaced, ListenerOptions, NameType, prelude::*, traits::ListenerExt,
};
use std::io::Write;

const SOCKET_NAME: &str = "dev.suntools.app.ipc";

fn socket_name() -> Option<interprocess::local_socket::Name<'static>> {
    if GenericNamespaced::is_supported() {
        SOCKET_NAME.to_ns_name::<GenericNamespaced>().ok()
    } else {
        None
    }
}

/// Checks if another SunTools instance is already running.
/// If so, sends a wake-up signal and returns `true` (caller should exit immediately).
pub fn notify_existing_instance() -> bool {
    let Some(name) = socket_name() else {
        return false;
    };
    if let Ok(mut stream) = LocalSocketStream::connect(name) {
        let _ = stream.write_all(b"SHOW\n");
        let _ = stream.flush();
        return true;
    }
    false
}

/// Starts listening for subsequent SunTools launches and forwards wake-up events to GPUI.
pub fn start_instance_listener(events_tx: Sender<AppEvent>) {
    let Some(name) = socket_name() else {
        return;
    };
    let Ok(listener) = ListenerOptions::new().name(name).create_sync() else {
        return;
    };
    std::thread::Builder::new()
        .name("suntools-single-instance".into())
        .spawn(move || {
            for conn in listener.incoming().flatten() {
                drop(conn);
                let _ = events_tx.try_send(AppEvent::ShowLauncher);
            }
        })
        .ok();
}
