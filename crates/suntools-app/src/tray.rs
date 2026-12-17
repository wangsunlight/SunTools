use crate::state::AppEvent;
use anyhow::{Context, Result};
use async_channel::Sender;
use muda::{Menu, MenuEvent, MenuId, MenuItem, PredefinedMenuItem};
use tray_icon::{Icon, MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};

const TRAY_PNG: &[u8] = include_bytes!("../../../assets/tray.png");

const ID_OPEN: &str = "tray.open";
const ID_SCREENSHOT: &str = "tray.screenshot";
const ID_SETTINGS: &str = "tray.settings";
const ID_QUIT: &str = "tray.quit";

/// Holds the native system tray / menu bar icon alive for the lifetime of the application.
pub struct TrayController {
    _tray: TrayIcon,
}

impl TrayController {
    pub fn new(events_tx: Sender<AppEvent>) -> Result<Self> {
        let img = image::load_from_memory(TRAY_PNG)
            .context("failed to decode embedded tray icon")?
            .to_rgba8();
        let (w, h) = img.dimensions();
        let icon = Icon::from_rgba(img.into_raw(), w, h).context("failed to build tray Icon")?;

        let menu = Menu::new();
        let item_open = MenuItem::with_id(MenuId::new(ID_OPEN), "打开 SunTools", true, None);
        let item_shot = MenuItem::with_id(MenuId::new(ID_SCREENSHOT), "屏幕截图", true, None);
        let item_settings = MenuItem::with_id(MenuId::new(ID_SETTINGS), "设置...", true, None);
        let item_quit = MenuItem::with_id(MenuId::new(ID_QUIT), "退出 SunTools", true, None);
        let _ = menu.append(&item_open);
        let _ = menu.append(&item_shot);
        let _ = menu.append(&PredefinedMenuItem::separator());
        let _ = menu.append(&item_settings);
        let _ = menu.append(&PredefinedMenuItem::separator());
        let _ = menu.append(&item_quit);

        let tray = TrayIconBuilder::new()
            .with_tooltip("SunTools — 效率工具平台")
            .with_icon(icon)
            .with_menu(Box::new(menu))
            .with_menu_on_left_click(false)
            .build()
            .context("failed to create system tray icon")?;

        let tx_menu = events_tx.clone();
        std::thread::Builder::new()
            .name("suntools-tray-menu".into())
            .spawn(move || {
                let rx = MenuEvent::receiver();
                while let Ok(ev) = rx.recv() {
                    match ev.id.0.as_str() {
                        ID_OPEN => {
                            let _ = tx_menu.try_send(AppEvent::ShowLauncher);
                        }
                        ID_SCREENSHOT => {
                            let _ = tx_menu.try_send(AppEvent::StartScreenshot);
                        }
                        ID_SETTINGS => {
                            let _ = tx_menu.try_send(AppEvent::OpenSettings);
                        }
                        ID_QUIT => {
                            let _ = tx_menu.try_send(AppEvent::Quit);
                        }
                        _ => {}
                    }
                }
            })
            .ok();

        std::thread::Builder::new()
            .name("suntools-tray-click".into())
            .spawn(move || {
                let rx = TrayIconEvent::receiver();
                while let Ok(ev) = rx.recv() {
                    if let TrayIconEvent::Click {
                        button: MouseButton::Left,
                        button_state: MouseButtonState::Up,
                        ..
                    } = ev
                    {
                        let _ = events_tx.try_send(AppEvent::ToggleLauncher);
                    }
                }
            })
            .ok();

        Ok(Self { _tray: tray })
    }
}
