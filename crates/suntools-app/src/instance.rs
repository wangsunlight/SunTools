use crate::state::{ActiveTool, AppEvent};
use async_channel::Sender;
use interprocess::local_socket::{
    GenericNamespaced, ListenerOptions, NameType, prelude::*, traits::ListenerExt,
};
use std::io::{Read, Write};
use std::time::{Duration, Instant};

/// The wire format admits exactly one action byte. No file names, command lines
/// or tool input can be supplied by the sender. 'S' also accepts legacy SHOW.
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
    Files = b'f',
    Timestamp = b't',
    Regex = b'r',
    Diff = b'd',
}

impl LaunchAction {
    const ALL: [Self; 13] = [
        Self::Show,
        Self::Settings,
        Self::Screenshot,
        Self::Silent,
        Self::Json,
        Self::Crypto,
        Self::Hash,
        Self::Cipher,
        Self::Jwt,
        Self::Files,
        Self::Timestamp,
        Self::Regex,
        Self::Diff,
    ];

    fn decode(byte: u8) -> Option<Self> {
        Self::ALL.into_iter().find(|a| *a as u8 == byte)
    }

    pub fn tool(name: &str) -> Option<Self> {
        Some(match name.to_ascii_lowercase().as_str() {
            "json" => Self::Json,
            "crypto" => Self::Crypto,
            "hash" => Self::Hash,
            "cipher" => Self::Cipher,
            "jwt" => Self::Jwt,
            "file" | "files" => Self::Files,
            "timestamp" | "ts" => Self::Timestamp,
            "regex" | "re" => Self::Regex,
            "diff" => Self::Diff,
            "settings" | "prefs" => Self::Settings,
            _ => return None,
        })
    }

    pub fn event(self) -> Option<AppEvent> {
        let crypto = |initial_tab| ActiveTool::Crypto {
            initial_tab,
            initial: None,
            initial_enc: None,
        };
        let tool = match self {
            Self::Show => return Some(AppEvent::ShowLauncher),
            Self::Screenshot => return Some(AppEvent::StartScreenshot),
            Self::Settings => return Some(AppEvent::OpenSettings),
            Self::Silent => return None,
            Self::Json => ActiveTool::Json { initial: None },
            Self::Crypto => crypto(0),
            Self::Hash => crypto(1),
            Self::Cipher => crypto(2),
            Self::Jwt => crypto(3),
            Self::Files => ActiveTool::Files {
                initial_query: None,
            },
            Self::Timestamp => ActiveTool::Timestamp { initial: None },
            Self::Regex => ActiveTool::Regex {
                pattern: None,
                text: None,
            },
            Self::Diff => ActiveTool::Diff {
                left: None,
                right: None,
                json_mode: false,
            },
        };
        Some(AppEvent::OpenTool(tool))
    }
}

const SOCKET_NAME: &str = "dev.suntools.app.ipc";

fn socket_name() -> Option<interprocess::local_socket::Name<'static>> {
    if GenericNamespaced::is_supported() {
        SOCKET_NAME.to_ns_name::<GenericNamespaced>().ok()
    } else {
        None
    }
}

// Named pipes do not support receive timeouts. Poll only while the launch
// request is in flight, so an idle connection cannot stall subsequent launches.
fn receive(mut stream: LocalSocketStream) -> Option<LaunchAction> {
    stream.set_nonblocking(true).ok()?;
    let deadline = Instant::now() + Duration::from_millis(500);
    let mut byte = [0];
    loop {
        match stream.read(&mut byte) {
            Ok(1) => return LaunchAction::decode(byte[0]),
            Err(e)
                if e.kind() == std::io::ErrorKind::WouldBlock || e.raw_os_error() == Some(232) => {}
            // A connected, empty Windows pipe may return a zero-byte read.
            Ok(0) if cfg!(windows) => {}
            _ => return None,
        }
        if Instant::now() >= deadline {
            return None;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
}

pub fn forward_or_listen(action: LaunchAction, events_tx: Sender<AppEvent>) -> bool {
    let Some(name) = socket_name() else {
        return false;
    };
    let forward = || {
        LocalSocketStream::connect(name.clone())
            .and_then(|mut stream| stream.write_all(&[action as u8]))
            .is_ok()
    };
    if forward() {
        return true;
    }
    let Ok(listener) = ListenerOptions::new().name(name.clone()).create_sync() else {
        return forward();
    };
    std::thread::Builder::new()
        .name("suntools-single-instance".into())
        .spawn(move || {
            for conn in listener.incoming().flatten() {
                if let Some(event) = receive(conn).and_then(LaunchAction::event)
                    && events_tx.try_send(event).is_err()
                {
                    break;
                }
            }
        })
        .expect("cannot start single-instance listener");
    false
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
        let label = format!("dev.suntools.test.{}", std::process::id());
        let name = label.as_str().to_ns_name::<GenericNamespaced>().unwrap();
        let listener = ListenerOptions::new()
            .name(name.clone())
            .create_sync()
            .unwrap();
        let sender = std::thread::spawn(move || {
            let mut client = LocalSocketStream::connect(
                label.as_str().to_ns_name::<GenericNamespaced>().unwrap(),
            )
            .unwrap();
            std::thread::sleep(Duration::from_millis(30));
            client.write_all(&[LaunchAction::Diff as u8]).unwrap();
        });
        let conn = listener.accept().unwrap();
        assert_eq!(receive(conn), Some(LaunchAction::Diff));
        sender.join().unwrap();
    }
}
