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
    let mut tracker = state
        .lock()
        .map_err(|_| crate::commands::error("metrics_failed", "Stacer Plus's metrics tracker is unavailable."))?;
    Ok(tracker.collect_metrics())
}

pub fn scan_cleaner() -> IpcResult<Vec<CleanCategoryScan>> {
    Ok(cleaner::SystemCleaner::scan_categories())
}

pub fn clean_selected(paths: Vec<String>, category_ids: Vec<String>) -> IpcResult<Vec<CleanResult>> {
    if paths.len() > 2000 || category_ids.len() > 32 {
        return Err(crate::commands::error(
            "too_many_items",
            "Too many items selected for one cleaning operation.",
        ));
    }
    let safe_paths: Vec<String> = paths
        .into_iter()
        .filter(|path| is_safe_clean_path(path))
        .collect();
    Ok(cleaner::SystemCleaner::clean_items(safe_paths, category_ids))
}

pub fn is_safe_clean_path(path: &str) -> bool {
    let candidate = std::path::Path::new(path);
    if path.contains("..") || !candidate.is_absolute() {
        return false;
    }
    let Ok(canonical) = candidate.canonicalize() else {
        return false;
    };
    let mut roots: Vec<std::path::PathBuf> = Vec::new();
    if let Some(cache) = dirs::cache_dir() {
        roots.push(cache);
    }
    if let Some(home) = dirs::home_dir() {
        roots.push(home.join(".local/share/Trash"));
        roots.push(home.join(".cargo/registry/cache"));
        roots.push(home.join(".npm/_cacache"));
    }
    roots.push(std::path::PathBuf::from("/var/crash"));
    roots.iter().any(|root| {
        root.canonicalize()
            .map(|root| canonical.starts_with(&root) && canonical != root)
            .unwrap_or(false)
    })
}

pub fn list_processes() -> IpcResult<Vec<ProcessItem>> {
    Ok(processes::ProcessManager::list_processes())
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
    Ok(services::ServiceManager::list_services())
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

pub fn toggle_service(unit: String, action: String) -> IpcResult<String> {
    if !is_valid_service_unit(&unit) || !is_valid_service_action(&action) {
        return Err(crate::commands::error(
            "invalid_unit",
            "Invalid service unit name or action.",
        ));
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

pub fn delete_startup_app(file_path: String) -> IpcResult<()> {
    startup_apps::StartupAppManager::delete_app(&file_path)
        .map_err(|message| stacer_plus_shared::IpcError::new("startup_delete_failed", message))
}

pub fn clean_ram() -> IpcResult<String> {
    clean_ram_caches().map_err(|message| stacer_plus_shared::IpcError::new("ram_clean_failed", message))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unsafe_clean_paths_are_rejected() {
        assert!(!is_safe_clean_path("/"));
        assert!(!is_safe_clean_path("/etc"));
        assert!(!is_safe_clean_path("/home"));
        assert!(!is_safe_clean_path("relative/path"));
        assert!(!is_safe_clean_path("/tmp/../../etc"));
    }

    #[test]
    fn invalid_pid_is_rejected() {
        assert!(terminate_process(1, false).is_err());
        assert!(terminate_process(0, true).is_err());
        assert!(terminate_process((i32::MAX as u32) + 1, true).is_err());
        assert!(terminate_process(u32::MAX, true).is_err());
        assert!(terminate_process(std::process::id(), false).is_err());
    }

    #[test]
    fn invalid_service_actions_are_rejected() {
        assert!(toggle_service("".to_string(), "start".to_string()).is_err());
        assert!(toggle_service("foo bar".to_string(), "start".to_string()).is_err());
        assert!(toggle_service("sshd.service".to_string(), "nuke".to_string()).is_err());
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
