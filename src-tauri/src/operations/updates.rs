//! Review one source at a time. The RPM worker accepts a single confirmation byte.
use super::*;
use stacer_plus_shared::UpdateItem;
use std::collections::{BTreeMap, HashSet};

pub(crate) const FLAG: &str = "--review-rpm-update";

fn changed() -> IpcError {
    IpcError::new(
        "review_required",
        "The plan changed or expired. Review the new plan before continuing.",
    )
}

fn invalid() -> IpcError {
    IpcError::new(
        "preview_failed",
        "The package manager did not return a complete transaction plan.",
    )
}

fn empty() -> IpcError {
    IpcError::new(
        "no_updates",
        "There are no pending changes for this action.",
    )
}

pub(super) fn parse_summary(xml: &str) -> Result<UpdatePlan, IpcError> {
    let doc = roxmltree::Document::parse(xml).map_err(|_| invalid())?;
    let mut summaries = doc
        .descendants()
        .filter(|n| n.has_tag_name("install-summary"));
    let summary = summaries.next().ok_or_else(invalid)?;
    if summaries.next().is_some()
        || doc
            .descendants()
            .any(|n| n.has_tag_name("message") && n.attribute("type") == Some("error"))
    {
        return Err(invalid());
    }
    let flag = |name| match summary.attribute(name) {
        Some("1" | "true") => Ok(true),
        Some("0" | "false") => Ok(false),
        _ => Err(invalid()),
    };
    let mut plan = UpdatePlan {
        affected: summary
            .attribute("packages-to-change")
            .ok_or_else(invalid)?
            .parse()
            .map_err(|_| invalid())?,
        download_bytes: summary
            .attribute("download-size")
            .map(str::parse)
            .transpose()
            .map_err(|_| invalid())?,
        reboot: flag("need-reboot")?,
        restart: flag("need-restart")?,
        ..Default::default()
    };
    // Vendor and architecture changes can also appear in the upgrade list.
    let mut packages = HashSet::new();
    for group in summary.children().filter(|n| n.is_element()) {
        let label = match group.tag_name().name() {
            "to-install" => "Install",
            "to-remove" => "Remove",
            "to-upgrade" => "Upgrade",
            "to-downgrade" => "Downgrade",
            "to-reinstall" => "Reinstall",
            "to-change-vendor" => "Vendor change",
            "to-change-arch" => "Architecture change",
            "to-upgrade-change-arch" => "Upgrade and change architecture",
            "to-downgrade-change-arch" => "Downgrade and change architecture",
            "_unsupported" => "Unsupported",
            _ => return Err(invalid()),
        };
        for node in group.children().filter(|n| n.is_element()) {
            if !node.has_tag_name("solvable") {
                return Err(invalid());
            }
            let field = |key| {
                node.attribute(key)
                    .filter(|s| !s.trim().is_empty() && !s.contains(char::is_control))
                    .ok_or_else(invalid)
            };
            let (name, arch, edition) = (field("name")?, field("arch")?, field("edition")?);
            let kind = field("type").or_else(|_| field("kind"))?;
            let repo = field("repository")?;
            if kind == "package" && label != "Unsupported" {
                packages.insert((name, arch, edition, repo));
            }
            let old = match node.attribute("edition-old") {
                Some(v) => format!("{v}.{} → ", node.attribute("arch-old").unwrap_or(arch)),
                None => String::new(),
            };
            plan.changes.push(format!(
                "{label} · {kind} {name} · {old}{edition}.{arch} · {repo}"
            ));
        }
    }
    if packages.len() != plan.affected {
        return Err(invalid());
    }
    if plan.affected == 0 {
        return Err(empty());
    }
    plan.changes.sort();
    Ok(plan)
}

pub(super) fn zypper_result(status: &RunOutcome, success: &str) -> (bool, String) {
    match status.exit_code {
        Some(102) => (true, format!("{success} A reboot is recommended.")),
        Some(103) => (true, format!("{success} Restart the package manager and check for remaining updates.")),
        Some(106) => (false, "Zypper skipped repositories. Some changes may have completed. Refresh and check again.".into()),
        Some(107) => (false, "A post-install script failed. Check the log before retrying.".into()),
        _ => (status.success, outcome_summary(status,success)),
    }
}

fn rpm_mode(action: UpdateAction) -> Result<&'static str, IpcError> {
    match action {
        UpdateAction::Rpm => Ok("update"),
        UpdateAction::DistUpgrade => Ok("dup"),
        _ => Err(invalid()),
    }
}

pub(super) fn worker(
    action: UpdateAction,
    zypper: &Path,
    reply: impl FnOnce() -> Option<u8>,
    output: &mut impl Write,
) -> Result<std::process::ExitStatus, IpcError> {
    let args = [
        "--xmlout",
        "--non-interactive",
        "--no-refresh",
        rpm_mode(action)?,
        "--details",
    ];
    let simulate = || {
        let result = Command::new(zypper)
            .args(args)
            .arg("--dry-run")
            .env("LC_ALL", "C")
            .stdin(Stdio::null())
            .output()
            .map_err(|e| invalid().with_detail(e.to_string()))?;
        if !result.status.success() {
            let status = RunOutcome {
                success: false,
                exit_code: result.status.code(),
            };
            return Err(IpcError::new(
                "preview_failed",
                zypper_result(&status, "Dry run finished.").1,
            )
            .with_detail(String::from_utf8_lossy(&result.stderr).trim()));
        }
        let mut plan = parse_summary(std::str::from_utf8(&result.stdout).map_err(|_| invalid())?)?;
        plan.commands.push(format!("zypper {}", args.join(" ")));
        Ok(plan)
    };
    let result = simulate();
    serde_json::to_writer(&mut *output, &result).map_err(|_| invalid())?;
    output
        .write_all(b"\n")
        .and_then(|_| output.flush())
        .map_err(|_| changed())?;
    let plan = result?;
    if reply() != Some(b'Y') || simulate()? != plan {
        return Err(changed());
    }
    Command::new(zypper)
        .args(args)
        .env("LC_ALL", "C")
        .stdin(Stdio::null())
        .status()
        .map_err(|e| invalid().with_detail(e.to_string()))
}

pub(crate) fn run_worker() -> i32 {
    if !nix::unistd::Uid::effective().is_root() || std::env::args_os().len() != 3 {
        return 121;
    }
    let action = match std::env::args_os()
        .nth(2)
        .as_deref()
        .and_then(|x| x.to_str())
    {
        Some("update") => UpdateAction::Rpm,
        Some("dup") => UpdateAction::DistUpgrade,
        _ => return 121,
    };
    match worker(
        action,
        Path::new("/usr/bin/zypper"),
        removal::next_command,
        &mut std::io::stdout(),
    ) {
        Ok(status) => status.code().unwrap_or(1),
        Err(error) => {
            eprintln!("{}", error.message);
            121
        }
    }
}

pub(super) fn valid_ref(reference: &str) -> bool {
    let fields: Vec<_> = reference.split('/').collect();
    matches!(&fields[..], [id,arch,branch] if !reference.contains("..")
        && validate_package_name(PackageSource::Flatpak,id)
        && crate::util::is_safe_token(arch,64,false)
        && crate::util::is_safe_token(branch,128,false))
}

pub(super) fn app_plan(
    action: UpdateAction,
    mut items: Vec<UpdateItem>,
) -> Result<(UpdatePlan, Vec<Vec<String>>), IpcError> {
    if items.is_empty() {
        return Err(empty());
    }
    items.sort_by(|a, b| a.id.cmp(&b.id));
    if items.windows(2).any(|pair| pair[0].id == pair[1].id) {
        return Err(invalid());
    }
    let mut plan = UpdatePlan {
        affected: items.len(),
        download_bytes: Some(0),
        ..Default::default()
    };
    let mut groups = BTreeMap::new();
    for item in items {
        if item.source != action.source() {
            return Err(invalid());
        }
        let (scope, target, prefix) = match action {
            UpdateAction::Flatpak => {
                let scope = item
                    .installation
                    .as_deref()
                    .filter(|s| matches!(*s, "system" | "user"))
                    .ok_or_else(invalid)?;
                let target = item
                    .id
                    .strip_prefix(&format!("flatpak:{scope}:"))
                    .filter(|s| valid_ref(s) && s.split('/').next() == Some(&item.name))
                    .ok_or_else(invalid)?;
                (
                    scope,
                    target,
                    vec![
                        "update".into(),
                        "--noninteractive".into(),
                        format!("--{scope}"),
                    ],
                )
            }
            UpdateAction::Snap
                if validate_package_name(PackageSource::Snap, &item.name)
                    && item.id == format!("snap:{}", item.name) =>
            {
                ("system", item.name.as_str(), vec!["refresh".into()])
            }
            _ => return Err(invalid()),
        };
        groups
            .entry(scope.to_owned())
            .or_insert(prefix)
            .push(target.to_owned());
        let version = item
            .available_version
            .as_deref()
            .filter(|v| !v.trim().is_empty())
            .ok_or_else(invalid)?;
        plan.changes.push(format!(
            "Update · {scope} · {target} · {} → {version} · {} · {}",
            item.current_version.as_deref().unwrap_or("unknown"),
            item.repository.as_deref().unwrap_or("unknown"),
            item.summary
        ));
        plan.download_bytes = plan
            .download_bytes
            .zip(item.size_bytes)
            .and_then(|(a, b)| a.checked_add(b));
    }
    let batches: Vec<_> = groups.into_values().collect();
    let tool = if action == UpdateAction::Snap {
        "pkexec snap"
    } else {
        "flatpak"
    };
    plan.commands = batches
        .iter()
        .map(|args| format!("{tool} {}", args.join(" ")))
        .collect();
    Ok((plan, batches))
}

pub(crate) fn preview_updates(
    state: &OperationState,
    action: UpdateAction,
    review_token: u64,
) -> Result<UpdatePlan, IpcError> {
    let _guard = state.begin("preview-updates")?;
    state.update.lock().map_err(|_| changed())?.take();
    let items = packages::checked_updates(action.source())?;
    let mut session = ReviewSession {
        child: None,
        request: (action, UpdatePlan::default()),
    };
    let plan = if action.source() == PackageSource::Rpm {
        if !state.review_is_current(review_token) {
            return Err(changed());
        }
        let exe = Path::new("/usr/bin/stacer-plus");
        if std::env::current_exe().ok().as_deref() != Some(exe) {
            return Err(IpcError::new(
                "helper_missing",
                "Open the system-installed Stacer Plus RPM to authorize updates.",
            ));
        }
        let child = session.child.insert(
            Command::new(require_pkexec()?)
                .arg("--disable-internal-agent")
                .arg(exe)
                .arg(FLAG)
                .arg(rpm_mode(action)?)
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
                .map_err(|e| invalid().with_detail(e.to_string()))?,
        );
        let mut line = String::new();
        if BufReader::new(child.stdout.as_mut().ok_or_else(invalid)?)
            .read_line(&mut line)
            .map_err(|_| invalid())?
            == 0
        {
            let code = child.wait().map_err(|_| invalid())?.code();
            return Err(IpcError::new(
                "preview_failed",
                outcome_summary(
                    &RunOutcome {
                        success: false,
                        exit_code: code,
                    },
                    "",
                ),
            ));
        }
        serde_json::from_str::<Result<UpdatePlan, IpcError>>(&line).map_err(|_| invalid())??
    } else {
        app_plan(action, items)?.0
    };
    let mut slot = state.update.lock().map_err(|_| changed())?;
    if !state.review_is_current(review_token) {
        return Err(changed());
    }
    session.request.1 = plan.clone();
    *slot = Some(session);
    Ok(plan)
}

// Only pass freshly generated argument vectors here. Display strings from IPC
// are compared for equality, never parsed or executed.
pub(super) fn run_batches(
    state: &OperationState,
    id: &str,
    source: PackageSource,
    batches: Vec<Vec<String>>,
) -> Result<RunOutcome, IpcError> {
    let tool = require_tool(source.key(), source.label())?;
    let mut last = None;
    for args in batches {
        let (program, args) = if source == PackageSource::Snap {
            privileged(&require_pkexec()?, &tool, &args)
        } else {
            (tool.clone(), args)
        };
        state.push_line(id, format!("{} {}", program.display(), args.join(" ")));
        let outcome = run_logged(state, id, &program, &args)?;
        packages::invalidate_caches();
        if !outcome.success {
            return Ok(outcome);
        }
        last = Some(outcome);
    }
    last.ok_or_else(empty)
}

pub(crate) fn apply_updates(
    state: &OperationState,
    dir: &Path,
    request: UpdateRequest,
) -> Result<OperationResult, IpcError> {
    let start = Instant::now();
    let id = &request.operation_id;
    let _guard = state.begin(id)?;
    let action = request.action;
    let source = action.source();
    let reviewed = request.reviewed_plan.ok_or_else(changed)?;
    let mut session = state
        .update
        .lock()
        .map_err(|_| changed())?
        .take()
        .ok_or_else(changed)?;
    if session.request.0 != action || session.request.1 != reviewed || reviewed.affected == 0 {
        return Err(changed());
    }
    let items = packages::checked_updates(source)?;
    let outcome = if source == PackageSource::Rpm {
        let mut child = session.child.take().ok_or_else(changed)?;
        if child
            .stdin
            .take()
            .ok_or_else(changed)?
            .write_all(b"Y")
            .is_err()
        {
            let _ = child.wait();
            return Err(changed());
        }
        let outcome = finish_logged(state, id, child)?;
        if outcome.exit_code == Some(121) {
            return Err(changed());
        }
        packages::invalidate_caches();
        outcome
    } else {
        let (fresh, batches) = app_plan(action, items)?;
        if fresh != reviewed {
            return Err(changed());
        }
        run_batches(state, id, source, batches)?
    };
    let (kind, title) = if action == UpdateAction::DistUpgrade {
        ("dist-upgrade", "Distribution upgrade".to_string())
    } else {
        ("update", format!("{} updates", source.label()))
    };
    let done = format!("{title} completed.");
    let (success, mut summary) = if source == PackageSource::Rpm {
        zypper_result(&outcome, &done)
    } else {
        (outcome.success, outcome_summary(&outcome, &done))
    };
    if success && reviewed.reboot && outcome.exit_code != Some(102) {
        summary.push_str(" A reboot is recommended.");
    }
    if success && reviewed.restart && outcome.exit_code != Some(103) {
        summary.push_str(" Restart the package manager and check again.");
    }
    Ok(finalize(
        state,
        dir,
        id,
        kind,
        source.key().into(),
        title.clone(),
        source,
        title,
        success,
        outcome.exit_code,
        summary,
        start.elapsed().as_millis() as u64,
    ))
}
