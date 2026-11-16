//! The tray icon: shows whether the microphone is on, and has the menu.

use tauri::image::Image;
use tauri::menu::{Menu, MenuItem};
use tauri::tray::TrayIconBuilder;
use tauri::AppHandle;

use crate::dictation;
use crate::state::{show_window, Phase};

const TRAY_ID: &str = "main";
const ICON_IDLE: &[u8] = include_bytes!("../icons/tray.png");
const ICON_RECORDING: &[u8] = include_bytes!("../icons/tray-recording.png");

pub fn build(app: &AppHandle) -> tauri::Result<()> {
    let toggle = MenuItem::with_id(app, "toggle", "شروع یا پایان دیکته", true, None::<&str>)?;
    let show = MenuItem::with_id(app, "show", "باز کردن پنجره", true, None::<&str>)?;
    let quit = MenuItem::with_id(app, "quit", "خروج از برنامه", true, None::<&str>)?;
    let menu = Menu::with_items(app, &[&toggle, &show, &quit])?;
    TrayIconBuilder::with_id(TRAY_ID)
        .icon(Image::from_bytes(ICON_IDLE)?)
        .tooltip(tooltip(Phase::Idle))
        .menu(&menu)
        .on_menu_event(|app, event| match event.id.as_ref() {
            "toggle" => dictation::toggle(app, "tray"),
            "show" => show_window(app),
            "quit" => {
                crate::state::shared(app).log.info("app_quit", None, &[]);
                app.exit(0);
            }
            _ => {}
        })
        .build(app)?;
    Ok(())
}

fn tooltip(phase: Phase) -> &'static str {
    match phase {
        Phase::Idle => "دیکتهٔ میرزا",
        Phase::Recording => "دیکتهٔ میرزا: در حال شنیدن",
        Phase::Finishing => "دیکتهٔ میرزا: در حال نوشتن",
    }
}

pub fn show_phase(app: &AppHandle, phase: Phase) {
    let Some(tray) = app.tray_by_id(TRAY_ID) else {
        return;
    };
    let icon = if phase == Phase::Recording {
        ICON_RECORDING
    } else {
        ICON_IDLE
    };
    if let Ok(image) = Image::from_bytes(icon) {
        let _ = tray.set_icon(Some(image));
    }
    let _ = tray.set_tooltip(Some(tooltip(phase)));
}
