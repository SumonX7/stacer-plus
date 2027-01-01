//! The installed worker reads a fixed repository file and accepts only a single
//! confirmation byte. The unprivileged side never supplies file contents or paths.
use super::{config, expired, repo_dir, IpcError, MirrorChange, Review, PACKMAN, REVIEW_TTL};
use std::io::{self, BufRead, BufReader, Read, Write};
use std::os::unix::fs::MetadataExt;
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};

const FLAG: &str = "--change-packman-mirror";
const INSTALLED: &str = "/usr/bin/stacer-plus";
static DISPATCHED: AtomicBool = AtomicBool::new(false);

// Called before Tauri starts. Without this hook the app must never launch a
// second copy under polkit, which could otherwise open a privileged window.
pub(crate) fn dispatch_worker() {
    let mut args = std::env::args_os().skip(1);
    if args.next().as_deref() != Some(std::ffi::OsStr::new(FLAG)) {
        DISPATCHED.store(true, Ordering::Relaxed);
        return;
    }
    let mode = args.next();
    let target = args.next();
    let restore = match mode.as_deref().and_then(|s| s.to_str()) {
        Some("restore") => true,
        Some("apply") => false,
        _ => std::process::exit(121),
    };
    let dir = repo_dir();
    if args.next().is_some()
        || !nix::unistd::Uid::effective().is_root()
        || !dir
            .symlink_metadata()
            .is_ok_and(|m| m.is_dir() && m.uid() == 0 && m.mode() & 0o022 == 0)
    {
        std::process::exit(121);
    }
    let target = target
        .as_deref()
        .and_then(|s| s.to_str())
        .unwrap_or_default();
    let result = run(dir, target, restore, &mut io::stdout(), || {
        let mut byte = [0];
        io::stdin().read_exact(&mut byte).is_ok() && byte == *b"Y"
    });
    std::process::exit(match result {
        Ok(()) => 0,
        Err(code) => code,
    });
}

pub(super) fn run(
    dir: &Path,
    target: &str,
    restore: bool,
    out: &mut impl Write,
    confirm: impl FnOnce() -> bool,
) -> Result<(), i32> {
    let snapshot = config::snapshot(dir).map_err(|_| 121)?;
    let settings = &snapshot.settings;
    if !PACKMAN.contains(&target)
        || settings.current == target
        || settings.previous.as_deref() != restore.then_some(target)
    {
        return Err(121);
    }
    serde_json::to_writer(&mut *out, &snapshot).map_err(|_| 121)?;
    out.write_all(b"\n")
        .and_then(|_| out.flush())
        .map_err(|_| 121)?;
    if !confirm() {
        return Err(121);
    }
    config::change(dir, &settings.current, target, restore, &snapshot).map_err(|_| 122)
}

pub(super) fn matches_review(input: impl Read, review: &Review) -> bool {
    let Ok(mut expected) = serde_json::to_vec(&review.snapshot) else {
        return false;
    };
    expected.push(b'\n');
    let mut line = Vec::new();
    BufReader::new(input)
        .take(expected.len() as u64)
        .read_until(b'\n', &mut line)
        .is_ok()
        && line == expected
        && review.created.elapsed() < REVIEW_TTL
}

pub(super) fn authorize(review: &Review, request: &MirrorChange) -> Result<(), IpcError> {
    if !DISPATCHED.load(Ordering::Relaxed)
        || std::env::current_exe().ok().as_deref() != Some(Path::new(INSTALLED))
    {
        return Err(IpcError::new(
            "helper_missing",
            "Open the installed Stacer Plus RPM to change Packman mirrors.",
        ));
    }
    let mode = if request.restore { "restore" } else { "apply" };
    let mut child = Command::new("/usr/bin/pkexec")
        .args([
            "--disable-internal-agent",
            INSTALLED,
            FLAG,
            mode,
            &request.target,
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .map_err(|_| {
            IpcError::new(
                "polkit_missing",
                "Could not start polkit to authorize the Packman change.",
            )
        })?;
    let matches = child
        .stdout
        .take()
        .is_some_and(|input| matches_review(input, review));
    let sent = child
        .stdin
        .take()
        .is_some_and(|mut input| matches && input.write_all(b"Y").is_ok());
    let status = child.wait().map_err(|_| expired())?;
    match status.code() {
        Some(0) if sent => {
            crate::packages::invalidate_caches();
            Ok(())
        }
        Some(126 | 127) => Err(IpcError::new(
            "auth_failed",
            "Administrator approval was cancelled or denied. Packman was left unchanged.",
        )),
        Some(121) => Err(expired()),
        _ => Err(IpcError::new(
            "mirror_change_failed",
            "Could not verify the change. Check Packman.repo and its backup before trying again.",
        )),
    }
}
