//! 系统托盘：图标 + 右键菜单（打开主窗口 / 一键启动远程 / 一键停止远程 / 重启 Tailscale / 退出控制台）。

use crate::local_services::{ActionOutcome, LocalAction};
use crate::{perform_local_action, show_main_window, AppState, EVENT_VISIBILITY};
use tauri::image::Image;
use tauri::menu::{Menu, MenuItem, PredefinedMenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Emitter, Manager};

pub const TRAY_ID: &str = "main-tray";
const TOOLTIP: &str = "远程串流控制台";

struct StartMenuItem(MenuItem<tauri::Wry>);

fn start_label(engine: &str) -> &'static str {
    match LocalAction::start_for_engine(engine) {
        LocalAction::StartApollo => "一键启动远程（Apollo）",
        _ => "一键启动远程（Osmium）",
    }
}

pub fn update_start_label(app: &AppHandle, engine: &str) -> tauri::Result<()> {
    app.state::<StartMenuItem>().0.set_text(start_label(engine))
}

pub fn create_tray(app: &AppHandle) -> tauri::Result<()> {
    let show = MenuItem::with_id(app, "show", "打开主窗口", true, None::<&str>)?;
    let engine = app.state::<AppState>().config().active_engine;
    let start = MenuItem::with_id(app, "start", start_label(&engine), true, None::<&str>)?;
    let stop = MenuItem::with_id(app, "stop", "一键停止远程", true, None::<&str>)?;
    let restart = MenuItem::with_id(app, "restart-tailscale", "重启 Tailscale", true, None::<&str>)?;
    let quit = MenuItem::with_id(app, "quit", "退出控制台", true, None::<&str>)?;
    let sep1 = PredefinedMenuItem::separator(app)?;
    let sep2 = PredefinedMenuItem::separator(app)?;
    let menu = Menu::with_items(app, &[&show, &sep1, &start, &stop, &restart, &sep2, &quit])?;

    let icon = Image::from_bytes(include_bytes!("../icons/tray.png"))
        .ok()
        .or_else(|| app.default_window_icon().cloned());

    let mut builder = TrayIconBuilder::with_id(TRAY_ID)
        .tooltip(TOOLTIP)
        .menu(&menu)
        .show_menu_on_left_click(false)
        .on_menu_event(|app, event| match event.id().as_ref() {
            "show" => show_main_window(app),
            "quit" => {
                // 仅退出控制台本身，不停止 Apollo / Tailscale，避免串流中误关导致断线
                let _ = app.emit(EVENT_VISIBILITY, false);
                app.exit(0);
            }
            id => {
                let action = if id == "start" {
                    Some(LocalAction::start_for_engine(&app.state::<AppState>().config().active_engine))
                } else {
                    LocalAction::parse(id)
                };
                if let Some(action) = action {
                    let handle = app.clone();
                    tauri::async_runtime::spawn(async move {
                        let _ = perform_local_action(handle, action, "tray").await;
                    });
                }
            }
        })
        .on_tray_icon_event(|tray, event| match event {
            TrayIconEvent::Click { button: MouseButton::Left, button_state: MouseButtonState::Up, .. }
            | TrayIconEvent::DoubleClick { button: MouseButton::Left, .. } => {
                show_main_window(tray.app_handle());
            }
            _ => {}
        });
    if let Some(icon) = icon {
        builder = builder.icon(icon);
    }
    builder.build(app)?;
    app.manage(StartMenuItem(start));
    Ok(())
}

/// 动作完成后更新托盘提示文字，窗口隐藏时也能看到结果。
pub fn update_tooltip(app: &AppHandle, outcome: &ActionOutcome) {
    if let Some(tray) = app.tray_by_id(TRAY_ID) {
        let result = if outcome.ok {
            "成功"
        } else {
            match outcome.status.as_str() {
                "busy" => "忙碌",
                "timeout" => "结果待确认",
                "cancelled" => "已取消",
                _ => "失败",
            }
        };
        let _ = tray.set_tooltip(Some(format!("{TOOLTIP}\n上次动作：{}（{result}）", outcome.label)));
    }
}
