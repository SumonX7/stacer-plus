//! Only a fresh desktop scan can supply paths. The client merely echoes the review.
use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::{ErrorKind, Read};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use super::{desktop_executable, DesktopEntry, IpcError};

pub(super) const MLAI: &str = "/opt/ML AI Code/mlai-code";
const ZED: &str = ".local/zed.app";
const CLI: &str = "bin/zed";
const EDITOR: &str = "libexec/zed-editor";
const DESKTOP: &str = "share/applications/dev.zed.Zed.desktop";
const UNVERIFIED: &str = "The files could not be verified as a private, user-owned installation.";
const UNKNOWN: &str =
    "The Zed bundle contains unrecognized or incomplete files. Its contents will be kept.";
const SHARED: &str = "Another launcher or desktop action may use these files. They will be kept.";

pub(super) fn record_owned(manifest: &str, home: &Path, owned: &mut HashSet<String>) {
    for file in manifest.lines().filter_map(|line| line.strip_prefix("F\t")) {
        if Path::new(file).starts_with(home) || file == MLAI {
            owned.insert(file.to_owned());
        }
    }
}

#[derive(Default)]
pub(super) struct References {
    pub(super) incomplete: bool,
    users: HashMap<PathBuf, HashSet<PathBuf>>,
}

fn commands(content: &str) -> impl Iterator<Item = &str> {
    content.lines().filter_map(|line| {
        let (key, value) = line.split_once('=')?;
        matches!(key.trim(), "Exec" | "TryExec").then_some(value.trim())
    })
}

impl References {
    pub(super) fn record(&mut self, launcher: &Path, content: &str) {
        for value in commands(content) {
            // Include absolute arguments of wrappers as well as direct executables.
            let Some(words) = shlex::split(value) else {
                self.incomplete = true;
                continue;
            };
            for word in words {
                let path = PathBuf::from(word);
                if path.is_absolute() {
                    if let Ok(real) = path.canonicalize() {
                        self.users.entry(real).or_default().insert(launcher.into());
                    }
                } else if path.components().count() != 1 {
                    continue;
                }
                self.users.entry(path).or_default().insert(launcher.into());
            }
        }
    }

    pub(super) fn shared(&self, entry: &DesktopEntry) -> bool {
        let Some(raw) = entry
            .executable
            .as_deref()
            .map(Path::new)
            .filter(|p| p.is_absolute())
        else {
            return false;
        };
        let target = raw.canonicalize().unwrap_or_else(|_| raw.into());
        let other = |paths: &HashSet<PathBuf>| paths.iter().any(|p| p != Path::new(&entry.path));
        if self.incomplete
            || self.users.get(&target).is_some_and(other)
            || target
                .file_name()
                .and_then(|name| self.users.get(Path::new(name)))
                .is_some_and(other)
        {
            return true;
        }
        if let Some(bundle) = target.ancestors().find(|p| p.ends_with(ZED)) {
            return self
                .users
                .iter()
                .any(|(p, users)| p.starts_with(bundle) && other(users));
        }
        false
    }
}

// Compare identities and nanosecond timestamps even when paths and sizes match.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Stamp {
    path: PathBuf,
    dev: u64,
    ino: u64,
    len: u64,
    mode: u32,
    modified: (i64, i64),
    changed: (i64, i64),
}

fn stamp(path: &Path, owned: &HashSet<String>) -> Result<Stamp, &'static str> {
    let name = path.to_str().ok_or(UNVERIFIED)?;
    if name.chars().any(char::is_control) || path.starts_with("/opt") {
        return Err(UNVERIFIED);
    }
    if owned.contains(name) {
        return Err(
            "An RPM owns part of this installation. Manage it through the package manager.",
        );
    }
    let m = path.symlink_metadata().map_err(|_| UNVERIFIED)?;
    if m.uid() != nix::unistd::Uid::effective().as_raw()
        || (!m.is_dir() && m.nlink() != 1)
        || (!m.is_symlink() && m.mode() & 0o022 != 0)
    {
        return Err(UNVERIFIED);
    }
    Ok(Stamp {
        path: path.into(),
        dev: m.dev(),
        ino: m.ino(),
        len: m.len(),
        mode: m.mode(),
        modified: (m.mtime(), m.mtime_nsec()),
        changed: (m.ctime(), m.ctime_nsec()),
    })
}

fn direct_parent(path: &Path, home: &Path) -> Result<(), &'static str> {
    let parent = path.parent().ok_or(UNVERIFIED)?;
    if !home.is_absolute()
        || home.parent().is_none()
        || !parent.starts_with(home)
        || parent.canonicalize().map_err(|_| UNVERIFIED)?.as_os_str() != parent.as_os_str()
    {
        return Err(UNVERIFIED);
    }
    for dir in parent.ancestors().take_while(|dir| dir.starts_with(home)) {
        let m = dir.symlink_metadata().map_err(|_| UNVERIFIED)?;
        if !m.is_dir() || m.uid() != nix::unistd::Uid::effective().as_raw() || m.mode() & 0o022 != 0
        {
            return Err(UNVERIFIED);
        }
    }
    Ok(())
}

fn binary(file: &Stamp, appimage: bool) -> Result<(), &'static str> {
    let mut header = [0; 11];
    if file.mode & libc::S_IFMT != libc::S_IFREG || file.mode & 0o100 == 0 {
        return Err(UNVERIFIED);
    }
    fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(&file.path)
        .and_then(|mut f| f.read_exact(&mut header))
        .map_err(|_| UNVERIFIED)?;
    if !header.starts_with(b"\x7fELF")
        || (appimage && !matches!(&header[8..], b"AI\x01" | b"AI\x02"))
    {
        return Err("The executable does not match the expected application format.");
    }
    Ok(())
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Plan {
    pub(super) app_bytes: u64,
    moves: Vec<(PathBuf, u64)>,
    files: Vec<Stamp>,
}

impl Plan {
    fn paths(&self) -> Vec<PathBuf> {
        self.moves.iter().map(|(path, _)| path.clone()).collect()
    }

    fn changes(&self) -> Vec<String> {
        self.moves
            .iter()
            .map(|(path, bytes)| format!("Move to Trash: {} ({bytes} B)", path.display()))
            .collect()
    }

    fn zed(&mut self, home: &Path, owned: &HashSet<String>) -> Result<(), &'static str> {
        const ICONS: [&str; 2] = [
            "share/icons/hicolor/512x512/apps/zed.png",
            "share/icons/hicolor/512x512/apps/dev.zed.Zed.png",
        ];
        let bundle = home.join(ZED);
        direct_parent(&bundle, home)?;
        let mut required = HashSet::from([CLI, EDITOR, DESKTOP]);
        for item in walkdir::WalkDir::new(&bundle)
            .follow_root_links(false)
            .sort_by_file_name()
        {
            let item = item.map_err(|_| UNKNOWN)?;
            let path = item.path();
            let rel = path.strip_prefix(&bundle).map_err(|_| UNKNOWN)?;
            let file = stamp(path, owned)?;
            if item.file_type().is_dir() {
                if ![CLI, EDITOR, DESKTOP, ICONS[0], ICONS[1]]
                    .iter()
                    .any(|allowed| {
                        Path::new(allowed)
                            .parent()
                            .is_some_and(|dir| dir.starts_with(rel))
                    })
                {
                    return Err(UNKNOWN);
                }
            } else if item.file_type().is_file() {
                let name = rel.to_str().ok_or(UNKNOWN)?;
                match name {
                    CLI | EDITOR => binary(&file, false)?,
                    DESKTOP => {
                        let text = fs::read_to_string(path).map_err(|_| UNKNOWN)?;
                        let target =
                            super::parse_desktop_entry(&text, path.to_str().ok_or(UNKNOWN)?)
                                .and_then(|entry| entry.executable)
                                .ok_or(UNKNOWN)?;
                        if (target != "zed" && Path::new(&target) != bundle.join(CLI))
                            || commands(&text)
                                .any(|value| desktop_executable(value).as_deref() != Some(&target))
                        {
                            return Err(UNKNOWN);
                        }
                    }
                    icon if ICONS.contains(&icon) => {
                        let mut magic = [0; 8];
                        fs::File::open(path)
                            .and_then(|mut f| f.read_exact(&mut magic))
                            .map_err(|_| UNKNOWN)?;
                        if magic != *b"\x89PNG\r\n\x1a\n" {
                            return Err(UNKNOWN);
                        }
                    }
                    _ => return Err(UNKNOWN),
                }
                required.remove(name);
                self.app_bytes = self.app_bytes.checked_add(file.len).ok_or(UNKNOWN)?;
            } else {
                return Err(UNKNOWN);
            }
            self.files.push(file);
        }
        if !required.is_empty() {
            return Err(UNKNOWN);
        }
        self.moves.push((bundle.clone(), self.app_bytes));
        let link = home.join(".local/bin/zed");
        match link.symlink_metadata() {
            Err(e) if e.kind() == ErrorKind::NotFound => (),
            Ok(m) if m.is_symlink() && link.canonicalize().ok() == Some(bundle.join(CLI)) => {
                direct_parent(&link, home)?;
                let file = stamp(&link, owned)?;
                self.moves.push((link, file.len));
                self.files.push(file);
            }
            _ => return Err("The Zed command link does not point to this bundle."),
        }
        Ok(())
    }
}

pub(super) fn inspect(
    entry: &DesktopEntry,
    target: &Path,
    home: &Path,
    mlai: &Path,
    owned: &HashSet<String>,
) -> Result<Plan, &'static str> {
    if target.starts_with("/opt/ZCode") {
        return Err("Stacer Plus leaves /opt/ZCode untouched.");
    }
    if entry.shared_target {
        return Err(SHARED);
    }
    if entry.executable.as_deref() != target.to_str()
        || !target.is_absolute()
        || target
            .components()
            .any(|part| part == std::path::Component::ParentDir)
    {
        return Err(UNVERIFIED);
    }
    let launcher = Path::new(&entry.path);
    if launcher.file_name().is_none_or(|name| {
        launcher.as_os_str()
            != home
                .join(".local/share/applications")
                .join(name)
                .as_os_str()
    }) || launcher.extension().is_none_or(|ext| ext != "desktop")
    {
        return Err("Only launchers in your own applications folder can be removed.");
    }
    direct_parent(launcher, home)?;
    let desktop = stamp(launcher, owned)?;
    if desktop.mode & libc::S_IFMT != libc::S_IFREG {
        return Err(UNVERIFIED);
    }
    let content = fs::read_to_string(launcher).map_err(|_| UNVERIFIED)?;
    let current = super::parse_desktop_entry(&content, &entry.path).ok_or(UNVERIFIED)?;
    if current.executable != entry.executable {
        return Err(UNVERIFIED);
    }
    if commands(&content).any(|value| desktop_executable(value).as_deref() != target.to_str()) {
        return Err(SHARED);
    }
    let mut plan = Plan {
        app_bytes: 0,
        moves: vec![],
        files: vec![],
    };
    if target.as_os_str() == mlai.as_os_str() && launcher.ends_with("mlai-code.desktop") {
        if owned.contains(target.to_str().ok_or(UNVERIFIED)?)
            || !target
                .symlink_metadata()
                .is_err_and(|e| e.kind() == ErrorKind::NotFound)
        {
            return Err("Only the broken ML AI Code launcher can be removed.");
        }
    } else if target.as_os_str() == home.join(ZED).join(CLI).as_os_str()
        && launcher.ends_with("dev.zed.Zed.desktop")
    {
        plan.zed(home, owned)?;
    } else if target.parent() == Some(home.join("Applications").as_path())
        && target
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("appimage"))
    {
        direct_parent(target, home)?;
        if target.canonicalize().map_err(|_| UNVERIFIED)?.as_os_str() != target.as_os_str() {
            return Err(UNVERIFIED);
        }
        let app = stamp(target, owned)?;
        binary(&app, true)?;
        plan.app_bytes = app.len;
        plan.moves.push((target.into(), app.len));
        plan.files.push(app);
    } else {
        return Err("Only verified AppImages, the Zed bundle and the broken ML AI Code launcher can be removed.");
    }
    plan.moves.push((launcher.into(), desktop.len));
    plan.files.push(desktop);
    Ok(plan)
}

fn find(
    id: &str,
    entries: &[DesktopEntry],
    home: &Path,
    mlai: &Path,
    owned: &HashSet<String>,
) -> Result<Plan, &'static str> {
    let requested = id.strip_prefix("local:").ok_or(UNVERIFIED)?;
    let entry = entries
        .iter()
        .find(|e| e.executable.as_deref() == Some(requested))
        .ok_or("The local application is no longer listed. Reload Installed software.")?;
    inspect(entry, Path::new(requested), home, mlai, owned)
}

fn discover(id: &str) -> Result<Plan, IpcError> {
    let home = dirs::home_dir().ok_or_else(|| IpcError::new("unsafe", UNVERIFIED))?;
    let mut owned = HashSet::new();
    let manifest = super::rpm_manifest(Path::new("/usr/bin/rpm"))?;
    record_owned(&manifest, &home, &mut owned);
    find(
        id,
        &super::collect_desktop_entries(),
        &home,
        Path::new(MLAI),
        &owned,
    )
    .map_err(|reason| IpcError::new("unsafe", reason))
}

struct Review {
    operation_id: String,
    id: String,
    created: Instant,
    plan: Plan,
}

static REVIEW: Mutex<Option<Review>> = Mutex::new(None);

pub(crate) fn cancel() {
    if let Ok(mut review) = REVIEW.lock() {
        *review = None;
    }
}

fn expired() -> IpcError {
    IpcError::new(
        "review_required",
        "The local files or review changed. Review the removal again.",
    )
}

fn remember(
    cache: &Mutex<Option<Review>>,
    operation_id: &str,
    id: &str,
    inspect: impl FnOnce() -> Result<Plan, IpcError>,
) -> Result<Vec<String>, IpcError> {
    let mut review = cache.lock().map_err(|_| expired())?;
    *review = None;
    if !crate::util::is_safe_operation_id(operation_id) || !id.starts_with("local:/") {
        return Err(IpcError::new(
            "invalid_target",
            "Choose a local application to review.",
        ));
    }
    let plan = inspect()?;
    let changes = plan.changes();
    *review = Some(Review {
        operation_id: operation_id.into(),
        id: id.into(),
        created: Instant::now(),
        plan,
    });
    Ok(changes)
}

fn confirm(
    cache: &Mutex<Option<Review>>,
    operation_id: &str,
    id: &str,
    reviewed: &[String],
    inspect: impl FnOnce() -> Result<Plan, IpcError>,
    trash: impl FnOnce(&[PathBuf]) -> Result<(), IpcError>,
) -> Result<(), IpcError> {
    let review = cache
        .lock()
        .map_err(|_| expired())?
        .take()
        .ok_or_else(expired)?;
    if review.operation_id != operation_id
        || review.id != id
        || review.plan.changes() != reviewed
        || review.created.elapsed() >= Duration::from_secs(180)
        || inspect()? != review.plan
    {
        return Err(expired());
    }
    trash(&review.plan.paths())
}

pub(crate) fn preview(operation_id: &str, id: &str) -> Result<Vec<String>, IpcError> {
    remember(&REVIEW, operation_id, id, || discover(id))
}

pub(crate) fn remove(
    operation_id: &str,
    id: &str,
    reviewed_changes: &[String],
) -> Result<(), IpcError> {
    confirm(
        &REVIEW,
        operation_id,
        id,
        reviewed_changes,
        || discover(id),
        |paths| {
            // GIO supplies restore metadata and handles name collisions. Never fall back to deletion.
            let output = std::process::Command::new("/usr/bin/gio")
                .args(["trash", "--"])
                .args(paths)
                .output()
                .map_err(|e| {
                    IpcError::new("trash_failed", "Could not start Trash.")
                        .with_detail(e.to_string())
                })?;
            super::invalidate_caches();
            if !output.status.success() {
                return Err(IpcError::new(
                    "trash_failed",
                    "Some files could not be moved. Check Trash and reload Installed software.",
                )
                .with_detail(String::from_utf8_lossy(&output.stderr).trim().to_owned()));
            }
            Ok(())
        },
    )
}

#[cfg(test)]
mod tests;
