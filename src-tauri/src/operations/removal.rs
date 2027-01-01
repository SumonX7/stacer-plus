//! One polkit authorization, bound to one exact RPM and one dialog. No password
//! or general-purpose privileged command is passed through this protocol.
use super::*;

pub(crate) const FLAG: &str = "--review-rpm-removal";
const REVIEW_MS: i32 = 180_000;

fn expired() -> IpcError {
    IpcError::new(
        "review_required",
        "The removal review expired or changed. Check affected packages again.",
    )
}

fn io_error(error: std::io::Error) -> IpcError {
    IpcError::new("review_failed", "Could not complete the removal review.")
        .with_detail(error.to_string())
}

pub(crate) fn cancel(state: &OperationState, operation_id: &str) {
    if let Ok(mut slot) = state.removal.lock() {
        if slot
            .as_ref()
            .is_some_and(|s| s.request.operation_id == operation_id)
        {
            *slot = None;
        }
    }
}

pub(super) fn review(
    state: &OperationState,
    request: &RemoveRequest,
    plan: &OperationPlan,
) -> Result<Vec<String>, IpcError> {
    let previous = state.removal.lock().map_err(|_| expired())?.take();
    let mut session = match previous {
        Some(s) if s.request.operation_id == request.operation_id && s.request.id == request.id => {
            s
        }
        _ => {
            let child = Command::new(&plan.program)
                .args(&plan.args)
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
                .map_err(io_error)?;
            ReviewSession {
                child: Some(child),
                request: request.clone(),
            }
        }
    };
    let child = session.child.as_mut().ok_or_else(expired)?;
    let option = if request.remove_unused_deps {
        b"1"
    } else {
        b"0"
    };
    child
        .stdin
        .as_mut()
        .ok_or_else(expired)?
        .write_all(option)
        .map_err(|_| expired())?;
    let mut line = String::new();
    // The worker waits for another byte before writing anything else.
    let n = BufReader::new(child.stdout.as_mut().ok_or_else(expired)?)
        .read_line(&mut line)
        .map_err(io_error)?;
    if n == 0 {
        let code = child.wait().map_err(io_error)?.code();
        return Err(match code {
            Some(126 | 127) => IpcError::new(
                "auth_failed",
                "Administrator approval was cancelled or denied. Nothing was removed.",
            ),
            _ => expired(),
        });
    }
    let result =
        serde_json::from_str::<Result<Vec<String>, IpcError>>(&line).map_err(|_| expired())?;
    // A solver error permits a retry on this pipe, never a stale confirmation.
    session.request = request.clone();
    session.request.reviewed_changes = result.as_ref().ok().cloned().unwrap_or_default();
    *state.removal.lock().map_err(|_| expired())? = Some(session);
    result
}

pub(super) fn confirm(
    state: &OperationState,
    request: &RemoveRequest,
) -> Result<RunOutcome, IpcError> {
    let mut session = state
        .removal
        .lock()
        .map_err(|_| expired())?
        .take()
        .ok_or_else(expired)?;
    if request.reviewed_changes.is_empty() || &session.request != request {
        return Err(expired());
    }
    let child = session.child.as_mut().ok_or_else(expired)?;
    child
        .stdin
        .take()
        .ok_or_else(expired)?
        .write_all(b"Y")
        .map_err(|_| expired())?;
    let outcome = finish_logged(
        state,
        &request.operation_id,
        session.child.take().ok_or_else(expired)?,
    )?;
    if outcome.exit_code == Some(121) {
        return Err(IpcError::new("review_required", "The plan changed or could not be verified. Nothing was removed. Check affected packages again.")
            .with_detail(state.lines_for(&request.operation_id).join("\n")));
    }
    Ok(outcome)
}

pub(super) fn next_command() -> Option<u8> {
    let mut input = libc::pollfd {
        fd: libc::STDIN_FILENO,
        events: libc::POLLIN,
        revents: 0,
    };
    // SAFETY: input is a single live pollfd; the descriptor is owned by stdin.
    if unsafe { libc::poll(&mut input, 1, REVIEW_MS) } != 1 {
        return None;
    }
    let mut byte = [0u8];
    std::io::stdin().read_exact(&mut byte).ok()?;
    Some(byte[0])
}

pub(crate) fn run() -> i32 {
    if !nix::unistd::Uid::effective().is_root() {
        return 121;
    }
    let args = std::env::args().skip(2).collect::<Vec<_>>();
    let [id] = args.as_slice() else {
        return 121;
    };
    match worker(
        id,
        Path::new("/usr/bin/zypper"),
        next_command,
        &mut std::io::stdout(),
    ) {
        Ok(status) => status.code().unwrap_or(1),
        Err(e) => {
            eprintln!("{}", e.message);
            121
        }
    }
}

// Only the initial argv selects the package. The pipe accepts a dependency
// choice or a single commit of the last reviewed plan. No shell and no paths.
pub(super) fn worker(
    id: &str,
    zypper: &Path,
    mut next: impl FnMut() -> Option<u8>,
    output: &mut impl Write,
) -> Result<std::process::ExitStatus, IpcError> {
    validate_rpm_id(id)?;
    let target = stacer_plus_shared::rpm_target(id).ok_or_else(expired)?;
    let mut reviewed = None;
    loop {
        match next() {
            Some(choice @ (b'0' | b'1')) => {
                let args = stacer_plus_shared::rpm_remove_args(&target, choice == b'1');
                let result = simulate_removal(zypper, &args, id);
                serde_json::to_writer(&mut *output, &result).map_err(|_| expired())?;
                output
                    .write_all(b"\n")
                    .and_then(|_| output.flush())
                    .map_err(io_error)?;
                reviewed = result.ok().map(|changes| (args, changes));
            }
            Some(b'Y') => {
                let (args, changes) = reviewed.ok_or_else(expired)?;
                if simulate_removal(zypper, &args, id)? != changes {
                    return Err(expired());
                }
                return Command::new(zypper)
                    .args(args)
                    .stdin(Stdio::null())
                    .status()
                    .map_err(io_error);
            }
            _ => return Err(expired()),
        }
    }
}
