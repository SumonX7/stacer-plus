use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use stacer_plus_shared::{
    ActivityEntry, IpcError, OperationLog, OperationResult, PackageSource, RefreshRequest,
    RemoveRequest, SnapshotRequest, UpdateAction, UpdatePlan, UpdateRequest,
};

use crate::activity;
use crate::packages::{self, split_flatpak_target};
use crate::protection::{
    rpm_protection, snap_protection, validate_installation, validate_package_name,
};
use crate::util::{find_program, is_safe_operation_id, now_ms, run_program};

const STREAM_LOG_LIMIT: usize = 500;

mod progress;
pub(crate) mod removal;
#[cfg(test)]
mod removal_tests;
pub(crate) mod unused;
#[cfg(test)]
mod update_tests;
pub(crate) mod updates;
pub(crate) use updates::apply_updates;

// A privileged RPM worker is tied to the exact review it returned.
struct ReviewSession<T> {
    child: Option<Child>,
    request: T,
}

impl<T> Drop for ReviewSession<T> {
    fn drop(&mut self) {
        if let Some(mut child) = self.child.take() {
            // EOF is cancellation, including when the window closes mid-review.
            drop(child.stdin.take());
            std::thread::spawn(move || {
                let _ = child.wait();
            });
        }
    }
}

#[derive(Clone)]
pub struct OperationState {
    busy: Arc<AtomicBool>,
    active_log: Arc<Mutex<OperationLog>>,
    removal: Arc<Mutex<Option<ReviewSession<RemoveRequest>>>>,
    update: Arc<Mutex<Option<ReviewSession<(UpdateAction, UpdatePlan)>>>>,
    unused: Arc<Mutex<Option<UpdatePlan>>>,
    review_epoch: Arc<AtomicU64>,
}

impl OperationState {
    pub fn new() -> Self {
        Self {
            busy: Arc::new(AtomicBool::new(false)),
            active_log: Arc::new(Mutex::new(OperationLog::default())),
            removal: Arc::new(Mutex::new(None)),
            update: Arc::new(Mutex::new(None)),
            unused: Arc::new(Mutex::new(None)),
            review_epoch: Arc::new(AtomicU64::new(0)),
        }
    }

    pub fn is_busy(&self) -> bool {
        self.busy.load(Ordering::SeqCst)
    }

    pub(crate) fn cancel_review(&self) {
        self.review_epoch.fetch_add(1, Ordering::SeqCst);
        crate::packages::local::cancel();
        if let Ok(mut review) = self.removal.lock() {
            review.take();
        }
        if let Ok(mut review) = self.update.lock() {
            review.take();
        }
        if let Ok(mut review) = self.unused.lock() {
            review.take();
        }
    }

    pub(crate) fn review_token(&self) -> u64 {
        self.review_epoch.load(Ordering::SeqCst)
    }

    pub(crate) fn review_is_current(&self, token: u64) -> bool {
        self.review_token() == token
    }

    pub fn snapshot_log(&self) -> OperationLog {
        self.active_log
            .lock()
            .map(|log| log.clone())
            .unwrap_or_default()
    }

    pub(crate) fn begin(&self, operation_id: &str) -> Result<BusyGuard, IpcError> {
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
                progress: None,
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
        if let Some(progress) = progress::parse(&line) {
            log.progress = Some(progress);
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
    let mut buffer = Vec::new();
    // Terminal progress often overwrites a line with CR long before the next LF.
    for byte in BufReader::new(reader)
        .bytes()
        .map_while(Result::ok)
        .chain([b'\n'])
    {
        if matches!(byte, b'\r' | b'\n') {
            let text = String::from_utf8_lossy(&buffer);
            let line = text.trim_end();
            if !line.is_empty() {
                state.push_line(&operation_id, line.chars().take(2_000).collect());
            }
            buffer.clear();
        } else if buffer.len() < 8_000 {
            buffer.push(byte);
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
    let child = command.spawn().map_err(|error| {
        IpcError::new(
            "spawn_failed",
            format!("Stacer Plus could not start {}.", program.display()),
        )
        .with_detail(error.to_string())
    })?;

    finish_logged(state, operation_id, child)
}

fn finish_logged(
    state: &OperationState,
    operation_id: &str,
    mut child: std::process::Child,
) -> Result<RunOutcome, IpcError> {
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
        IpcError::new(
            "wait_failed",
            "Stacer Plus lost track of the running command.",
        )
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

fn privileged(pkexec: &Path, tool: &Path, args: &[String]) -> (PathBuf, Vec<String>) {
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
            "Administrator permission was denied or pkexec could not start the command.".to_string()
        }
        Some(code) => {
            format!("The command failed with exit status {code}. Review the log for details.")
        }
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
        log.push(format!(
            "[Stacer Plus] History was not saved: {}",
            error.message
        ));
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
    if request.id.starts_with("local:") {
        packages::local::remove(
            &request.operation_id,
            &request.id,
            &request.reviewed_changes,
        )?;
        let display_name = request
            .id
            .strip_prefix("local:")
            .and_then(|path| Path::new(path).file_name())
            .and_then(|name| name.to_str())
            .unwrap_or("local application")
            .to_string();
        return Ok(finalize(
            state,
            app_data_dir,
            &request.operation_id,
            "uninstall",
            request.id,
            display_name.clone(),
            PackageSource::Local,
            format!("Remove {display_name}"),
            true,
            Some(0),
            "Moved the verified local files to Trash.".to_string(),
            started.elapsed().as_millis() as u64,
        ));
    }
    let plan = plan_uninstall(&request)?;
    let outcome = if plan.source == PackageSource::Rpm {
        removal::confirm(state, &request)?
    } else {
        run_logged(state, &request.operation_id, &plan.program, &plan.args)?
    };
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

pub fn preview_removal(
    state: &OperationState,
    request: &RemoveRequest,
) -> Result<Vec<String>, IpcError> {
    let _guard = state.begin(&request.operation_id)?;
    if request.id.starts_with("local:") {
        return packages::local::preview(&request.operation_id, &request.id);
    }
    if !request.id.starts_with("rpm:") {
        return Err(IpcError::new("invalid_target", "Choose an RPM package."));
    }
    removal::review(state, request, &plan_uninstall(request)?)
}

fn simulate_removal(zypper: &Path, args: &[String], id: &str) -> Result<Vec<String>, IpcError> {
    let mut args = args.to_vec();
    args.insert(0, "--xmlout".into());
    args.insert(args.len() - 1, "--dry-run".into());
    let output = Command::new(zypper)
        .args(args)
        .stdin(Stdio::null())
        .output()
        .map_err(|e| {
            IpcError::new("preview_failed", "Could not start the Zypper dry run.")
                .with_detail(e.to_string())
        })?;
    if !output.status.success() {
        let message = match output.status.code() {
            Some(126 | 127) => "Permission to check the removal plan was cancelled or denied.",
            _ => "Zypper could not resolve this removal. No packages were removed.",
        };
        return Err(IpcError::new("preview_failed", message)
            .with_detail(String::from_utf8_lossy(&output.stderr).trim().to_string()));
    }
    parse_removal_summary(&String::from_utf8_lossy(&output.stdout), id)
}

fn parse_removal_summary(xml: &str, id: &str) -> Result<Vec<String>, IpcError> {
    let invalid = || {
        IpcError::new("preview_failed", "The package manager did not return a complete plan for this exact version. Reload Installed software.")
    };
    let doc = roxmltree::Document::parse(xml).map_err(|_| invalid())?;
    let summary = doc
        .descendants()
        .find(|n| n.has_tag_name("install-summary"))
        .ok_or_else(invalid)?;
    let mut found = false;
    let mut changes = Vec::new();
    for group in summary.children().filter(|n| n.is_element()) {
        let action = group
            .tag_name()
            .name()
            .strip_prefix("to-")
            .ok_or_else(invalid)?;
        for node in group.children().filter(|n| n.is_element()) {
            if !node.has_tag_name("solvable") {
                return Err(invalid());
            }
            let name = node.attribute("name").ok_or_else(invalid)?;
            let arch = node.attribute("arch").ok_or_else(invalid)?;
            let edition = node.attribute("edition").ok_or_else(invalid)?;
            let edition = edition.strip_prefix("0:").unwrap_or(edition);
            if action == "remove" {
                if let Some(reason) = rpm_protection(name) {
                    return Err(IpcError::new(
                        "protected",
                        format!("Removal would also remove {name}. {reason}"),
                    ));
                }
                found |= id == format!("rpm:{name}:{arch}:{edition}");
            }
            changes.push(format!("{action}  {name}.{arch}  {edition}"));
        }
    }
    if !found
        || summary
            .attribute("packages-to-change")
            .is_some_and(|s| s.parse::<usize>().ok() != Some(changes.len()))
    {
        return Err(invalid());
    }
    changes.sort();
    Ok(changes)
}

fn validate_rpm_id(id: &str) -> Result<(&str, &str, &str), IpcError> {
    let key = id
        .strip_prefix("rpm:")
        .ok_or_else(|| IpcError::new("invalid_target", "Choose an RPM package."))?;
    let mut parts = key.splitn(3, ':');
    let name = parts.next().unwrap_or_default();
    if !validate_package_name(PackageSource::Rpm, name) {
        return Err(IpcError::new(
            "invalid_target",
            "That RPM package name is not valid.",
        ));
    }
    if let Some(reason) = rpm_protection(name) {
        return Err(IpcError::new("protected", reason));
    }
    let arch = parts.next().unwrap_or_default();
    let edition = parts.next().unwrap_or_default();
    if !crate::util::is_safe_token(arch, 64, false)
        || edition.is_empty()
        || edition.len() > 256
        || !edition
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b".+~^_:-".contains(&b))
    {
        return Err(IpcError::new(
            "invalid_target",
            "Reload Installed software to select an exact RPM version.",
        ));
    }
    Ok((name, arch, edition))
}

fn plan_uninstall(request: &RemoveRequest) -> Result<OperationPlan, IpcError> {
    if request.id.starts_with("rpm:") {
        let (name, arch, edition) = validate_rpm_id(&request.id)?;
        let rpm = require_tool("rpm", "RPM")?;
        let pkexec = require_pkexec()?;
        let probe = run_program(
            &rpm,
            &[
                "-q",
                "--qf",
                "%{NAME}\t%{ARCH}\t%|EPOCH?{%{EPOCH}:}:{}|%{VERSION}-%{RELEASE}\n",
                name,
            ],
        )
        .map_err(|error| {
            IpcError::new(
                "probe_failed",
                "Stacer Plus could not check the RPM database.",
            )
            .with_detail(error.to_string())
        })?;
        let installed = String::from_utf8_lossy(&probe.stdout).lines().any(|line| {
            let mut fields = line.split('\t');
            fields.next() == Some(name)
                && fields.next() == Some(arch)
                && fields
                    .next()
                    .is_some_and(|v| v.strip_prefix("0:").unwrap_or(v) == edition)
        });
        if !probe.status.success() || !installed {
            return Err(IpcError::new(
                "not_installed",
                format!("{name} is not installed as an RPM package."),
            ));
        }
        let helper = Path::new("/usr/bin/stacer-plus");
        if std::env::current_exe().ok().as_deref() != Some(helper) {
            return Err(IpcError::new(
                "helper_missing",
                "Open the system-installed Stacer Plus RPM to authorize removal.",
            ));
        }
        let (program, mut args) =
            privileged(&pkexec, helper, &[removal::FLAG.into(), request.id.clone()]);
        args.insert(0, "--disable-internal-agent".into());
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
            return Err(IpcError::new(
                "invalid_target",
                "That Flatpak app id is not valid.",
            ));
        };
        if !validate_installation(scope) {
            return Err(IpcError::new(
                "invalid_target",
                "That Flatpak app id is not valid.",
            ));
        }
        if scope != "system" && scope != "user" {
            return Err(IpcError::new(
                "unsupported_scope",
                "Stacer Plus can only remove Flatpak apps from the system or user installation.",
            ));
        }
        let flatpak = require_tool("flatpak", "Flatpak")?;
        let installation_arg = format!("--{scope}");
        let probe = run_program(
            &flatpak,
            &[
                installation_arg.as_str(),
                "list",
                "--app",
                "--columns",
                "ref",
            ],
        )
        .map_err(|error| {
            IpcError::new(
                "probe_failed",
                "Stacer Plus could not check installed Flatpak apps.",
            )
            .with_detail(error.to_string())
        })?;
        let installed = String::from_utf8_lossy(&probe.stdout).lines().any(|line| {
            line.trim().trim_start_matches("app/") == app_id.trim_start_matches("app/")
        });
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
            return Err(IpcError::new(
                "invalid_target",
                "That Snap name is not valid.",
            ));
        }
        if let Some(reason) = snap_protection(name) {
            return Err(IpcError::new("protected", reason));
        }
        let snap = require_tool("snap", "Snap")?;
        let pkexec = require_pkexec()?;
        let probe = run_program(&snap, &["list", name]).map_err(|error| {
            IpcError::new(
                "probe_failed",
                "Stacer Plus could not check installed snaps.",
            )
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
        &["--non-interactive".to_string(), "refresh".to_string()],
    );
    let outcome = run_logged(state, &request.operation_id, &program, &args)?;
    let (success, summary) = updates::zypper_result(&outcome, "Repository metadata refreshed.");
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
        success,
        outcome.exit_code,
        summary,
        started.elapsed().as_millis() as u64,
    ))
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
    // The UI list is only a display cache. Re-list immediately before any
    // privileged command so an old or changed snapshot cannot be authorized.
    let current = crate::stacer::snapshots::SnapshotManager::list()?;
    crate::stacer::snapshots::validate_rollback(&current, request.id)?;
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
    fn removal_needs_exact_target_and_cannot_include_protected_dependencies() {
        let xml = r#"<stream><install-summary packages-to-change="2"><to-remove><solvable name="demo" edition="1-2" arch="x86_64"/><solvable name="extra" edition="3" arch="noarch"/></to-remove></install-summary></stream>"#;
        let id = "rpm:demo:x86_64:1-2";
        assert_eq!(
            parse_removal_summary(xml, id).unwrap(),
            ["remove  demo.x86_64  1-2", "remove  extra.noarch  3"]
        );
        assert!(parse_removal_summary(xml, "rpm:demo:x86_64:2-1").is_err());
        assert_eq!(
            parse_removal_summary(&xml.replace("extra", "gnome-shell"), id)
                .unwrap_err()
                .code,
            "protected"
        );
        assert!(parse_removal_summary("<stream/>", id).is_err());
        assert!(parse_removal_summary(&xml.replace("change=\"2\"", "change=\"3\""), id).is_err());
        assert_eq!(
            stacer_plus_shared::rpm_target(id).unwrap(),
            "demo.x86_64=1-2"
        );
    }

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
            reviewed_changes: Vec::new(),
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
                reviewed_changes: Vec::new(),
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
            reviewed_changes: Vec::new(),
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
