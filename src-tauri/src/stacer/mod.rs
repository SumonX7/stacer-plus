pub mod cleaner;
pub mod processes;
pub mod services;
pub mod snapshots;
pub mod startup_apps;
pub mod system_info;

use stacer_plus_shared::{
    CleanCategoryScan, CleanResult, ProcessItem, ServiceItem, StartupAppItem, SystemMetrics,
};
use system_info::{clean_ram_caches, SystemState};

use crate::commands::IpcResult;

pub fn metrics(state: &SystemState) -> IpcResult<SystemMetrics> {
    let mut tracker = state.lock().map_err(|_| {
        crate::commands::error(
            "metrics_failed",
            "Stacer Plus's metrics tracker is unavailable.",
        )
    })?;
    tracker.collect_metrics()
}

pub fn scan_cleaner() -> IpcResult<Vec<CleanCategoryScan>> {
    cleaner::SystemCleaner::scan_categories()
        .map_err(|message| crate::commands::error("unsafe_cache_root", message))
}

pub fn clean_selected(
    paths: Vec<String>,
    category_ids: Vec<String>,
) -> IpcResult<Vec<CleanResult>> {
    if paths.len() > stacer_plus_shared::MAX_CLEAN_PATHS || category_ids.len() > 32 {
        return Err(crate::commands::error(
            "too_many_items",
            "Too many items selected for one cleaning operation.",
        ));
    }
    // Validate alongside removal so rejected and stale selections reach the result.
    cleaner::SystemCleaner::clean_items(paths, category_ids)
        .map_err(|message| crate::commands::error("unsafe_cache_root", message))
}

pub fn list_processes() -> IpcResult<Vec<ProcessItem>> {
    let rows = processes::ProcessManager::list_processes();
    if rows.is_empty() {
        return Err(crate::commands::error(
            "processes_failed",
            "No processes could be read.",
        ));
    }
    Ok(rows)
}

pub fn terminate_process(pid: u32, force: bool) -> IpcResult<()> {
    if pid <= 1 || pid > i32::MAX as u32 || pid == std::process::id() {
        return Err(crate::commands::error(
            "invalid_pid",
            "Stacer Plus refuses to signal PID 1, invalid PIDs, the idle task or itself.",
        ));
    }
    processes::ProcessManager::terminate_process(pid, force)
        .map_err(|message| stacer_plus_shared::IpcError::new("process_signal_failed", message))
}

pub fn list_services() -> IpcResult<Vec<ServiceItem>> {
    services::ServiceManager::list_services()
        .map_err(|message| stacer_plus_shared::IpcError::new("services_unavailable", message))
}

fn is_valid_service_unit(unit: &str) -> bool {
    !unit.is_empty()
        && unit.len() <= 160
        && !unit.starts_with('-')
        && !unit.contains("..")
        && unit
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'@' | b':' | b'-'))
}

fn is_valid_service_action(action: &str) -> bool {
    matches!(action, "start" | "stop" | "restart" | "enable" | "disable")
}

fn service_confirmation(unit: &str, action: &str) -> Option<(&'static str, String)> {
    let (label, impact) = match action {
        "stop" => ("Stop", "This stops the service now. You could lose network access or be signed out, and dependent apps may stop working."),
        "restart" => ("Restart", "Restarting interrupts the service. Open connections may drop and dependent apps may lose unsaved work."),
        "disable" => ("Disable", "This removes automatic startup links. The service keeps running now, but network access or login may fail after a restart."),
        _ => return None,
    };
    Some((label, format!("{label} {unit}?\n\n{impact}")))
}

pub fn toggle_service(
    unit: String,
    action: String,
    confirm: impl FnOnce(&str, &str) -> IpcResult<()>,
) -> IpcResult<String> {
    if !is_valid_service_unit(&unit) || !is_valid_service_action(&action) {
        return Err(crate::commands::error(
            "invalid_unit",
            "Invalid service unit name or action.",
        ));
    }
    if let Some((label, message)) = service_confirmation(&unit, &action) {
        confirm(label, &message)?;
    }
    services::ServiceManager::toggle_service(&unit, &action)
        .map_err(|message| stacer_plus_shared::IpcError::new("service_action_failed", message))
}

pub fn list_startup_apps() -> IpcResult<Vec<StartupAppItem>> {
    Ok(startup_apps::StartupAppManager::list_apps())
}

pub fn toggle_startup_app(file_path: String, enable: bool) -> IpcResult<()> {
    startup_apps::StartupAppManager::toggle_app(&file_path, enable)
        .map_err(|message| stacer_plus_shared::IpcError::new("startup_toggle_failed", message))
}

pub fn add_startup_app(
    name: String,
    exec: String,
    comment: String,
    delay_seconds: u32,
) -> IpcResult<()> {
    if name.trim().is_empty() || exec.trim().is_empty() {
        return Err(crate::commands::error(
            "invalid_startup_app",
            "A startup app needs a name and a command.",
        ));
    }
    if name.len() > 200 || exec.len() > 2000 || comment.len() > 500 {
        return Err(crate::commands::error(
            "invalid_startup_app",
            "The startup app entry is too long.",
        ));
    }
    startup_apps::StartupAppManager::add_app(
        name.trim(),
        exec.trim(),
        comment.trim(),
        delay_seconds.min(3600),
    )
    .map_err(|message| stacer_plus_shared::IpcError::new("startup_add_failed", message))
}

pub fn edit_startup_app(edit: stacer_plus_shared::StartupAppEdit) -> IpcResult<()> {
    if edit.name.trim().is_empty() || edit.exec.trim().is_empty() {
        return Err(crate::commands::error(
            "invalid_startup_app",
            "A startup app needs a name and a command.",
        ));
    }
    if edit.name.len() > 200 || edit.exec.len() > 2000 || edit.comment.len() > 500 {
        return Err(crate::commands::error(
            "invalid_startup_app",
            "The startup app entry is too long.",
        ));
    }
    startup_apps::StartupAppManager::edit_app(&edit)
        .map_err(|message| stacer_plus_shared::IpcError::new("startup_edit_failed", message))
}

pub fn delete_startup_app(file_path: String, restore_default: bool) -> IpcResult<()> {
    startup_apps::StartupAppManager::delete_app(&file_path, restore_default)
        .map_err(|message| stacer_plus_shared::IpcError::new("startup_delete_failed", message))
}

pub fn clean_ram() -> IpcResult<String> {
    clean_ram_caches()
        .map_err(|message| stacer_plus_shared::IpcError::new("ram_clean_failed", message))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn invalid_pid_is_rejected() {
        assert!(terminate_process(1, false).is_err());
        assert!(terminate_process(0, true).is_err());
        assert!(terminate_process((i32::MAX as u32) + 1, true).is_err());
        assert!(terminate_process(u32::MAX, true).is_err());
        assert!(terminate_process(std::process::id(), false).is_err());
    }

    #[test]
    fn disruptive_service_actions_require_impact_confirmation() {
        for action in ["stop", "restart", "disable"] {
            let (_, message) = service_confirmation("example.service", action).unwrap();
            assert!(message.contains("example.service"));
            let error = toggle_service("example.service".into(), action.into(), |_, _| {
                Err(crate::commands::error("cancelled", "Cancelled"))
            })
            .unwrap_err();
            assert_eq!(error.code, "cancelled");
        }
        for action in ["start", "enable"] {
            assert!(service_confirmation("example.service", action).is_none());
        }
    }

    #[test]
    fn invalid_service_actions_are_rejected() {
        for (unit, action) in [
            ("", "start"),
            ("foo bar", "start"),
            ("sshd.service", "nuke"),
        ] {
            assert!(
                toggle_service(unit.into(), action.into(), |_, _| panic!("invalid action"))
                    .is_err()
            );
        }
    }

    #[test]
    fn service_unit_option_injection_is_rejected() {
        assert!(!is_valid_service_unit("--root=/tmp/evil"));
        assert!(!is_valid_service_unit("--version"));
        assert!(!is_valid_service_unit("-H"));
        assert!(!is_valid_service_unit("foo.service;rm"));
        assert!(!is_valid_service_unit("../foo.service"));
        assert!(!is_valid_service_unit("foo\nbar.service"));
        assert!(is_valid_service_unit("sshd.service"));
        assert!(is_valid_service_unit("systemd-timesyncd.service"));
        assert!(is_valid_service_unit("getty@tty1.service"));
        assert!(!is_valid_service_action("kill"));
    }
}
