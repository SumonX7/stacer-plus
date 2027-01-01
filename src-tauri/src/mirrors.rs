//! Opt-in probes use only these exact HTTPS roots. The openSUSE service owns OSS.
mod config;
mod probe;
mod worker;
pub(crate) use worker::dispatch_worker;
#[cfg(test)]
mod tests;

use std::path::Path;
use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, Instant};

use stacer_plus_shared::mirrors::{MirrorChange, MirrorReport, PackmanSettings};
use stacer_plus_shared::IpcError;

use crate::operations::OperationState;

const PACKMAN: [&str; 3] = [
    "https://ftp.gwdg.de/pub/linux/misc/packman/suse/openSUSE_Slowroll/",
    "https://ftp.fau.de/packman/suse/openSUSE_Slowroll/",
    "https://ftp.halifax.rwth-aachen.de/packman/suse/openSUSE_Slowroll/",
];

// download.opensuse.org redirects sample downloads. Use it only for the index;
// sample direct hosts listed in its Slowroll OSS mirror list without redirects.
const OSS: [&str; 3] = [
    "https://ftp.gwdg.de/pub/opensuse/slowroll/repo/oss/",
    "https://ftp.halifax.rwth-aachen.de/opensuse/slowroll/repo/oss/",
    "https://mirrors.ustc.edu.cn/opensuse/slowroll/repo/oss/",
];

const REVIEW_TTL: Duration = Duration::from_secs(300);

#[derive(Clone, Copy, PartialEq)]
enum Source {
    Oss,
    Packman,
}

struct Review {
    id: u32,
    created: Instant,
    snapshot: config::Snapshot,
    eligible: Vec<String>,
}

#[derive(Default)]
struct Reviews {
    next: u32,
    current: Option<Review>,
}

fn repo_dir() -> &'static Path {
    Path::new("/etc/zypp/repos.d")
}

fn expired() -> IpcError {
    IpcError::new(
        "review_required",
        "The Packman settings or mirror review changed or expired. Check the mirrors again.",
    )
}

fn report_settings(
    snapshot: &Result<config::Snapshot, &'static str>,
) -> Result<PackmanSettings, String> {
    snapshot
        .as_ref()
        .map(|snapshot| snapshot.settings.clone())
        .map_err(|error| (*error).to_owned())
}

impl Reviews {
    fn inspect<F>(&mut self, dir: &Path, now: u64, mut fetch: F) -> MirrorReport
    where
        F: FnMut(&str, bool) -> Result<Vec<u8>, String>,
    {
        self.next = self.next.wrapping_add(1).max(1);
        let snapshot = config::snapshot(dir);
        let settings = report_settings(&snapshot);
        let oss_enabled = config::oss_enabled(dir);
        let oss = if oss_enabled {
            probe::benchmark(Source::Oss, now, &mut fetch)
        } else {
            Vec::new()
        };
        let packman = if snapshot.is_ok() {
            probe::benchmark(Source::Packman, now, fetch)
        } else {
            Vec::new()
        };
        self.current = snapshot.ok().map(|snapshot| Review {
            id: self.next,
            created: Instant::now(),
            snapshot,
            eligible: packman
                .iter()
                .filter(|m| m.result.is_ok())
                .map(|m| m.url.clone())
                .collect(),
        });
        MirrorReport {
            review: self.next,
            oss_enabled,
            settings,
            oss,
            packman,
        }
    }

    fn change<F>(
        &mut self,
        state: &OperationState,
        dir: &Path,
        request: &MirrorChange,
        authorize: F,
    ) -> Result<(), IpcError>
    where
        F: FnOnce(&Review, &MirrorChange) -> Result<(), IpcError>,
    {
        let _guard = state.begin("mirror-change")?;
        let review = self.current.take().ok_or_else(expired)?;
        let snapshot = config::snapshot(dir).map_err(|_| expired())?;
        if review.created.elapsed() >= REVIEW_TTL
            || review.id != request.review
            || review.snapshot != snapshot
            || request.current != snapshot.settings.current
            || !PACKMAN.contains(&request.target.as_str())
            || request.target == snapshot.settings.current
            || !review.eligible.iter().any(|url| url == &request.target)
            || snapshot.settings.previous.as_deref()
                != request.restore.then_some(request.target.as_str())
        {
            return Err(expired());
        }
        authorize(&review, request)
    }
}

static REVIEWS: Mutex<Reviews> = Mutex::new(Reviews {
    next: 0,
    current: None,
});

fn reviews() -> Result<MutexGuard<'static, Reviews>, IpcError> {
    REVIEWS
        .try_lock()
        .map_err(|_| IpcError::new("busy", "Another mirror check or change is in progress."))
}

pub(crate) fn list() -> Result<MirrorReport, IpcError> {
    Ok(reviews()?.inspect(repo_dir(), probe::now(), probe::fetch))
}

#[tauri::command]
pub async fn list_mirrors() -> Result<MirrorReport, IpcError> {
    tauri::async_runtime::spawn_blocking(list)
        .await
        .map_err(|error| {
            IpcError::new("internal", "The mirror review stopped unexpectedly.")
                .with_detail(error.to_string())
        })?
}

pub(crate) fn change(state: &OperationState, request: MirrorChange) -> Result<(), IpcError> {
    reviews()?.change(state, repo_dir(), &request, worker::authorize)
}

#[tauri::command]
pub async fn change_mirror(
    state: tauri::State<'_, OperationState>,
    request: MirrorChange,
) -> Result<(), IpcError> {
    let state = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || change(&state, request))
        .await
        .map_err(|error| {
            IpcError::new("internal", "The mirror change stopped unexpectedly.")
                .with_detail(error.to_string())
        })?
}
