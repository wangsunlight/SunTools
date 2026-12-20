use crate::icons::SMALL_ICON_PNG;
use crate::state::AppEvent;
use anyhow::{Context, Result};
use async_channel::Sender;
use muda::{Menu, MenuEvent, MenuId, MenuItem, PredefinedMenuItem};
use tray_icon::{Icon, MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};

const ID_OPEN: &str = "tray.open";
const ID_SCREENSHOT: &str = "tray.screenshot";
const ID_PIN_CLIP: &str = "tray.pin_clip";
const ID_TOGGLE_PINS: &str = "tray.toggle_pins";
const ID_RESTORE_PINS: &str = "tray.restore_pins";
const ID_SETTINGS: &str = "tray.settings";
const ID_CHECK_UPDATES: &str = "tray.check_updates";
const ID_QUIT: &str = "tray.quit";

/// Holds the native system tray / menu bar icon alive for the lifetime of the application.
pub struct TrayController {
    _tray: TrayIcon,
}

impl TrayController {
    pub fn new(events_tx: Sender<AppEvent>) -> Result<Self> {
        // Both tray and pin menus use muda's single application-wide dispatcher.
        // Pin commands must still work if the tray icon cannot be created.
        let tx = events_tx.clone();
        MenuEvent::set_event_handler(Some(move |ev: MenuEvent| {
            let event = match ev.id.0.as_str() {
                ID_OPEN => AppEvent::ShowLauncher,
                ID_SCREENSHOT => AppEvent::StartScreenshot,
                ID_PIN_CLIP => AppEvent::PinClipboard,
                ID_TOGGLE_PINS => AppEvent::ToggleAllPins,
                ID_RESTORE_PINS => AppEvent::RestoreAllPinsClickThrough,
                ID_SETTINGS => AppEvent::OpenSettings,
                ID_CHECK_UPDATES => AppEvent::CheckForUpdates,
                ID_QUIT => AppEvent::Quit,
                id => {
                    let Some((target, cmd)) = crate::views::pin::PinCommand::from_menu_id(id)
                    else {
                        return;
                    };
                    AppEvent::PinCommand(target, cmd)
                }
            };
            let _ = tx.try_send(event);
        }));
        let img = image::load_from_memory(SMALL_ICON_PNG)
            .context("failed to decode embedded tray icon")?
            .to_rgba8();
        let (w, h) = img.dimensions();
        let icon = Icon::from_rgba(img.into_raw(), w, h).context("failed to build tray Icon")?;

        let menu = Menu::new();
        let item_open = MenuItem::with_id(MenuId::new(ID_OPEN), "打开 SunTools", true, None);
        let item_shot = MenuItem::with_id(MenuId::new(ID_SCREENSHOT), "屏幕截图", true, None);
        let item_pin_clip = MenuItem::with_id(MenuId::new(ID_PIN_CLIP), "贴图剪贴板", true, None);
        let item_toggle_pins = MenuItem::with_id(
            MenuId::new(ID_TOGGLE_PINS),
            "显示 / 隐藏全部贴图",
            true,
            None,
        );
        let item_restore_pins =
            MenuItem::with_id(MenuId::new(ID_RESTORE_PINS), "取消全部贴图穿透", true, None);
        let item_settings = MenuItem::with_id(MenuId::new(ID_SETTINGS), "设置...", true, None);
        let item_updates =
            MenuItem::with_id(MenuId::new(ID_CHECK_UPDATES), "检查更新...", true, None);
        let item_quit = MenuItem::with_id(MenuId::new(ID_QUIT), "退出 SunTools", true, None);
        let _ = menu.append(&item_open);
        let _ = menu.append(&item_shot);
        let _ = menu.append(&item_pin_clip);
        let _ = menu.append(&PredefinedMenuItem::separator());
        let _ = menu.append(&item_toggle_pins);
        let _ = menu.append(&item_restore_pins);
        let _ = menu.append(&PredefinedMenuItem::separator());
        let _ = menu.append(&item_settings);
        let _ = menu.append(&item_updates);
        let _ = menu.append(&PredefinedMenuItem::separator());
        let _ = menu.append(&item_quit);

        let tray = TrayIconBuilder::new()
            .with_tooltip("SunTools — 效率工具平台")
            .with_icon(icon)
            .with_menu(Box::new(menu))
            .with_menu_on_left_click(false)
            .build()
            .context("failed to create system tray icon")?;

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
