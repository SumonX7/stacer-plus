mod activity;
mod commands;
mod downloads;
mod mirrors;
mod operations;
mod packages;
mod protection;
mod stacer;
mod system;
mod util;

use tauri::menu::{MenuBuilder, MenuEvent, MenuItemBuilder, SubmenuBuilder};
use tauri::{AppHandle, Manager, RunEvent, WindowEvent};

use crate::operations::OperationState;

fn notify_ui(app: &AppHandle, channel: &str, payload: &str) {
    let Some(window) = app.get_webview_window("main") else {
        return;
    };
    let channel = serde_json::to_string(channel).unwrap_or_else(|_| "\"\"".to_string());
    let payload = serde_json::to_string(payload).unwrap_or_else(|_| "\"\"".to_string());
    let script =
        format!("window.__stacerPlusBridge && window.__stacerPlusBridge({channel}, {payload});");
    let _ = window.eval(script);
}

fn build_menu(app: &AppHandle) -> tauri::Result<()> {
    let about = MenuItemBuilder::with_id("about", "About Stacer Plus")
        .accelerator("F1")
        .build(app)?;
    let quit = MenuItemBuilder::with_id("quit", "Quit Stacer Plus")
        .accelerator("CmdOrCtrl+Q")
        .build(app)?;
    let overview = MenuItemBuilder::with_id("nav-dashboard", "Dashboard")
        .accelerator("Alt+1")
        .build(app)?;
    let cleaner = MenuItemBuilder::with_id("nav-cleaner", "System Cleaner")
        .accelerator("Alt+2")
        .build(app)?;
    let startup = MenuItemBuilder::with_id("nav-startup", "Startup Apps")
        .accelerator("Alt+3")
        .build(app)?;
    let services = MenuItemBuilder::with_id("nav-services", "Services")
        .accelerator("Alt+4")
        .build(app)?;
    let processes = MenuItemBuilder::with_id("nav-processes", "Processes")
        .accelerator("Alt+5")
        .build(app)?;
    let resources = MenuItemBuilder::with_id("nav-resources", "Resources")
        .accelerator("Alt+6")
        .build(app)?;
    let installed = MenuItemBuilder::with_id("nav-installed", "Installed software")
        .accelerator("Alt+7")
        .build(app)?;
    let updates = MenuItemBuilder::with_id("nav-updates", "Updates")
        .accelerator("Alt+8")
        .build(app)?;
    let activity = MenuItemBuilder::with_id("nav-activity", "Activity")
        .accelerator("Alt+9")
        .build(app)?;
    let refresh = MenuItemBuilder::with_id("refresh", "Refresh")
        .accelerator("CmdOrCtrl+R")
        .build(app)?;
    let shortcuts = MenuItemBuilder::with_id("shortcuts", "Keyboard shortcuts")
        .accelerator("CmdOrCtrl+/")
        .build(app)?;

    let app_menu = SubmenuBuilder::new(app, "Stacer Plus")
        .item(&about)
        .separator()
        .item(&quit)
        .build()?;
    let view_menu = SubmenuBuilder::new(app, "View")
        .item(&overview)
        .item(&cleaner)
        .item(&startup)
        .item(&services)
        .item(&processes)
        .item(&resources)
        .separator()
        .item(&installed)
        .item(&updates)
        .item(&activity)
        .separator()
        .item(&refresh)
        .build()?;
    let help_menu = SubmenuBuilder::new(app, "Help").item(&shortcuts).build()?;

    let menu = MenuBuilder::new(app)
        .item(&app_menu)
        .item(&view_menu)
        .item(&help_menu)
        .build()?;
    app.set_menu(menu)?;
    Ok(())
}

fn handle_menu_event(app: &AppHandle, event: MenuEvent) {
    match event.id().as_ref() {
        "nav-dashboard" => notify_ui(app, "navigate", "dashboard"),
        "nav-cleaner" => notify_ui(app, "navigate", "cleaner"),
        "nav-startup" => notify_ui(app, "navigate", "startup"),
        "nav-services" => notify_ui(app, "navigate", "services"),
        "nav-processes" => notify_ui(app, "navigate", "processes"),
        "nav-resources" => notify_ui(app, "navigate", "resources"),
        "nav-installed" => notify_ui(app, "navigate", "installed"),
        "nav-updates" => notify_ui(app, "navigate", "updates"),
        "nav-activity" => notify_ui(app, "navigate", "activity"),
        "refresh" => notify_ui(app, "refresh", ""),
        "shortcuts" => notify_ui(app, "help", "shortcuts"),
        "about" => notify_ui(app, "help", "about"),
        "quit" => {
            if app.state::<OperationState>().is_busy() {
                notify_ui(app, "close-blocked", "");
            } else {
                app.exit(0);
            }
        }
        _ => {}
    }
}

fn focus_main_window(app: &AppHandle) {
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.unminimize();
        let _ = window.show();
        let _ = window.set_focus();
    }
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    // The authorized worker never starts the window, plugins or IPC server.
    mirrors::dispatch_worker();
    if std::env::args_os().nth(1).as_deref()
        == Some(std::ffi::OsStr::new(operations::removal::FLAG))
    {
        std::process::exit(operations::removal::run());
    }
    if std::env::args_os().nth(1).as_deref()
        == Some(std::ffi::OsStr::new(operations::updates::FLAG))
    {
        std::process::exit(operations::updates::run_worker());
    }
    let app = tauri::Builder::default()
        .plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| {
            focus_main_window(app);
        }))
        .plugin(tauri_plugin_window_state::Builder::default().build())
        .plugin(tauri_plugin_dialog::init())
        .manage(OperationState::new())
        .manage(stacer::system_info::SystemState::new(
            stacer::system_info::SystemTracker::new(),
        ))
        .invoke_handler(tauri::generate_handler![
            commands::get_system_metrics,
            commands::scan_cleaner,
            commands::clean_selected,
            commands::clean_ram,
            commands::get_processes,
            commands::kill_process,
            commands::get_services,
            commands::toggle_service,
            commands::get_startup_apps,
            commands::toggle_startup_app,
            commands::add_startup_app,
            commands::edit_startup_app,
            commands::delete_startup_app,
            commands::get_overview,
            commands::list_installed,
            commands::list_largest,
            commands::get_app_icon,
            commands::list_updates,
            mirrors::list_mirrors,
            mirrors::change_mirror,
            commands::remove_app,
            commands::preview_removal,
            commands::cancel_removal,
            commands::cancel_review,
            commands::apply_updates,
            commands::apply_dist_upgrade,
            commands::refresh_repositories,
            commands::preview_updates,
            commands::preview_flatpak_unused,
            commands::cleanup_flatpak_unused,
            commands::list_snapshots,
            commands::rollback_snapshot,
            commands::get_operation_log,
            commands::list_activity,
            commands::clear_activity,
            commands::export_inventory,
        ])
        .setup(|app| {
            build_menu(app.handle())?;
            app.on_menu_event(handle_menu_event);
            Ok(())
        })
        .on_window_event(|window, event| {
            if let WindowEvent::CloseRequested { api, .. } = event {
                let state = window.app_handle().state::<OperationState>();
                if state.is_busy() {
                    api.prevent_close();
                    notify_ui(window.app_handle(), "close-blocked", "");
                }
            }
        })
        .build(tauri::generate_context!())
        .expect("error while building Stacer Plus");

    app.run(|app_handle, event| {
        if let RunEvent::ExitRequested { api, .. } = event {
            if app_handle.state::<OperationState>().is_busy() {
                api.prevent_exit();
                notify_ui(app_handle, "close-blocked", "");
            }
        }
    });
}
