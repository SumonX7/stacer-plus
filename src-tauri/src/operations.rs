use std::io::{BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use stacer_plus_shared::{
    ActivityEntry, IpcError, OperationLog, OperationResult, PackageSource, RefreshRequest,
    RemoveRequest, SnapshotRequest, UpdateRequest,
};

use crate::activity;
use crate::packages::{self, split_flatpak_target};
use crate::protection::{
    rpm_protection, snap_protection, validate_installation, validate_package_name,
};
use crate::util::{
    find_program, is_safe_operation_id, now_ms, run_program,
};

const STREAM_LOG_LIMIT: usize = 500;

#[derive(Clone)]
pub struct OperationState {
    busy: Arc<AtomicBool>,
    active_log: Arc<Mutex<OperationLog>>,
}

impl OperationState {
    pub fn new() -> Self {
        Self {
            busy: Arc::new(AtomicBool::new(false)),
            active_log: Arc::new(Mutex::new(OperationLog::default())),
        }
    }

    pub fn is_busy(&self) -> bool {
        self.busy.load(Ordering::SeqCst)
    }

    pub fn snapshot_log(&self) -> OperationLog {
        self.active_log
            .lock()
            .map(|log| log.clone())
            .unwrap_or_default()
    }

    fn begin(&self, operation_id: &str) -> Result<BusyGuard, IpcError> {
        if !is_safe_operation_id(operation_id) {
            return Err(IpcError::new(
                "invalid_operation_id",
                "The operation id is not valid.",
            ));
        }
        if self
            .busy
            .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
            .is_err()
        {
            return Err(IpcError::new(
                "busy",
                "Another change is already running. Wait for it to finish.",
            ));
        }
        if let Ok(mut log) = self.active_log.lock() {
            *log = OperationLog {
                operation_id: Some(operation_id.to_string()),
                lines: Vec::new(),
            };
        }
        Ok(BusyGuard {
            state: self.clone(),
        })
    }

    fn push_line(&self, operation_id: &str, line: String) {
        let Ok(mut log) = self.active_log.lock() else {
            return;
        };
        if log.operation_id.as_deref() != Some(operation_id) {
            return;
        }
        log.lines.push(line);
        if log.lines.len() > STREAM_LOG_LIMIT {
            let overflow = log.lines.len() - STREAM_LOG_LIMIT;
            log.lines.drain(0..overflow);
        }
    }

    fn lines_for(&self, operation_id: &str) -> Vec<String> {
        self.active_log
            .lock()
            .map(|log| {
                if log.operation_id.as_deref() == Some(operation_id) {
                    log.lines.clone()
                } else {
                    Vec::new()
                }
            })
            .unwrap_or_default()
    }
}

pub struct BusyGuard {
    state: OperationState,
}

impl std::fmt::Debug for BusyGuard {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("BusyGuard")
    }
}

impl Drop for BusyGuard {
    fn drop(&mut self) {
        self.state.busy.store(false, Ordering::SeqCst);
    }
}

#[derive(Clone, Copy, Debug)]
struct RunOutcome {
    success: bool,
    exit_code: Option<i32>,
}

fn read_stream<R: Read>(reader: R, state: OperationState, operation_id: String) {
    let mut reader = BufReader::new(reader);
    let mut buffer = Vec::new();
    loop {
        buffer.clear();
        match reader.read_until(b'\n', &mut buffer) {
            Ok(0) | Err(_) => break,
            Ok(_) => {}
        }
        let text = String::from_utf8_lossy(&buffer);
        for part in text.split(['\r', '\n']) {
            let cleaned = part.trim_end();
            if cleaned.is_empty() {
                continue;
            }
            let line: String = cleaned.chars().take(2_000).collect();
            state.push_line(&operation_id, line);
        }
    }
}

fn run_logged(
    state: &OperationState,
    operation_id: &str,
    program: &Path,
    args: &[String],
) -> Result<RunOutcome, IpcError> {
    let mut command = Command::new(program);
    command
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if program.file_name().and_then(|name| name.to_str()) != Some("pkexec") {
        command.env("LC_ALL", "C").env("LANG", "C");
    }
    let mut child = command.spawn().map_err(|error| {
        IpcError::new(
            "spawn_failed",
            format!("Stacer Plus could not start {}.", program.display()),
        )
        .with_detail(error.to_string())
    })?;

    let stdout_handle = child.stdout.take().map(|pipe| {
        let state = state.clone();
        let operation_id = operation_id.to_string();
        std::thread::spawn(move || read_stream(pipe, state, operation_id))
    });
    let stderr_handle = child.stderr.take().map(|pipe| {
        let state = state.clone();
        let operation_id = operation_id.to_string();
        std::thread::spawn(move || read_stream(pipe, state, operation_id))
    });

    let status = child.wait().map_err(|error| {
        IpcError::new("wait_failed", "Stacer Plus lost track of the running command.")
            .with_detail(error.to_string())
    })?;
    if let Some(handle) = stdout_handle {
        let _ = handle.join();
    }
    if let Some(handle) = stderr_handle {
        let _ = handle.join();
    }

    Ok(RunOutcome {
        success: status.success(),
        exit_code: status.code(),
    })
}

fn require_tool(name: &str, label: &str) -> Result<PathBuf, IpcError> {
    let path = find_program(name).ok_or_else(|| {
        IpcError::new(
            "tool_missing",
            format!("{label} is not installed, so Stacer Plus cannot run this action."),
        )
    })?;
    Ok(std::fs::canonicalize(&path).unwrap_or(path))
}

fn require_pkexec() -> Result<PathBuf, IpcError> {
    let path = find_program("pkexec").ok_or_else(|| {
        IpcError::new(
            "polkit_missing",
            "Administrator actions need polkit (pkexec). Install polkit and try again.",
        )
    })?;
    Ok(std::fs::canonicalize(&path).unwrap_or(path))
}

fn privileged(
    pkexec: &Path,
    tool: &Path,
    args: &[String],
) -> (PathBuf, Vec<String>) {
    let mut full = Vec::with_capacity(args.len() + 1);
    full.push(tool.to_string_lossy().to_string());
    full.extend(args.iter().cloned());
    (pkexec.to_path_buf(), full)
}

fn outcome_summary(outcome: &RunOutcome, success_text: &str) -> String {
    if outcome.success {
        return success_text.to_string();
    }
    match outcome.exit_code {
        Some(126) => "Authentication was cancelled. Nothing was changed.".to_string(),
        Some(127) => {
            "Administrator permission was denied or pkexec could not start the command."
                .to_string()
        }
        Some(code) => format!("The command failed with exit status {code}. Review the log for details."),
        None => "The command stopped before it finished. Review the log for details.".to_string(),
    }
}

#[derive(Debug)]
struct OperationPlan {
    title: String,
    action: &'static str,
    target: String,
    display_name: String,
    source: PackageSource,
    program: PathBuf,
    args: Vec<String>,
    success_text: String,
}

#[allow(clippy::too_many_arguments)]
fn finalize(
    state: &OperationState,
    app_data_dir: &Path,
    operation_id: &str,
    action: &str,
    target: String,
    display_name: String,
    source: PackageSource,
    title: String,
    success: bool,
    exit_code: Option<i32>,
    summary: String,
    duration_ms: u64,
) -> OperationResult {
    let mut log = state.lines_for(operation_id);
    activity::trim_log(&mut log);
    let entry = ActivityEntry {
        id: operation_id.to_string(),
        timestamp_ms: now_ms(),
        action: action.to_string(),
        target,
        display_name,
        source,
        success,
        exit_code,
        summary: summary.clone(),
        log: log.clone(),
        duration_ms,
    };
    if let Err(error) = activity::save_to(app_data_dir, entry.clone()) {
        log.push(format!("[Stacer Plus] History was not saved: {}", error.message));
    }
    OperationResult {
        operation_id: operation_id.to_string(),
        success,
        exit_code,
        title,
        summary,
        log,
        duration_ms,
        activity: entry,
    }
}

pub fn uninstall(
    state: &OperationState,
    app_data_dir: &Path,
    request: RemoveRequest,
) -> Result<OperationResult, IpcError> {
    let started = Instant::now();
    let _guard = state.begin(&request.operation_id)?;
    let plan = plan_uninstall(&request)?;
    let outcome = run_logged(
        state,
        &request.operation_id,
        &plan.program,
        &plan.args,
    )?;
    let summary = outcome_summary(&outcome, &plan.success_text);
    packages::invalidate_caches();
    Ok(finalize(
        state,
        app_data_dir,
        &request.operation_id,
        plan.action,
        plan.target,
        plan.display_name,
        plan.source,
        plan.title,
        outcome.success,
        outcome.exit_code,
        summary,
        started.elapsed().as_millis() as u64,
    ))
}

fn plan_uninstall(request: &RemoveRequest) -> Result<OperationPlan, IpcError> {
    if let Some(name) = request.id.strip_prefix("rpm:") {
        if !validate_package_name(PackageSource::Rpm, name) {
            return Err(IpcError::new("invalid_target", "That RPM package name is not valid."));
        }
        if let Some(reason) = rpm_protection(name) {
            return Err(IpcError::new("protected", reason));
        }
        let rpm = require_tool("rpm", "RPM")?;
        let zypper = require_tool("zypper", "zypper")?;
        let pkexec = require_pkexec()?;
        let probe = run_program(&rpm, &["-q", name]).map_err(|error| {
            IpcError::new("probe_failed", "Stacer Plus could not check the RPM database.")
                .with_detail(error.to_string())
        })?;
        if !probe.status.success() {
            return Err(IpcError::new(
                "not_installed",
                format!("{name} is not installed as an RPM package."),
            ));
        }
        let mut args = vec![
            "--non-interactive".to_string(),
            "--no-refresh".to_string(),
            "remove".to_string(),
        ];
        if request.remove_unused_deps {
            args.push("--clean-deps".to_string());
        }
        args.push(name.to_string());
        let (program, args) = privileged(&pkexec, &zypper, &args);
        return Ok(OperationPlan {
            title: format!("Uninstall {name}"),
            action: "uninstall",
            target: request.id.clone(),
            display_name: name.to_string(),
            source: PackageSource::Rpm,
            program,
            args,
            success_text: format!("Removed the RPM package {name}."),
        });
    }

    if request.id.starts_with("flatpak:") {
        let Some((scope, app_id)) = split_flatpak_target(&request.id) else {
            return Err(IpcError::new("invalid_target", "That Flatpak app id is not valid."));
        };
        if !validate_installation(scope) || !validate_package_name(PackageSource::Flatpak, app_id) {
            return Err(IpcError::new("invalid_target", "That Flatpak app id is not valid."));
        }
        if scope != "system" && scope != "user" {
            return Err(IpcError::new(
                "unsupported_scope",
                "Stacer Plus can only remove Flatpak apps from the system or user installation.",
            ));
        }
        let flatpak = require_tool("flatpak", "Flatpak")?;
        let installation_arg = format!("--installation={scope}");
        let probe = run_program(
            &flatpak,
            &[
                installation_arg.as_str(),
                "list",
                "--app",
                "--columns",
                "application",
            ],
        )
        .map_err(|error| {
            IpcError::new("probe_failed", "Stacer Plus could not check installed Flatpak apps.")
                .with_detail(error.to_string())
        })?;
        let installed = String::from_utf8_lossy(&probe.stdout)
            .lines()
            .any(|line| line.trim() == app_id);
        if !probe.status.success() || !installed {
            return Err(IpcError::new(
                "not_installed",
                format!("{app_id} is not installed in the {scope} Flatpak installation."),
            ));
        }

        let mut flatpak_args = vec![
            "uninstall".to_string(),
            "--noninteractive".to_string(),
            format!("--{scope}"),
        ];
        if request.delete_data {
            flatpak_args.push("--delete-data".to_string());
        }
        flatpak_args.push(app_id.to_string());

        let (program, args) = if scope == "system" {
            let pkexec = require_pkexec()?;
            privileged(&pkexec, &flatpak, &flatpak_args)
        } else {
            (flatpak, flatpak_args)
        };
        return Ok(OperationPlan {
            title: format!("Uninstall {app_id}"),
            action: "uninstall",
            target: request.id.clone(),
            display_name: app_id.to_string(),
            source: PackageSource::Flatpak,
            program,
            args,
            success_text: format!("Removed the Flatpak app {app_id}."),
        });
    }

    if let Some(name) = request.id.strip_prefix("snap:") {
        if !validate_package_name(PackageSource::Snap, name) {
            return Err(IpcError::new("invalid_target", "That Snap name is not valid."));
        }
        if let Some(reason) = snap_protection(name) {
            return Err(IpcError::new("protected", reason));
        }
        let snap = require_tool("snap", "Snap")?;
        let pkexec = require_pkexec()?;
        let probe = run_program(&snap, &["list", name]).map_err(|error| {
            IpcError::new("probe_failed", "Stacer Plus could not check installed snaps.")
                .with_detail(error.to_string())
        })?;
        if !probe.status.success() {
            return Err(IpcError::new(
                "not_installed",
                format!("{name} is not installed as a snap."),
            ));
        }
        let (program, args) = privileged(&pkexec, &snap, &["remove".to_string(), name.to_string()]);
        return Ok(OperationPlan {
            title: format!("Uninstall {name}"),
            action: "uninstall",
            target: request.id.clone(),
            display_name: name.to_string(),
            source: PackageSource::Snap,
            program,
            args,
            success_text: format!("Removed the snap {name}."),
        });
    }

    Err(IpcError::new(
        "invalid_target",
        "Stacer Plus does not recognise that package id.",
    ))
}

pub fn apply_updates(
    state: &OperationState,
    app_data_dir: &Path,
    request: UpdateRequest,
) -> Result<OperationResult, IpcError> {
    let started = Instant::now();
    let _guard = state.begin(&request.operation_id)?;

    let (action_target, display_name, title, success_text, outcomes) = match request.source {
        PackageSource::Rpm => {
            let zypper = require_tool("zypper", "zypper")?;
            let pkexec = require_pkexec()?;
            let (program, args) = privileged(
                &pkexec,
                &zypper,
                &[
                    "--non-interactive".to_string(),
                    "--auto-agree-with-licenses".to_string(),
                    "update".to_string(),
                ],
            );
            let outcome = run_logged(state, &request.operation_id, &program, &args)?;
            (
                "zypper".to_string(),
                "RPM packages".to_string(),
                "Install RPM updates".to_string(),
                "RPM updates installed.".to_string(),
                vec![outcome],
            )
        }
        PackageSource::Flatpak => {
            let flatpak = require_tool("flatpak", "Flatpak")?;
            let mut outcomes = Vec::new();
            let mut first_failure: Option<RunOutcome> = None;

            let system_pending = flatpak_has_pending_updates(&flatpak, "system")?;
            let user_pending = flatpak_has_pending_updates(&flatpak, "user")?;
            if !system_pending && !user_pending {
                return Err(IpcError::new(
                    "no_updates",
                    "No Flatpak updates are pending right now.",
                ));
            }
            if system_pending {
                let pkexec = require_pkexec()?;
                let (program, args) = privileged(
                    &pkexec,
                    &flatpak,
                    &[
                        "update".to_string(),
                        "--noninteractive".to_string(),
                        "--system".to_string(),
                    ],
                );
                let outcome = run_logged(state, &request.operation_id, &program, &args)?;
                outcomes.push(outcome);
                if !outcome.success {
                    first_failure = Some(outcome);
                }
            }
            if user_pending && first_failure.is_none() {
                let args = [
                    "update".to_string(),
                    "--noninteractive".to_string(),
                    "--user".to_string(),
                ];
                let outcome = run_logged(state, &request.operation_id, &flatpak, &args)?;
                outcomes.push(outcome);
                if !outcome.success {
                    first_failure = Some(outcome);
                }
            }
            (
                "flatpak".to_string(),
                "Flatpak apps".to_string(),
                "Install Flatpak updates".to_string(),
                "Flatpak apps updated.".to_string(),
                first_failure.map_or(outcomes, |failure| vec![failure]),
            )
        }
        PackageSource::Snap => {
            let snap = require_tool("snap", "Snap")?;
            let pkexec = require_pkexec()?;
            let (program, args) = privileged(&pkexec, &snap, &["refresh".to_string()]);
            let outcome = run_logged(state, &request.operation_id, &program, &args)?;
            (
                "snap".to_string(),
                "Snap packages".to_string(),
                "Update Snap packages".to_string(),
                "Snap packages updated.".to_string(),
                vec![outcome],
            )
        }
    };

    let outcome = outcomes.last().copied().unwrap_or(RunOutcome {
        success: false,
        exit_code: None,
    });
    let overall_success = outcome.success && outcomes.iter().all(|item| item.success);
    let summary = if overall_success {
        success_text
    } else {
        outcome_summary(&outcome, &success_text)
    };
    packages::invalidate_caches();

    Ok(finalize(
        state,
        app_data_dir,
        &request.operation_id,
        "update",
        action_target,
        display_name,
        request.source,
        title,
        overall_success,
        outcome.exit_code,
        summary,
        started.elapsed().as_millis() as u64,
    ))
}

fn flatpak_has_pending_updates(flatpak: &Path, scope: &str) -> Result<bool, IpcError> {
    let installation_arg = format!("--installation={scope}");
    let output = run_program(
        flatpak,
        &[
            installation_arg.as_str(),
            "remote-ls",
            "--updates",
            "--app",
            "--columns",
            "application",
        ],
    )
    .map_err(|error| {
        IpcError::new("probe_failed", "Stacer Plus could not check pending Flatpak updates.")
            .with_detail(error.to_string())
    })?;
    if !output.status.success() {
        let text = String::from_utf8_lossy(&output.stderr).to_lowercase();
        if scope == "user"
            && (text.contains("no such installation")
                || text.contains("not found")
                || text.contains("does not exist"))
        {
            return Ok(false);
        }
        return Err(IpcError::new(
            "probe_failed",
            format!("Stacer Plus could not check {scope} Flatpak updates."),
        )
        .with_detail(String::from_utf8_lossy(&output.stderr).trim().to_string()));
    }
    Ok(String::from_utf8_lossy(&output.stdout)
        .lines()
        .any(|line| !line.trim().is_empty()))
}

pub fn refresh_repositories(
    state: &OperationState,
    app_data_dir: &Path,
    request: RefreshRequest,
) -> Result<OperationResult, IpcError> {
    let started = Instant::now();
    let _guard = state.begin(&request.operation_id)?;
    let zypper = require_tool("zypper", "zypper")?;
    let pkexec = require_pkexec()?;
    let (program, args) = privileged(
        &pkexec,
        &zypper,
        &[
            "--non-interactive".to_string(),
            "refresh".to_string(),
        ],
    );
    let outcome = run_logged(state, &request.operation_id, &program, &args)?;
    let summary = outcome_summary(&outcome, "Repository metadata refreshed.");
    packages::invalidate_caches();
    Ok(finalize(
        state,
        app_data_dir,
        &request.operation_id,
        "refresh",
        "zypper".to_string(),
        "Repositories".to_string(),
        PackageSource::Rpm,
        "Refresh repositories".to_string(),
        outcome.success,
        outcome.exit_code,
        summary,
        started.elapsed().as_millis() as u64,
    ))
}

pub fn dist_upgrade(
    state: &OperationState,
    app_data_dir: &Path,
    request: RefreshRequest,
) -> Result<OperationResult, IpcError> {
    let started = Instant::now();
    let _guard = state.begin(&request.operation_id)?;
    let zypper = require_tool("zypper", "zypper")?;
    let pkexec = require_pkexec()?;
    let (program, args) = privileged(
        &pkexec,
        &zypper,
        &[
            "--non-interactive".to_string(),
            "--auto-agree-with-licenses".to_string(),
            "dup".to_string(),
            "--force-resolution".to_string(),
        ],
    );
    let outcome = run_logged(state, &request.operation_id, &program, &args)?;
    let summary = outcome_summary(&outcome, "Tumbleweed distribution upgrade completed.");
    packages::invalidate_caches();
    Ok(finalize(
        state,
        app_data_dir,
        &request.operation_id,
        "dist-upgrade",
        "zypper".to_string(),
        "openSUSE Tumbleweed".to_string(),
        PackageSource::Rpm,
        "Full distribution upgrade".to_string(),
        outcome.success,
        outcome.exit_code,
        summary,
        started.elapsed().as_millis() as u64,
    ))
}

pub fn cleanup_flatpak_unused(
    state: &OperationState,
    app_data_dir: &Path,
    request: RefreshRequest,
) -> Result<OperationResult, IpcError> {
    let started = Instant::now();
    let _guard = state.begin(&request.operation_id)?;
    let flatpak = require_tool("flatpak", "Flatpak")?;
    let mut outcomes = Vec::new();
    for scope in ["system", "user"] {
        if scope == "user" && !flatpak_installation_exists(&flatpak, "user") {
            continue;
        }
        let args = vec![
            "uninstall".to_string(),
            "--unused".to_string(),
            "--noninteractive".to_string(),
            format!("--{scope}"),
        ];
        let outcome = if scope == "system" {
            let pkexec = require_pkexec()?;
            let (program, privileged_args) = privileged(&pkexec, &flatpak, &args);
            run_logged(state, &request.operation_id, &program, &privileged_args)?
        } else {
            run_logged(state, &request.operation_id, &flatpak, &args)?
        };
        outcomes.push(outcome);
    }
    let outcome = outcomes.last().copied().unwrap_or(RunOutcome {
        success: false,
        exit_code: None,
    });
    let overall_success = !outcomes.is_empty() && outcomes.iter().all(|item| item.success);
    let summary = if overall_success {
        "Unused Flatpak runtimes were removed.".to_string()
    } else {
        outcome_summary(&outcome, "Unused Flatpak runtimes were removed.")
    };
    packages::invalidate_caches();
    Ok(finalize(
        state,
        app_data_dir,
        &request.operation_id,
        "cleanup",
        "flatpak".to_string(),
        "Unused Flatpak runtimes".to_string(),
        PackageSource::Flatpak,
        "Clean unused Flatpak runtimes".to_string(),
        overall_success,
        outcome.exit_code,
        summary,
        started.elapsed().as_millis() as u64,
    ))
}

fn flatpak_installation_exists(flatpak: &Path, scope: &str) -> bool {
    let installation_arg = format!("--installation={scope}");
    run_program(
        flatpak,
        &[installation_arg.as_str(), "list", "--columns", "application"],
    )
    .is_ok_and(|output| output.status.success())
}

pub fn rollback_snapshot(
    state: &OperationState,
    app_data_dir: &Path,
    request: SnapshotRequest,
) -> Result<OperationResult, IpcError> {
    let started = Instant::now();
    if request.id == 0 || request.id > 9_999_999 {
        return Err(IpcError::new(
            "invalid_snapshot",
            "Choose a valid snapshot to roll back to.",
        ));
    }
    let _guard = state.begin(&request.operation_id)?;
    let snapper = require_tool("snapper", "Snapper")?;
    let pkexec = require_pkexec()?;
    let (program, args) = privileged(
        &pkexec,
        &snapper,
        &["rollback".to_string(), request.id.to_string()],
    );
    let outcome = run_logged(state, &request.operation_id, &program, &args)?;
    let summary = outcome_summary(
        &outcome,
        "Rollback prepared. Reboot to start from the restored snapshot.",
    );
    Ok(finalize(
        state,
        app_data_dir,
        &request.operation_id,
        "rollback",
        format!("snapper:{}", request.id),
        format!("Snapshot {}", request.id),
        PackageSource::Rpm,
        format!("Roll back to snapshot {}", request.id),
        outcome.success,
        outcome.exit_code,
        summary,
        started.elapsed().as_millis() as u64,
    ))
}

/// Used by the inventory export command and tests without duplicating adapter logic.
pub fn installed_for_export() -> (Vec<stacer_plus_shared::InstalledApp>, String) {
    let payload = packages::collect_installed();
    let csv = packages::inventory_csv(&payload.items);
    (payload.items, csv)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn operation_state_rejects_concurrent_work_and_releases_guard() {
        let state = OperationState::new();
        let guard = state.begin("op-test-0001").unwrap();
        let second = state.begin("op-test-0002").unwrap_err();
        assert_eq!(second.code, "busy");
        drop(guard);
        assert!(!state.is_busy());
        let guard = state.begin("op-test-0003").unwrap();
        drop(guard);
    }

    #[test]
    fn rejects_unsafe_operation_ids() {
        let state = OperationState::new();
        assert_eq!(
            state.begin("bad/id").unwrap_err().code,
            "invalid_operation_id"
        );
        assert!(!state.is_busy());
    }

    #[test]
    fn rejects_protected_rpm_targets_before_touching_package_manager() {
        let request = RemoveRequest {
            operation_id: "op-test-0004".into(),
            id: "rpm:systemd".into(),
            remove_unused_deps: false,
            delete_data: false,
        };
        let error = plan_uninstall(&request).unwrap_err();
        assert_eq!(error.code, "protected");
    }

    #[test]
    fn rejects_malformed_targets() {
        for id in [
            "rpm:--clean-deps",
            "rpm:firefox;rm",
            "flatpak:system:../evil",
            "flatpak:custom:org.example.App",
            "snap:Name",
            "unknown:thing",
        ] {
            let request = RemoveRequest {
                operation_id: "op-test-0005".into(),
                id: id.into(),
                remove_unused_deps: false,
                delete_data: false,
            };
            let error = plan_uninstall(&request).unwrap_err();
            assert!(
                matches!(
                    error.code.as_str(),
                    "invalid_target" | "unsupported_scope" | "tool_missing" | "polkit_missing"
                ),
                "unexpected error for {id}: {error:?}"
            );
        }
    }

    #[test]
    fn protected_snap_target_is_rejected_before_tool_lookup() {
        let request = RemoveRequest {
            operation_id: "op-test-0006".into(),
            id: "snap:core22".into(),
            remove_unused_deps: false,
            delete_data: false,
        };
        assert_eq!(plan_uninstall(&request).unwrap_err().code, "protected");
    }

    #[test]
    fn maps_pkexec_exit_codes_to_plain_summaries() {
        let cancelled = RunOutcome {
            success: false,
            exit_code: Some(126),
        };
        assert!(outcome_summary(&cancelled, "done").contains("cancelled"));
        let denied = RunOutcome {
            success: false,
            exit_code: Some(127),
        };
        assert!(outcome_summary(&denied, "done").contains("denied"));
        let success = RunOutcome {
            success: true,
            exit_code: Some(0),
        };
        assert_eq!(outcome_summary(&success, "done"), "done");
    }
}
