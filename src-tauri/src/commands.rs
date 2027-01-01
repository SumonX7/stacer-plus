use std::path::PathBuf;

use stacer_plus_shared::{
    ActivityEntry, CleanupRequest, ExportResult, InstalledApp, InstalledPayload, IpcError,
    OperationLog, OperationResult, Overview, RefreshRequest, RemoveRequest, SnapshotItem,
    SnapshotRequest, UpdateAction, UpdatePlan, UpdateRequest, UpdatesPayload,
};
use tauri::{AppHandle, Manager, State};
use tauri_plugin_dialog::{DialogExt, MessageDialogButtons, MessageDialogKind};

use crate::activity;
use crate::operations::{self, OperationState};
use crate::packages;
use crate::system;

fn data_dir(app: &AppHandle) -> Result<PathBuf, IpcError> {
    let dir = app.path().app_data_dir().map_err(|error| {
        IpcError::new(
            "app_data_unavailable",
            "Stacer Plus could not find its application data folder.",
        )
        .with_detail(error.to_string())
    })?;
    std::fs::create_dir_all(&dir).map_err(|error| {
        IpcError::new(
            "app_data_unavailable",
            "Stacer Plus could not create its application data folder.",
        )
        .with_detail(error.to_string())
    })?;
    Ok(dir)
}

fn join_error(context: &'static str) -> impl Fn(tauri::Error) -> IpcError {
    move |error| IpcError::new("internal", context).with_detail(error.to_string())
}

#[tauri::command]
pub async fn get_overview() -> Result<Overview, IpcError> {
    tauri::async_runtime::spawn_blocking(system::collect_overview)
        .await
        .map_err(join_error("System details could not be read."))?
}

#[tauri::command]
pub async fn list_installed() -> Result<InstalledPayload, IpcError> {
    tauri::async_runtime::spawn_blocking(packages::collect_installed)
        .await
        .map_err(join_error("Installed software could not be read."))
}

#[tauri::command]
pub async fn list_largest(force: Option<bool>) -> Result<Vec<InstalledApp>, IpcError> {
    if force.unwrap_or(false) {
        packages::invalidate_caches();
    }
    tauri::async_runtime::spawn_blocking(packages::collect_largest_cached)
        .await
        .map_err(join_error("The largest packages could not be read."))
}

#[tauri::command]
pub async fn get_app_icon(id: String) -> Result<Option<String>, IpcError> {
    tauri::async_runtime::spawn_blocking(move || packages::get_app_icon(&id))
        .await
        .map_err(join_error("The application icon could not be read."))
}

#[tauri::command]
pub async fn list_updates() -> Result<UpdatesPayload, IpcError> {
    tauri::async_runtime::spawn_blocking(packages::collect_updates)
        .await
        .map_err(join_error("Updates could not be listed."))
}

#[tauri::command]
pub async fn preview_removal(
    state: State<'_, OperationState>,
    request: RemoveRequest,
) -> Result<Vec<String>, IpcError> {
    let state = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || operations::preview_removal(&state, &request))
        .await
        .map_err(join_error("The removal preview stopped unexpectedly."))?
}

#[tauri::command]
pub fn cancel_removal(state: State<'_, OperationState>, operation_id: String) {
    operations::removal::cancel(&state, &operation_id);
}

#[tauri::command]
pub fn cancel_review(state: State<'_, OperationState>) {
    state.cancel_review();
}

#[tauri::command]
pub async fn remove_app(
    app: AppHandle,
    state: State<'_, OperationState>,
    request: RemoveRequest,
) -> Result<OperationResult, IpcError> {
    let state = state.inner().clone();
    let dir = data_dir(&app)?;
    tauri::async_runtime::spawn_blocking(move || operations::uninstall(&state, &dir, request))
        .await
        .map_err(join_error("The uninstall task stopped unexpectedly."))?
}

#[tauri::command]
pub async fn apply_updates(
    app: AppHandle,
    state: State<'_, OperationState>,
    request: UpdateRequest,
) -> Result<OperationResult, IpcError> {
    let state = state.inner().clone();
    let dir = data_dir(&app)?;
    tauri::async_runtime::spawn_blocking(move || operations::apply_updates(&state, &dir, request))
        .await
        .map_err(join_error("The update task stopped unexpectedly."))?
}

// Keep the dedicated command on the same reviewed path as the Updates dialog.
#[tauri::command]
pub async fn apply_dist_upgrade(
    app: AppHandle,
    state: State<'_, OperationState>,
    request: UpdateRequest,
) -> Result<OperationResult, IpcError> {
    if request.action != UpdateAction::DistUpgrade {
        return Err(IpcError::new(
            "review_required",
            "Review the full distribution upgrade before continuing.",
        ));
    }
    apply_updates(app, state, request).await
}

#[tauri::command]
pub async fn refresh_repositories(
    app: AppHandle,
    state: State<'_, OperationState>,
    request: RefreshRequest,
) -> Result<OperationResult, IpcError> {
    let state = state.inner().clone();
    let dir = data_dir(&app)?;
    tauri::async_runtime::spawn_blocking(move || {
        operations::refresh_repositories(&state, &dir, request)
    })
    .await
    .map_err(join_error("The repository refresh stopped unexpectedly."))?
}

#[tauri::command]
pub async fn preview_updates(
    state: State<'_, OperationState>,
    action: UpdateAction,
) -> Result<UpdatePlan, IpcError> {
    let state = state.inner().clone();
    let token = state.review_token();
    tauri::async_runtime::spawn_blocking(move || {
        operations::updates::preview_updates(&state, action, token)
    })
    .await
    .map_err(join_error("The update preview stopped unexpectedly."))?
}

#[tauri::command]
pub async fn preview_flatpak_unused(
    state: State<'_, OperationState>,
) -> Result<UpdatePlan, IpcError> {
    let state = state.inner().clone();
    let token = state.review_token();
    tauri::async_runtime::spawn_blocking(move || {
        operations::unused::preview_flatpak_unused(&state, token)
    })
    .await
    .map_err(join_error("Could not check unused runtimes."))?
}

#[tauri::command]
pub async fn cleanup_flatpak_unused(
    app: AppHandle,
    state: State<'_, OperationState>,
    request: CleanupRequest,
) -> Result<OperationResult, IpcError> {
    let state = state.inner().clone();
    let dir = data_dir(&app)?;
    tauri::async_runtime::spawn_blocking(move || {
        operations::unused::cleanup_flatpak_unused(&state, &dir, request)
    })
    .await
    .map_err(join_error("The Flatpak cleanup stopped unexpectedly."))?
}

#[tauri::command]
pub async fn list_snapshots() -> Result<Vec<SnapshotItem>, IpcError> {
    tauri::async_runtime::spawn_blocking(crate::stacer::snapshots::SnapshotManager::list)
        .await
        .map_err(join_error("Snapshot listing stopped unexpectedly."))?
}

#[tauri::command]
pub async fn rollback_snapshot(
    app: AppHandle,
    state: State<'_, OperationState>,
    request: SnapshotRequest,
) -> Result<OperationResult, IpcError> {
    let state = state.inner().clone();
    let dir = data_dir(&app)?;
    tauri::async_runtime::spawn_blocking(move || {
        operations::rollback_snapshot(&state, &dir, request)
    })
    .await
    .map_err(join_error("The snapshot rollback stopped unexpectedly."))?
}

#[tauri::command]
pub fn get_operation_log(state: State<'_, OperationState>) -> OperationLog {
    state.snapshot_log()
}

#[tauri::command]
pub async fn list_activity(app: AppHandle) -> Result<Vec<ActivityEntry>, IpcError> {
    let dir = data_dir(&app)?;
    tauri::async_runtime::spawn_blocking(move || activity::load_from(&dir))
        .await
        .map_err(join_error("Activity history could not be read."))?
}

#[tauri::command]
pub async fn clear_activity(app: AppHandle) -> Result<(), IpcError> {
    let dir = data_dir(&app)?;
    tauri::async_runtime::spawn_blocking(move || activity::clear_in(&dir))
        .await
        .map_err(join_error("Activity history could not be cleared."))?
}

#[tauri::command]
pub async fn export_inventory(
    app: AppHandle,
    state: State<'_, OperationState>,
) -> Result<Option<ExportResult>, IpcError> {
    if state.is_busy() {
        return Err(IpcError::new(
            "busy",
            "Wait for the current change to finish before exporting.",
        ));
    }

    let app_for_dialog = app.clone();
    let selected = tauri::async_runtime::spawn_blocking(move || {
        app_for_dialog
            .dialog()
            .file()
            .set_title("Export installed software")
            .add_filter("CSV spreadsheet", &["csv"])
            .set_file_name("stacer-plus-inventory.csv")
            .blocking_save_file()
    })
    .await
    .map_err(join_error("The export dialog stopped unexpectedly."))?;

    let Some(file_path) = selected else {
        return Ok(None);
    };
    let path = file_path.into_path().map_err(|error| {
        IpcError::new(
            "export_failed",
            "The chosen location is not a local file path.",
        )
        .with_detail(error.to_string())
    })?;
    let path = if path.extension().is_none() {
        path.with_extension("csv")
    } else {
        path
    };

    tauri::async_runtime::spawn_blocking(move || -> Result<Option<ExportResult>, IpcError> {
        let (items, csv) = operations::installed_for_export();
        std::fs::write(&path, csv).map_err(|error| {
            IpcError::new(
                "export_failed",
                "Stacer Plus could not write the export file.",
            )
            .with_detail(error.to_string())
        })?;
        Ok(Some(ExportResult {
            path: path.to_string_lossy().to_string(),
            rows: items.len(),
        }))
    })
    .await
    .map_err(join_error("The export task stopped unexpectedly."))?
}

pub type IpcResult<T> = Result<T, IpcError>;

pub fn error(code: &'static str, message: &'static str) -> IpcError {
    IpcError::new(code, message)
}

#[tauri::command]
pub async fn get_system_metrics(
    app: AppHandle,
) -> Result<stacer_plus_shared::SystemMetrics, IpcError> {
    tauri::async_runtime::spawn_blocking(move || {
        let state = app.state::<crate::stacer::system_info::SystemState>();
        crate::stacer::metrics(state.inner())
    })
    .await
    .map_err(join_error("The metrics collector stopped unexpectedly."))?
}

#[tauri::command]
pub async fn scan_cleaner() -> Result<Vec<stacer_plus_shared::CleanCategoryScan>, IpcError> {
    tauri::async_runtime::spawn_blocking(crate::stacer::scan_cleaner)
        .await
        .map_err(join_error("The system scan stopped unexpectedly."))?
}

#[tauri::command(rename_all = "snake_case")]
pub async fn clean_selected(
    state: State<'_, OperationState>,
    paths: Vec<String>,
    category_ids: Vec<String>,
) -> Result<Vec<stacer_plus_shared::CleanResult>, IpcError> {
    let _busy = state.begin("clean-selected")?;
    tauri::async_runtime::spawn_blocking(move || crate::stacer::clean_selected(paths, category_ids))
        .await
        .map_err(join_error("The cleaner stopped unexpectedly."))?
}

// Only called on a blocking worker, before any system change or authorization request.
fn confirm_change(app: &AppHandle, label: &str, message: &str) -> IpcResult<()> {
    let accepted = app
        .dialog()
        .message(message)
        .title("Stacer Plus")
        .kind(MessageDialogKind::Warning)
        .buttons(MessageDialogButtons::OkCancelCustom(
            label.into(),
            "Cancel".into(),
        ))
        .blocking_show();
    if !accepted {
        return Err(error("cancelled", "Cancelled. Nothing was changed."));
    }
    Ok(())
}

#[tauri::command]
pub async fn clean_ram(
    app: AppHandle,
    state: State<'_, OperationState>,
) -> Result<String, IpcError> {
    let _busy = state.begin("clean-ram")?;
    tauri::async_runtime::spawn_blocking(move || {
        confirm_change(&app, "Clean RAM", "Clear system file caches?\n\nLinux will flush pending writes and drop reclaimable caches for all users. Apps stay open but may slow down as files are read again. This may require administrator permission.")?;
        crate::stacer::clean_ram()
    })
        .await
        .map_err(join_error("The RAM clean task stopped unexpectedly."))?
}

#[tauri::command]
pub async fn get_processes() -> Result<Vec<stacer_plus_shared::ProcessItem>, IpcError> {
    tauri::async_runtime::spawn_blocking(crate::stacer::list_processes)
        .await
        .map_err(join_error("Processes could not be read."))?
}

#[tauri::command(rename_all = "snake_case")]
pub async fn kill_process(
    state: State<'_, OperationState>,
    pid: u32,
    force: bool,
) -> Result<(), IpcError> {
    let _busy = state.begin("kill-process")?;
    tauri::async_runtime::spawn_blocking(move || crate::stacer::terminate_process(pid, force))
        .await
        .map_err(join_error("The process signal task stopped unexpectedly."))?
}

#[tauri::command]
pub async fn get_services() -> Result<Vec<stacer_plus_shared::ServiceItem>, IpcError> {
    tauri::async_runtime::spawn_blocking(crate::stacer::list_services)
        .await
        .map_err(join_error("Services could not be read."))?
}

#[tauri::command(rename_all = "snake_case")]
pub async fn toggle_service(
    app: AppHandle,
    state: State<'_, OperationState>,
    unit: String,
    action: String,
) -> Result<String, IpcError> {
    let _busy = state.begin("toggle-service")?;
    tauri::async_runtime::spawn_blocking(move || {
        crate::stacer::toggle_service(unit, action, |label, message| {
            confirm_change(&app, label, message)
        })
    })
    .await
    .map_err(join_error("The service action stopped unexpectedly."))?
}

#[tauri::command]
pub async fn get_startup_apps() -> Result<Vec<stacer_plus_shared::StartupAppItem>, IpcError> {
    tauri::async_runtime::spawn_blocking(crate::stacer::list_startup_apps)
        .await
        .map_err(join_error("Startup apps could not be read."))?
}

#[tauri::command(rename_all = "snake_case")]
pub async fn toggle_startup_app(
    state: State<'_, OperationState>,
    file_path: String,
    enable: bool,
) -> Result<(), IpcError> {
    let _busy = state.begin("toggle-startup")?;
    tauri::async_runtime::spawn_blocking(move || {
        crate::stacer::toggle_startup_app(file_path, enable)
    })
    .await
    .map_err(join_error("The startup app task stopped unexpectedly."))?
}

#[tauri::command(rename_all = "snake_case")]
pub async fn add_startup_app(
    state: State<'_, OperationState>,
    name: String,
    exec: String,
    comment: String,
    delay_seconds: Option<u32>,
) -> Result<(), IpcError> {
    let _busy = state.begin("add-startup")?;
    tauri::async_runtime::spawn_blocking(move || {
        crate::stacer::add_startup_app(name, exec, comment, delay_seconds.unwrap_or(0).min(3600))
    })
    .await
    .map_err(join_error("The startup app task stopped unexpectedly."))?
}

#[tauri::command(rename_all = "snake_case")]
pub async fn edit_startup_app(
    state: State<'_, OperationState>,
    edit: stacer_plus_shared::StartupAppEdit,
) -> Result<(), IpcError> {
    let _busy = state.begin("edit-startup")?;
    tauri::async_runtime::spawn_blocking(move || crate::stacer::edit_startup_app(edit))
        .await
        .map_err(join_error("The startup app task stopped unexpectedly."))?
}

#[tauri::command(rename_all = "snake_case")]
pub async fn delete_startup_app(
    state: State<'_, OperationState>,
    file_path: String,
    restore_default: bool,
) -> Result<(), IpcError> {
    let _busy = state.begin("delete-startup")?;
    tauri::async_runtime::spawn_blocking(move || {
        crate::stacer::delete_startup_app(file_path, restore_default)
    })
    .await
    .map_err(join_error("The startup app task stopped unexpectedly."))?
}
