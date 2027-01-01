use std::collections::{HashMap, HashSet};
use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::sync::{Mutex, OnceLock};

use base64::Engine as _;
use stacer_plus_shared::{
    InstallReason, InstalledApp, InstalledPayload, IpcError, PackageSource, SourceStatus,
    UpdateItem, UpdatesPayload,
};

use crate::protection::{rpm_protection, snap_protection, validate_installation};
use crate::util::{find_program, parse_size_to_bytes, run_program};

pub(crate) mod local;

const RPM_FORMAT: &str =
    "%{NAME}\t%|EPOCH?{%{EPOCH}:}:{}|%{VERSION}-%{RELEASE}\t%{ARCH}\t%{LONGSIZE}\t%{INSTALLTIME}\t%{SUMMARY}\t%{GROUP}\t[%{REQUIRENAME} ]\n";
const RPM_FILE_FORMAT: &str = "P\t%{NAME}\n[F\t%{FILENAMES}\n]";
const RPM_SIZE_FORMAT: &str =
    "%{NAME}:%{ARCH}:%|EPOCH?{%{EPOCH}:}:{}|%{VERSION}-%{RELEASE}\t%{LONGSIZE}\n";
const LARGEST_LIMIT: usize = 12;
const MAX_ICON_BYTES: u64 = 512 * 1024;
const LARGEST_CACHE_HEADER: &str = "# v3";
const FLATPAK_LIST_COLUMNS: &str =
    "application,name,description,version,branch,arch,origin,ref,size,runtime";
const FLATPAK_UPDATE_COLUMNS: &str =
    "application,name,version,branch,origin,download-size,arch,commit";

#[derive(Clone, Debug)]
pub(crate) struct RpmRecord {
    name: String,
    version: String,
    arch: Option<String>,
    size_bytes: u64,
    installed_at: Option<i64>,
    summary: String,
    group: Option<String>,
    requires: String,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct DesktopEntry {
    path: String,
    name: String,
    comment: Option<String>,
    category: Option<String>,
    icon: Option<String>,
    aliases: Vec<String>,
    executable: Option<String>,
    shared_target: bool,
}

#[derive(Clone, Debug, Default)]
struct ZypperSolvable {
    repositories: std::collections::BTreeSet<String>,
    reason: Option<InstallReason>,
}

#[derive(Clone, Debug)]
struct IconHint {
    icon: String,
    source: PackageSource,
}

fn icon_hints() -> &'static Mutex<HashMap<String, IconHint>> {
    static HINTS: OnceLock<Mutex<HashMap<String, IconHint>>> = OnceLock::new();
    HINTS.get_or_init(|| Mutex::new(HashMap::new()))
}

// Updates have different editions/refs and can be opened before Installed.
fn update_icons() -> &'static Mutex<HashMap<String, IconHint>> {
    static UPDATES: OnceLock<Mutex<HashMap<String, IconHint>>> = OnceLock::new();
    UPDATES.get_or_init(|| Mutex::new(HashMap::new()))
}

fn icon_data_cache() -> &'static Mutex<HashMap<String, Option<String>>> {
    static DATA: OnceLock<Mutex<HashMap<String, Option<String>>>> = OnceLock::new();
    DATA.get_or_init(|| Mutex::new(HashMap::new()))
}

fn replace_icon_hints(hints: Vec<(String, IconHint)>) {
    if let Ok(mut guard) = icon_hints().lock() {
        guard.clear();
        for (id, hint) in hints {
            guard.insert(id, hint);
        }
    }
    if let Ok(mut guard) = icon_data_cache().lock() {
        guard.clear();
    }
}

fn merge_icon_hints(hints: Vec<(String, IconHint)>) {
    if hints.is_empty() {
        return;
    }
    if let Ok(mut guard) = icon_hints().lock() {
        for (id, hint) in hints {
            guard.entry(id).or_insert(hint);
        }
    }
}

pub fn source_statuses() -> Vec<SourceStatus> {
    vec![
        rpm_source_status(),
        flatpak_source_status(),
        snap_source_status(),
    ]
}

fn rpmdb_stamp() -> u128 {
    for candidate in [
        "/usr/lib/sysimage/rpm/rpmdb.sqlite",
        "/var/lib/rpm/rpmdb.sqlite",
        "/var/lib/rpm/Packages",
        "/usr/lib/sysimage/rpm/Packages",
    ] {
        if let Ok(metadata) = std::fs::metadata(candidate) {
            if let Ok(modified) = metadata.modified() {
                if let Ok(duration) = modified.duration_since(std::time::UNIX_EPOCH) {
                    return duration.as_nanos();
                }
            }
        }
    }
    0
}

static CACHE_GENERATION: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

fn inventory_stamp() -> u128 {
    use std::hash::{Hash, Hasher};
    let mut hash = std::collections::hash_map::DefaultHasher::new();
    rpmdb_stamp().hash(&mut hash);
    let mut paths = vec![
        PathBuf::from("/var/lib/flatpak/.changed"),
        PathBuf::from("/var/lib/snapd/snaps"),
        PathBuf::from("/usr/share/applications"),
    ];
    if let Some(home) = dirs::home_dir() {
        paths.extend([
            home.join("Applications"),
            home.join(".local/zed.app"),
            home.join(".local/zed.app/bin/zed"),
        ]);
    }
    if let Some(data) = dirs::data_dir() {
        paths.extend([data.join("flatpak/.changed"), data.join("applications")]);
    }
    for path in paths {
        path.hash(&mut hash);
        std::fs::metadata(path)
            .and_then(|m| m.modified())
            .ok()
            .hash(&mut hash);
    }
    // In-place local file edits may leave the parent directory's timestamp unchanged.
    (crate::util::now_ms() / 300_000).hash(&mut hash);
    hash.finish() as u128
}

pub fn invalidate_caches() {
    CACHE_GENERATION.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
}

fn rpm_source_status() -> SourceStatus {
    let zypper = find_program("zypper");
    let rpm = find_program("rpm");
    match (zypper, rpm) {
        (Some(zypper), Some(_)) => SourceStatus {
            source: PackageSource::Rpm,
            available: true,
            version: program_version(&zypper, &["--version"]),
            detail: None,
        },
        (None, Some(_)) => SourceStatus {
            source: PackageSource::Rpm,
            available: true,
            version: None,
            detail: Some("Read-only RPM inventory. Install zypper to manage packages.".into()),
        },
        _ => SourceStatus {
            source: PackageSource::Rpm,
            available: false,
            version: None,
            detail: Some("zypper and rpm are required to manage system packages.".into()),
        },
    }
}

fn flatpak_source_status() -> SourceStatus {
    match find_program("flatpak") {
        Some(flatpak) => SourceStatus {
            source: PackageSource::Flatpak,
            available: true,
            version: program_version(&flatpak, &["--version"]),
            detail: None,
        },
        None => SourceStatus {
            source: PackageSource::Flatpak,
            available: false,
            version: None,
            detail: Some("Flatpak is not installed.".into()),
        },
    }
}

fn snap_source_status() -> SourceStatus {
    match find_program("snap") {
        Some(snap) => SourceStatus {
            source: PackageSource::Snap,
            available: true,
            version: program_version(&snap, &["--version"]),
            detail: None,
        },
        None => SourceStatus {
            source: PackageSource::Snap,
            available: false,
            version: None,
            detail: Some("Snap is not installed.".into()),
        },
    }
}

fn program_version(program: &std::path::Path, args: &[&str]) -> Option<String> {
    let output = run_program(program, args).ok()?;
    let text = if output.stdout.is_empty() {
        String::from_utf8_lossy(&output.stderr).to_string()
    } else {
        String::from_utf8_lossy(&output.stdout).to_string()
    };
    text.lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .map(|line| line.chars().take(80).collect())
}

fn first_error_line(output: &std::process::Output) -> String {
    let stderr = String::from_utf8_lossy(&output.stderr);
    let stdout = String::from_utf8_lossy(&output.stdout);
    stderr
        .lines()
        .chain(stdout.lines())
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or("command failed without an error message")
        .chars()
        .take(240)
        .collect()
}

pub fn collect_installed() -> InstalledPayload {
    let sources = source_statuses();
    let mut warnings = Vec::new();
    let mut items = Vec::new();
    let mut icon_hints = Vec::new();

    let desktop = collect_desktop_entries();
    let mut owned = HashSet::new();
    items.extend(collect_rpm(
        &mut warnings,
        &mut icon_hints,
        &desktop,
        &mut owned,
    ));
    items.extend(collect_local(&desktop, &owned, &mut icon_hints));
    for root in ["/opt/ZCode", "/opt/ML AI Code"] {
        items.extend(local_residue(Path::new(root), &desktop));
    }
    items.extend(collect_flatpak(&mut warnings, &mut icon_hints));
    items.extend(collect_snap(&mut warnings, &mut icon_hints));
    replace_icon_hints(icon_hints);

    items.sort_by(|a, b| {
        (b.is_app || b.source == PackageSource::Local)
            .cmp(&(a.is_app || a.source == PackageSource::Local))
            .then_with(|| {
                a.display_name
                    .to_lowercase()
                    .cmp(&b.display_name.to_lowercase())
            })
            .then_with(|| a.name.cmp(&b.name))
    });

    InstalledPayload {
        items,
        sources,
        warnings,
    }
}

fn collect_rpm(
    warnings: &mut Vec<String>,
    hints: &mut Vec<(String, IconHint)>,
    desktop: &[DesktopEntry],
    owned: &mut HashSet<String>,
) -> Vec<InstalledApp> {
    let Some(rpm) = find_program("rpm") else {
        return Vec::new();
    };

    let output = match run_program(&rpm, &["-qa", "--qf", RPM_FORMAT]) {
        Ok(output) => output,
        Err(error) => {
            warnings.push(format!("Could not read RPM packages: {error}"));
            return Vec::new();
        }
    };
    if !output.status.success() {
        warnings.push(format!(
            "Could not read RPM packages: {}",
            first_error_line(&output)
        ));
        return Vec::new();
    }
    let records = parse_rpm_records(&String::from_utf8_lossy(&output.stdout));
    let system_requires: HashSet<String> = records
        .iter()
        .filter(|record| rpm_protection(&record.name).is_some())
        .flat_map(|record| record.requires.split_whitespace().map(str::to_owned))
        .collect();

    let zypper = find_program("zypper");
    let solvables = zypper
        .as_ref()
        .map(|tool| {
            match run_program(
                tool,
                &[
                    "--non-interactive",
                    "--no-refresh",
                    "packages",
                    "--installed-only",
                ],
            ) {
                Ok(out) if out.status.success() => {
                    parse_zypper_packages(&String::from_utf8_lossy(&out.stdout))
                }
                _ => HashMap::new(),
            }
        })
        .unwrap_or_default();
    if solvables.is_empty() && !records.is_empty() {
        warnings.push(
            if zypper.is_some() {
                "Zypper could not report install reasons or repositories."
            } else {
                "RPM inventory is read-only because zypper is unavailable."
            }
            .into(),
        );
    }
    let mut missing = HashSet::new();
    let entries_by_package =
        desktop_entries_by_package(&rpm, desktop, owned, &mut missing, warnings);

    records
        .into_iter()
        .map(|record| {
            let arch = record.arch.as_deref().unwrap_or("(none)");
            let id = format!("rpm:{}:{arch}:{}", record.name, record.version);
            let solvable = solvables.get(&id);
            let best_entry = entries_by_package.get(record.name.as_str());
            if let Some(icon) = best_entry.and_then(|entry| entry.icon.clone()) {
                hints.push((
                    id.clone(),
                    IconHint {
                        icon,
                        source: PackageSource::Rpm,
                    },
                ));
            }
            let display_name = best_entry
                .map(|entry| entry.name.clone())
                .filter(|name| !name.is_empty())
                .unwrap_or_else(|| record.name.clone());
            let summary = best_entry
                .and_then(|entry| entry.comment.clone())
                .filter(|comment| !comment.is_empty())
                .unwrap_or_else(|| record.summary.clone());
            let protection = rpm_protection(&record.name);
            InstalledApp {
                id,
                name: record.name.clone(),
                display_name,
                summary: if summary.is_empty() {
                    "RPM package".into()
                } else {
                    summary
                },
                version: record.version,
                arch: record.arch,
                source: PackageSource::Rpm,
                installation: None,
                repository: solvable.map(|info| {
                    info.repositories
                        .iter()
                        .cloned()
                        .collect::<Vec<_>>()
                        .join(", ")
                }),
                install_reason: solvable.and_then(|info| info.reason),
                aliases: best_entry.map(|e| e.aliases.clone()).unwrap_or_default(),
                launcher_missing: best_entry.is_none() && missing.contains(&record.name),
                size_bytes: record.size_bytes,
                installed_at: record.installed_at,
                is_app: best_entry.is_some(),
                category: if best_entry.is_none()
                    && system_requires.contains(&record.name)
                    && solvable.and_then(|s| s.reason) == Some(InstallReason::Automatic)
                {
                    Some("System dependency".into())
                } else {
                    best_entry
                        .and_then(|entry| entry.category.clone())
                        .or(record.group)
                },
                runtime: None,
                read_only: zypper.is_none(),
                protected: protection.is_some(),
                protected_reason: protection
                    .or_else(|| {
                        zypper
                            .is_none()
                            .then_some("RPM management requires zypper.")
                    })
                    .map(str::to_string),
            }
        })
        .collect()
}

fn best_desktop_entry<'a>(entries: &[&'a DesktopEntry]) -> Option<&'a DesktopEntry> {
    entries.iter().copied().min_by_key(|entry| {
        let priority = if entry.path.starts_with("/usr/share/applications/") {
            0
        } else if entry.path.starts_with("/usr/local/share/applications/") {
            1
        } else {
            2
        };
        (priority, entry.name.to_lowercase())
    })
}

fn rpm_manifest(rpm: &Path) -> Result<String, IpcError> {
    let output = run_program(rpm, &["-qa", "--qf", RPM_FILE_FORMAT])
        .ok()
        .filter(|output| output.status.success() && output.stdout.starts_with(b"P\t"))
        .ok_or_else(|| {
            IpcError::new(
                "ownership_unknown",
                "RPM launcher ownership could not be read.",
            )
        })?;
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

fn desktop_entries_by_package(
    rpm: &Path,
    desktop_entries: &[DesktopEntry],
    owned: &mut HashSet<String>,
    missing: &mut HashSet<String>,
    warnings: &mut Vec<String>,
) -> HashMap<String, DesktopEntry> {
    let desktop_paths: HashSet<&str> = desktop_entries
        .iter()
        .map(|entry| entry.path.as_str())
        .collect();
    // Query the manifest as well as files on disk: a missing launcher can never match rpm -qf.
    let owners = match rpm_manifest(rpm) {
        Ok(manifest) => {
            if let Some(home) = dirs::home_dir() {
                local::record_owned(&manifest, &home, owned);
            }
            parse_desktop_owners(&manifest, &desktop_paths, missing)
        }
        Err(error) => {
            warnings.push(error.message);
            return HashMap::new();
        }
    };
    owned.extend(owners.keys().cloned());

    let mut entries_by_path: HashMap<&str, &DesktopEntry> = HashMap::new();
    for entry in desktop_entries {
        entries_by_path.entry(entry.path.as_str()).or_insert(entry);
    }
    let mut entries_by_package: HashMap<&str, Vec<&DesktopEntry>> = HashMap::new();
    for (path, package) in &owners {
        if let Some(entry) = entries_by_path.get(path.as_str()) {
            entries_by_package
                .entry(package.as_str())
                .or_default()
                .push(entry);
        }
    }

    entries_by_package
        .into_iter()
        .filter_map(|(package, entries)| {
            let mut best = best_desktop_entry(&entries)?.clone();
            best.aliases = entries
                .iter()
                .filter(|e| e.name != best.name)
                .map(|e| e.name.clone())
                .collect();
            best.aliases.sort();
            best.aliases.dedup();
            Some((package.to_string(), best))
        })
        .collect()
}

pub(crate) fn parse_rpm_records(stdout: &str) -> Vec<RpmRecord> {
    stdout
        .lines()
        .filter_map(|line| {
            let mut fields = line.splitn(8, '\t');
            let name = fields.next()?.trim();
            if name.is_empty() || name == "(none)" {
                return None;
            }
            let version = fields.next().unwrap_or("").trim();
            // Zypper omits an explicitly zero RPM epoch, including for local builds.
            let version = version.strip_prefix("0:").unwrap_or(version).to_string();
            let arch = non_empty(fields.next().unwrap_or("").trim());
            let size_bytes = fields
                .next()
                .and_then(|value| value.trim().parse::<u64>().ok())
                .unwrap_or(0);
            let installed_at = fields
                .next()
                .and_then(|value| value.trim().parse::<i64>().ok())
                .filter(|value| *value > 0);
            let summary = fields.next().unwrap_or("").trim().to_string();
            let group = fields
                .next()
                .and_then(non_empty)
                .filter(|s| s != "Unspecified" && s != "(none)");
            let requires = fields.next().unwrap_or_default().to_string();
            Some(RpmRecord {
                group,
                requires,
                name: name.to_string(),
                version,
                arch,
                size_bytes,
                installed_at,
                summary,
            })
        })
        .collect()
}

fn parse_zypper_packages(text: &str) -> HashMap<String, ZypperSolvable> {
    let mut map = HashMap::<String, ZypperSolvable>::new();
    for line in text.lines() {
        let fields: Vec<_> = line.split('|').map(str::trim).collect();
        let [status, repo, name, version, arch] = fields[..] else {
            continue;
        };
        let reason = match status {
            "i+" => InstallReason::Explicit,
            "i" => InstallReason::Automatic,
            _ => continue, // 'v' denotes a different, available edition.
        };
        let version = version.strip_prefix("0:").unwrap_or(version);
        let info = map
            .entry(format!("rpm:{name}:{arch}:{version}"))
            .or_default();
        info.reason = Some(reason);
        info.repositories.insert(
            if repo == "@System" {
                "Local / source unavailable"
            } else {
                repo
            }
            .into(),
        );
    }
    map
}

fn parse_desktop_owners(
    stdout: &str,
    desktop_paths: &HashSet<&str>,
    missing: &mut HashSet<String>,
) -> HashMap<String, String> {
    let mut owners = HashMap::new();
    let mut current: Option<&str> = None;
    for line in stdout.lines() {
        if let Some(package) = line.strip_prefix("P\t") {
            let package = package.trim();
            current = (!package.is_empty()).then_some(package);
            continue;
        }
        let Some(path) = line.strip_prefix("F\t") else {
            continue;
        };
        let path = path.trim();
        let Some(package) = current else {
            continue;
        };
        if !path.ends_with(".desktop") {
            continue;
        }
        if !desktop_paths.contains(path) {
            if path.contains("/share/applications/") && !Path::new(path).exists() {
                missing.insert(package.to_string());
            }
            continue;
        }
        owners
            .entry(path.to_string())
            .or_insert_with(|| package.to_string());
    }
    owners
}

pub(crate) fn collect_desktop_entries() -> Vec<DesktopEntry> {
    let data = std::env::var_os("XDG_DATA_DIRS")
        .filter(|v| !v.is_empty())
        .unwrap_or_else(|| "/usr/local/share:/usr/share".into());
    let dirs = dirs::data_dir()
        .into_iter()
        .chain(std::env::split_paths(&data))
        .filter(|p| p.is_absolute())
        .map(|p| p.join("applications"));
    scan_desktop_dirs(dirs)
}

fn scan_desktop_dirs(dirs: impl IntoIterator<Item = PathBuf>) -> Vec<DesktopEntry> {
    let mut entries = Vec::new();
    let mut seen = HashSet::new();
    let mut references = local::References::default();
    for dir in dirs {
        if dir.ends_with("flatpak/exports/share/applications")
            || dir.ends_with("snapd/desktop/applications")
        {
            continue;
        }
        for file in walkdir::WalkDir::new(&dir).sort_by_file_name() {
            let file = match file {
                Ok(file) => file,
                Err(error) => {
                    if error.depth() != 0
                        || !error
                            .io_error()
                            .is_some_and(|e| e.kind() == std::io::ErrorKind::NotFound)
                    {
                        references.incomplete = true;
                    }
                    continue;
                }
            };
            let path = file.path();
            if path.extension().and_then(|ext| ext.to_str()) != Some("desktop") || !path.is_file() {
                continue;
            }
            let path_string = path.to_string_lossy().to_string();
            let id = path
                .strip_prefix(&dir)
                .unwrap_or(path)
                .to_string_lossy()
                .replace('/', "-");
            // Count references even in hidden entries and masked system launchers.
            let visible = seen.insert(id);
            let Ok(content) = std::fs::read_to_string(path) else {
                references.incomplete = true;
                continue;
            };
            references.record(path, &content);
            if !visible {
                continue;
            }
            if let Some(mut entry) = parse_desktop_entry(&content, &path_string) {
                if let Some(category) = entry.category.take() {
                    entry.category = Some(category_label(&category));
                }
                entries.push(entry);
            }
        }
    }
    for entry in &mut entries {
        entry.shared_target = references.shared(entry);
    }
    entries.sort_by(|a, b| a.path.cmp(&b.path));
    entries
}

pub(crate) fn parse_desktop_entry(content: &str, path: &str) -> Option<DesktopEntry> {
    let mut in_desktop_entry = false;
    let mut saw_section = false;
    let mut name: Option<String> = None;
    let mut comment: Option<String> = None;
    let mut icon: Option<String> = None;
    let mut categories: Option<String> = None;
    let mut entry_type: Option<String> = None;
    let mut hidden = false;
    let mut executable = None;
    let desktops = std::env::var("XDG_CURRENT_DESKTOP").unwrap_or_default();
    let matches_desktop = |list: &str| {
        desktops
            .split(':')
            .any(|d| !d.is_empty() && list.split(';').any(|x| x == d))
    };

    for raw_line in content.lines() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if line.starts_with('[') && line.ends_with(']') {
            if saw_section && in_desktop_entry {
                break;
            }
            saw_section = true;
            in_desktop_entry = line == "[Desktop Entry]";
            continue;
        }
        if !in_desktop_entry {
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let key = key.trim();
        if key.contains('[') {
            continue;
        }
        let value = value.trim();
        match key {
            "Name" => name = non_empty(value),
            "Comment" => comment = non_empty(value),
            "Icon" => icon = non_empty(value),
            "Categories" => categories = non_empty(value),
            "Type" => entry_type = non_empty(value),
            "OnlyShowIn" if !desktops.is_empty() && !matches_desktop(value) => hidden = true,
            "NotShowIn" if matches_desktop(value) => hidden = true,
            "TryExec" if !value.is_empty() && find_program(value).is_none() => hidden = true,
            "Exec" => executable = desktop_executable(value),
            "X-Flatpak" | "X-SnapInstanceName" => hidden = true,
            "NoDisplay" | "Hidden" if value.eq_ignore_ascii_case("true") => hidden = true,
            _ => {}
        }
    }

    if hidden {
        return None;
    }
    if entry_type
        .as_deref()
        .is_some_and(|kind| kind != "Application")
    {
        return None;
    }
    let name = name?;
    let category = categories.and_then(|raw| {
        raw.split(';')
            .map(str::trim)
            .find(|part| !part.is_empty())
            .map(str::to_string)
    });

    Some(DesktopEntry {
        path: path.to_string(),
        name,
        comment,
        category,
        icon,
        aliases: Vec::new(),
        executable,
        shared_target: false,
    })
}

// Parse only plain environment assignments. Never evaluate shell syntax or run Exec.
fn desktop_executable(value: &str) -> Option<String> {
    let mut args = shlex::split(value)?.into_iter();
    let program = args.next()?;
    if !matches!(program.as_str(), "env" | "/usr/bin/env" | "/bin/env") {
        return Some(program);
    }
    while let Some(arg) = args.next() {
        if arg == "--" {
            return args.next();
        }
        if arg.starts_with('-') {
            return None;
        }
        let Some((key, _)) = arg.split_once('=') else {
            return Some(arg);
        };
        if key.is_empty()
            || key.starts_with(|c: char| c.is_ascii_digit())
            || !key.bytes().all(|b| b == b'_' || b.is_ascii_alphanumeric())
        {
            return None;
        }
    }
    None
}

// A missing direct target is a launcher record, not an installed application.
fn local_residue(root: &Path, desktop: &[DesktopEntry]) -> Option<InstalledApp> {
    if !root.symlink_metadata().ok()?.is_dir()
        || desktop.iter().any(|entry| {
            entry
                .executable
                .as_deref()
                .is_some_and(|p| Path::new(p).starts_with(root))
        })
    {
        return None;
    }
    for (index, entry) in walkdir::WalkDir::new(root)
        .follow_links(false)
        .into_iter()
        .enumerate()
    {
        if index > 512 || !entry.ok()?.file_type().is_dir() {
            return None;
        }
    }
    let name = root.to_str()?.to_string();
    Some(InstalledApp {
        id: format!("local-residue:{name}"),
        name,
        display_name: root.file_name()?.to_str()?.to_string(),
        summary: "Leftover directories only · No application files found".into(),
        version: String::new(),
        arch: None,
        source: PackageSource::Local,
        installation: None,
        repository: None,
        size_bytes: 0,
        installed_at: None,
        is_app: false,
        install_reason: None,
        aliases: vec![],
        launcher_missing: false,
        category: None,
        runtime: None,
        read_only: true,
        protected: false,
        protected_reason: Some(
            "No launcher or executable found. Stacer Plus leaves directories in /opt untouched."
                .into(),
        ),
    })
}

fn collect_local(
    desktop: &[DesktopEntry],
    owned: &HashSet<String>,
    hints: &mut Vec<(String, IconHint)>,
) -> Vec<InstalledApp> {
    let home = dirs::home_dir().unwrap_or_default();
    let mut items = collect_local_in(desktop, owned, hints, &home, Path::new(local::MLAI));
    // An unavailable RPM database must never make a local file removable.
    if owned.is_empty() {
        for item in items.iter_mut().filter(|item| !item.read_only) {
            item.read_only = true;
            item.protected_reason = Some("RPM ownership could not be verified.".into());
        }
    }
    items
}

fn collect_local_in(
    desktop: &[DesktopEntry],
    owned: &HashSet<String>,
    hints: &mut Vec<(String, IconHint)>,
    home: &Path,
    mlai: &Path,
) -> Vec<InstalledApp> {
    use std::io::Read;
    let local = |path: &Path| {
        (home.is_absolute() && path.starts_with(home))
            || path.starts_with("/opt")
            || path.starts_with("/usr/local")
    };
    let mut seen = HashSet::new();
    desktop
        .iter()
        .filter_map(|entry| {
            if owned.contains(&entry.path) {
                return None;
            }
            let raw = Path::new(entry.executable.as_ref()?);
            if !raw.is_absolute()
                || raw
                    .components()
                    .any(|c| c == std::path::Component::ParentDir)
            {
                return None;
            }
            let (path, size) = match raw.canonicalize() {
                Ok(path) if local(&path) && crate::util::is_executable(&path) => {
                    let mut magic = [0; 4];
                    let mut file = std::fs::File::open(&path).ok()?;
                    file.read_exact(&mut magic).ok()?;
                    if magic != *b"\x7fELF" {
                        return None;
                    }
                    (path, Some(file.metadata().ok()?.len()))
                }
                Err(e)
                    if e.kind() == std::io::ErrorKind::NotFound
                        && local(raw)
                        && !matches!(
                            raw.extension().and_then(|ext| ext.to_str()),
                            Some("sh" | "bash" | "py" | "js" | "pl" | "rb")
                        ) =>
                {
                    (raw.to_owned(), None)
                }
                _ => return None,
            };
            if !seen.insert(path.clone()) {
                return None;
            }
            let name = path.to_str()?.to_owned();
            let id = format!("local:{name}");
            let plan = local::inspect(entry, &path, home, mlai, owned);
            let size_bytes = plan
                .as_ref()
                .map_or_else(|_| size.unwrap_or_default(), |p| p.app_bytes);
            if let Some(icon) = &entry.icon {
                hints.push((
                    id.clone(),
                    IconHint {
                        icon: icon.clone(),
                        source: PackageSource::Local,
                    },
                ));
            }
            Some(InstalledApp {
                id,
                name,
                display_name: entry.name.clone(),
                summary: if size.is_none() {
                    "Launcher only · Executable missing".into()
                } else {
                    entry
                        .comment
                        .clone()
                        .unwrap_or_else(|| "Local executable".into())
                },
                version: String::new(),
                arch: None,
                source: PackageSource::Local,
                installation: None,
                repository: None,
                size_bytes,
                installed_at: None,
                is_app: size.is_some(),
                install_reason: None,
                aliases: vec![],
                launcher_missing: size.is_none(),
                category: entry.category.clone(),
                runtime: None,
                read_only: plan.is_err(),
                protected: path.starts_with("/opt/ZCode"),
                protected_reason: plan.err().map(str::to_owned),
            })
        })
        .collect()
}

fn category_label(raw: &str) -> String {
    match raw {
        "AudioVideo" => "Media",
        "Audio" => "Audio",
        "Video" => "Video",
        "Development" => "Development",
        "Education" => "Education",
        "Game" => "Games",
        "Graphics" => "Graphics",
        "Network" => "Internet",
        "Office" => "Office",
        "Science" => "Science",
        "Settings" => "Settings",
        "System" => "System",
        "Utility" => "Utilities",
        other => other,
    }
    .to_string()
}

fn collect_flatpak(
    warnings: &mut Vec<String>,
    hints: &mut Vec<(String, IconHint)>,
) -> Vec<InstalledApp> {
    let Some(flatpak) = find_program("flatpak") else {
        return Vec::new();
    };
    let mut apps = Vec::new();
    for scope in ["system", "user"] {
        let installation_arg = format!("--{scope}");
        for kind in ["--app", "--runtime"] {
            let args = [
                installation_arg.as_str(),
                "list",
                "--all",
                kind,
                "--columns",
                FLATPAK_LIST_COLUMNS,
            ];
            let output = match run_program(&flatpak, &args) {
                Ok(output) => output,
                Err(error) => {
                    warnings.push(format!("Could not read {scope} Flatpak apps: {error}"));
                    continue;
                }
            };
            if !output.status.success() {
                warnings.push(format!(
                    "Could not read {scope} Flatpak {kind}: {}",
                    first_error_line(&output)
                ));
                continue;
            }
            let stdout = String::from_utf8_lossy(&output.stdout);
            let rows = parse_flatpak_apps(&stdout, scope, kind == "--app");
            if rows.len()
                != stdout
                    .lines()
                    .filter(|line| !line.trim().is_empty())
                    .count()
            {
                warnings.push(format!("Some {scope} Flatpak entries could not be read."));
            }
            for app in rows {
                hints.push((
                    app.id.clone(),
                    IconHint {
                        icon: app.name.clone(),
                        source: PackageSource::Flatpak,
                    },
                ));
                apps.push(app);
            }
        }
    }
    apps
}

pub fn parse_flatpak_apps(stdout: &str, installation: &str, is_app: bool) -> Vec<InstalledApp> {
    stdout
        .lines()
        .filter_map(|line| {
            if line.trim().is_empty() {
                return None;
            }
            let fields: Vec<&str> = line.split('\t').collect();
            if fields.len() < 9 || fields[0].trim().is_empty() {
                return None;
            }
            let app_id = fields[0].trim();
            let name = fields[1].trim();
            let description = fields[2].trim();
            let version = fields[3].trim();
            let branch = fields[4].trim();
            let arch = fields[5].trim();
            let origin = fields[6].trim();
            let size = fields[8].trim();
            let runtime = fields.get(9).copied().unwrap_or("").trim();
            let kind = if is_app { "app" } else { "runtime" };
            Some(InstalledApp {
                id: format!("flatpak:{installation}:{kind}/{app_id}/{arch}/{branch}"),
                name: app_id.to_string(),
                display_name: if name.is_empty() {
                    app_id.to_string()
                } else {
                    name.to_string()
                },
                summary: if description.is_empty() {
                    format!("Flatpak {kind}")
                } else {
                    description.to_string()
                },
                version: if version.is_empty() {
                    branch.to_string()
                } else {
                    version.to_string()
                },
                arch: non_empty(arch),
                source: PackageSource::Flatpak,
                installation: Some(installation.to_string()),
                repository: non_empty(origin),
                size_bytes: parse_size_to_bytes(size),
                installed_at: None,
                is_app,
                install_reason: None, aliases: vec![], launcher_missing: false,
                category: (!is_app).then(|| "Runtime / extension".into()),
                runtime: non_empty(runtime),
                read_only: !is_app,
                protected: false,
                protected_reason: (!is_app).then(|| "Flatpak manages shared runtimes and extensions. Only remove unused runtimes.".into()),
            })
        })
        .collect()
}

fn collect_snap(
    warnings: &mut Vec<String>,
    hints: &mut Vec<(String, IconHint)>,
) -> Vec<InstalledApp> {
    let Some(snap) = find_program("snap") else {
        return Vec::new();
    };
    let (desktop_names, desktop_icons) = collect_snap_desktop_meta();
    let output = match run_program(&snap, &["list"]) {
        Ok(output) => output,
        Err(error) => {
            warnings.push(format!("Could not read Snap packages: {error}"));
            return Vec::new();
        }
    };
    if !output.status.success() {
        warnings.push(format!(
            "Could not read Snap packages: {}",
            first_error_line(&output)
        ));
        return Vec::new();
    }
    let stdout = String::from_utf8_lossy(&output.stdout);
    let apps = parse_snap_list(&stdout, &desktop_names);
    for app in &apps {
        if let Some(icon) = desktop_icons.get(&app.name) {
            hints.push((
                app.id.clone(),
                IconHint {
                    icon: icon.clone(),
                    source: PackageSource::Snap,
                },
            ));
        }
    }
    apps
}

fn collect_snap_desktop_meta() -> (HashMap<String, String>, HashMap<String, String>) {
    let dir = Path::new("/var/lib/snapd/desktop/applications");
    let Ok(read_dir) = std::fs::read_dir(dir) else {
        return (HashMap::new(), HashMap::new());
    };
    let mut names = HashMap::new();
    let mut icons = HashMap::new();
    for file in read_dir.flatten() {
        let path = file.path();
        if path.extension().and_then(|ext| ext.to_str()) != Some("desktop") {
            continue;
        }
        let Some(file_name) = path.file_name().and_then(|name| name.to_str()) else {
            continue;
        };
        let Some((snap_name, _)) = file_name.split_once('_') else {
            continue;
        };
        let Ok(content) = std::fs::read_to_string(&path) else {
            continue;
        };
        if let Some(entry) = parse_desktop_entry(&content, &path.to_string_lossy()) {
            names.entry(snap_name.to_string()).or_insert(entry.name);
            if let Some(icon) = entry.icon {
                icons.entry(snap_name.to_string()).or_insert(icon);
            }
        }
    }
    (names, icons)
}

fn snap_size(dir: &Path, name: &str, revision: &str) -> u64 {
    if revision.is_empty() || !revision.bytes().all(|b| b.is_ascii_alphanumeric()) {
        return 0;
    }
    dir.join(format!("{name}_{revision}.snap"))
        .symlink_metadata()
        .ok()
        .filter(|m| m.is_file())
        .map_or(0, |m| m.len())
}

pub fn parse_snap_list(stdout: &str, desktop_names: &HashMap<String, String>) -> Vec<InstalledApp> {
    stdout
        .lines()
        .filter_map(|line| {
            let parts: Vec<&str> = line.split_whitespace().collect();
            if parts.len() < 2 || parts[0] == "Name" {
                return None;
            }
            let name = parts[0];
            let version = parts[1];
            if !crate::protection::validate_package_name(PackageSource::Snap, name) {
                return None;
            }
            let protection = snap_protection(name);
            let display_name = desktop_names
                .get(name)
                .cloned()
                .unwrap_or_else(|| name.to_string());
            Some(InstalledApp {
                id: format!("snap:{name}"),
                name: name.to_string(),
                display_name,
                summary: "Snap package from the Snap Store".to_string(),
                version: version.to_string(),
                arch: None,
                source: PackageSource::Snap,
                installation: Some("system".to_string()),
                repository: Some("Snap Store".to_string()),
                size_bytes: parts.get(2).map_or(0, |rev| {
                    snap_size(Path::new("/var/lib/snapd/snaps"), name, rev)
                }),
                installed_at: None,
                is_app: protection.is_none() && desktop_names.contains_key(name),
                read_only: false,
                install_reason: None,
                aliases: vec![],
                launcher_missing: false,
                category: None,
                runtime: None,
                protected: protection.is_some(),
                protected_reason: protection.map(str::to_string),
            })
        })
        .collect()
}

fn valid_app_id(id: &str) -> bool {
    if id.starts_with("flatpak:") || id.starts_with("local:/") {
        return id.len() <= 1024 && !id.contains("..") && !id.chars().any(char::is_control);
    }
    !id.is_empty()
        && id.len() <= 240
        && id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b":-_.+@~^".contains(&byte))
}

fn sniff_image_mime(bytes: &[u8]) -> Option<&'static str> {
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        return Some("image/png");
    }
    if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
        return Some("image/jpeg");
    }
    if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        return Some("image/gif");
    }
    if bytes.len() >= 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        return Some("image/webp");
    }
    let prefix = &bytes[..bytes.len().min(512)];
    let text = String::from_utf8_lossy(prefix).to_ascii_lowercase();
    if text.contains("<svg") {
        return Some("image/svg+xml");
    }
    None
}

fn icon_allowed_roots() -> Vec<PathBuf> {
    let mut roots = vec![
        PathBuf::from("/usr/share/icons"),
        PathBuf::from("/usr/share/pixmaps"),
        PathBuf::from("/usr/local/share/icons"),
        PathBuf::from("/usr/local/share/pixmaps"),
        PathBuf::from("/var/lib/flatpak"),
        PathBuf::from("/var/lib/snapd/desktop/icons"),
    ];
    if let Some(data_home) = std::env::var_os("XDG_DATA_HOME").filter(|value| !value.is_empty()) {
        let data = PathBuf::from(data_home);
        roots.push(data.join("icons"));
        roots.push(data.join("pixmaps"));
        roots.push(data.join("flatpak"));
    } else if let Some(home) = std::env::var_os("HOME").filter(|value| !value.is_empty()) {
        let home = PathBuf::from(home);
        roots.push(home.join(".local/share/icons"));
        roots.push(home.join(".local/share/pixmaps"));
        roots.push(home.join(".local/share/flatpak"));
    }
    if let Some(home) = dirs::home_dir() {
        roots.push(home.join(".icons"));
    }
    roots
}

fn icon_path_allowed(path: &Path) -> bool {
    // Absolute launcher icons bundled by local apps (e.g. Zed). The caller
    // canonicalizes symlinks before checking this path.
    let bundled = path.starts_with("/opt")
        || dirs::home_dir().is_some_and(|home| {
            path.starts_with(home.join(".local")) || path.starts_with(home.join("Applications"))
        });
    if bundled
        && path
            .ancestors()
            .any(|p| p.ends_with("share/icons") || p.ends_with("share/pixmaps"))
    {
        return true;
    }
    icon_allowed_roots().iter().any(|root| {
        std::fs::canonicalize(root).is_ok_and(|canonical_root| path.starts_with(canonical_root))
    })
}

const ICON_SIZE_DIRS: &[&str] = &[
    "64x64", "48x48", "128x128", "96x96", "256x256", "scalable", "512x512", "32x32", "24x24",
    "22x22", "16x16",
];

fn desktop_icon_theme() -> Option<&'static str> {
    static THEME: OnceLock<Option<String>> = OnceLock::new();
    THEME
        .get_or_init(|| {
            let out = run_program(
                Path::new("/usr/bin/gsettings"),
                &["get", "org.gnome.desktop.interface", "icon-theme"],
            )
            .ok()?;
            let name = std::str::from_utf8(&out.stdout)
                .ok()?
                .trim()
                .trim_matches('\'');
            (out.status.success() && crate::util::is_safe_token(name, 100, false))
                .then(|| name.to_string())
        })
        .as_deref()
}

fn safe_icon_stem(raw: &str) -> Option<(&str, &'static [&'static str])> {
    let raw = raw.trim();
    if raw.is_empty() || raw.len() > 200 || raw.contains("..") {
        return None;
    }
    if raw.chars().any(|c| c.is_control() || c == '/' || c == '\\') {
        return None;
    }
    if let Some(stem) = raw.strip_suffix(".png") {
        return (!stem.is_empty()).then_some((stem, &["png"] as &'static [&'static str]));
    }
    if let Some(stem) = raw.strip_suffix(".svg") {
        return (!stem.is_empty()).then_some((stem, &["svg"] as &'static [&'static str]));
    }
    Some((raw, &["png", "svg"] as &'static [&'static str]))
}

fn icon_candidate_paths(hint: &IconHint) -> Vec<PathBuf> {
    let raw = hint.icon.trim();
    if raw.starts_with('/') {
        if raw.len() > 400 || raw.contains("..") || raw.chars().any(char::is_control) {
            return Vec::new();
        }
        return vec![PathBuf::from(raw)];
    }
    let Some((stem, exts)) = safe_icon_stem(raw) else {
        return Vec::new();
    };
    let mut bases: Vec<PathBuf> = Vec::new();
    let data_home = std::env::var_os("XDG_DATA_HOME").filter(|value| !value.is_empty());
    let home = std::env::var_os("HOME").filter(|value| !value.is_empty());
    if hint.source == PackageSource::Flatpak {
        if let Some(data) = &data_home {
            bases.push(PathBuf::from(data).join("flatpak/exports/share/icons/hicolor"));
        }
        if let Some(home) = &home {
            bases
                .push(PathBuf::from(home).join(".local/share/flatpak/exports/share/icons/hicolor"));
        }
        bases.push(PathBuf::from(
            "/var/lib/flatpak/exports/share/icons/hicolor",
        ));
    }
    if hint.source == PackageSource::Snap {
        bases.push(PathBuf::from("/var/lib/snapd/desktop/icons/hicolor"));
    }
    bases.push(PathBuf::from("/usr/share/icons/hicolor"));
    bases.push(PathBuf::from("/usr/local/share/icons/hicolor"));
    if let Some(data) = &data_home {
        bases.push(PathBuf::from(data).join("icons/hicolor"));
    }
    if let Some(home) = &home {
        bases.push(PathBuf::from(home).join(".local/share/icons/hicolor"));
        bases.push(PathBuf::from(home).join(".icons/hicolor"));
    }
    let mut candidates = Vec::new();
    for base in &bases {
        for size in ICON_SIZE_DIRS {
            for ext in exts {
                candidates.push(base.join(size).join("apps").join(format!("{stem}.{ext}")));
            }
        }
    }
    // Standard theme layout plus the apps/<size> convention used by WhiteSur.
    for theme in desktop_icon_theme().into_iter().chain(["Adwaita"]) {
        for base in &bases {
            let dir = base.with_file_name(theme);
            if !dir.is_dir() {
                continue;
            }
            for size in ["scalable", "64x64", "48x48", "32x32", "64", "48", "32"] {
                for ext in exts {
                    let file = format!("{stem}.{ext}");
                    candidates.push(dir.join(size).join("apps").join(&file));
                    candidates.push(dir.join("apps").join(size).join(&file));
                }
            }
        }
    }
    let mut pixmaps = vec![
        PathBuf::from("/usr/share/pixmaps"),
        PathBuf::from("/usr/local/share/pixmaps"),
    ];
    if let Some(home) = &home {
        pixmaps.push(PathBuf::from(home).join(".local/share/pixmaps"));
    }
    if let Some(data) = &data_home {
        pixmaps.push(PathBuf::from(data).join("pixmaps"));
    }
    for dir in &pixmaps {
        for ext in exts {
            candidates.push(dir.join(format!("{stem}.{ext}")));
        }
    }
    candidates
}

fn icon_data_uri(hint: &IconHint) -> Option<String> {
    icon_candidate_paths(hint)
        .into_iter()
        .filter(|p| p.is_file())
        .find_map(|p| read_icon(&p))
}

fn read_icon(candidate: &Path) -> Option<String> {
    let canonical = std::fs::canonicalize(candidate).ok()?;
    if !icon_path_allowed(&canonical) {
        return None;
    }
    let metadata = std::fs::metadata(&canonical).ok()?;
    if !metadata.is_file() || metadata.len() == 0 || metadata.len() > MAX_ICON_BYTES {
        return None;
    }
    let bytes = std::fs::read(&canonical).ok()?;
    let mime = sniff_image_mime(&bytes)?;
    let encoded = base64::engine::general_purpose::STANDARD.encode(&bytes);
    Some(format!("data:{mime};base64,{encoded}"))
}

pub fn get_app_icon(id: &str) -> Option<String> {
    if !valid_app_id(id) {
        return None;
    }
    if let Ok(guard) = icon_data_cache().lock() {
        if let Some(cached) = guard.get(id) {
            return cached.clone();
        }
    }
    let hint = icon_hints()
        .lock()
        .ok()
        .and_then(|guard| guard.get(id).cloned())
        .or_else(|| update_icons().lock().ok()?.get(id).cloned())?;
    let data = icon_data_uri(&hint);
    if let Ok(mut guard) = icon_data_cache().lock() {
        guard.insert(id.to_string(), data.clone());
    }
    data
}

pub fn parse_rpm_size_records(stdout: &str) -> Vec<(String, u64)> {
    stdout
        .lines()
        .filter_map(|line| {
            let (name, size) = line.split_once('\t')?;
            let name = name.trim();
            if name.is_empty()
                || name == "(none)"
                || name.chars().any(|c| c.is_control() || c == '\t')
            {
                return None;
            }
            let size = size.trim().parse::<u64>().unwrap_or(0);
            if size == 0 || size > (1u64 << 52) {
                return None;
            }
            Some((name.to_string(), size))
        })
        .collect()
}

fn source_key(source: PackageSource) -> &'static str {
    source.key()
}

fn parse_source_key(value: &str) -> Option<PackageSource> {
    match value.trim() {
        "rpm" => Some(PackageSource::Rpm),
        "flatpak" => Some(PackageSource::Flatpak),
        "snap" => Some(PackageSource::Snap),
        "local" => Some(PackageSource::Local),
        _ => None,
    }
}

fn sanitize_cache_field(value: &str) -> String {
    value
        .chars()
        .filter(|c| !matches!(c, '\t' | '\n' | '\r'))
        .take(300)
        .collect()
}

fn serialize_largest_cache(generation: u64, stamp: u128, items: &[InstalledApp]) -> String {
    let mut out = format!("{LARGEST_CACHE_HEADER} generation={generation} stamp={stamp}\n");
    for item in items {
        out.push_str(&format!(
            "{}\t{}\t{}\t{}\t{}\n",
            sanitize_cache_field(&item.id),
            sanitize_cache_field(&item.name),
            sanitize_cache_field(&item.display_name),
            item.size_bytes,
            source_key(item.source),
        ));
    }
    out
}

fn parse_largest_cache(content: &str) -> Option<(u64, u128, Vec<InstalledApp>)> {
    let mut lines = content.lines();
    let header = lines.next()?.strip_prefix(LARGEST_CACHE_HEADER)?;
    let mut generation = None;
    let mut stamp = None;
    for part in header.split_whitespace() {
        if let Some(value) = part.strip_prefix("generation=") {
            generation = value.parse::<u64>().ok();
        } else if let Some(value) = part.strip_prefix("stamp=") {
            stamp = value.parse::<u128>().ok();
        }
    }
    let (generation, stamp) = (generation?, stamp?);
    let mut items = Vec::new();
    for line in lines {
        if line.is_empty() {
            continue;
        }
        if items.len() >= LARGEST_LIMIT {
            return None;
        }
        let fields: Vec<&str> = line.split('\t').collect();
        if fields.len() != 5 {
            return None;
        }
        let (id, name, display_name) = (fields[0], fields[1], fields[2]);
        if id.is_empty() || id.len() > 240 || name.is_empty() || name.len() > 240 {
            return None;
        }
        if !valid_app_id(id) {
            return None;
        }
        if id.chars().any(char::is_control)
            || name.chars().any(char::is_control)
            || display_name.chars().any(char::is_control)
        {
            return None;
        }
        let size_bytes = fields[3].parse::<u64>().ok()?;
        if size_bytes == 0 || size_bytes > (1u64 << 52) {
            return None;
        }
        let source = parse_source_key(fields[4])?;
        let is_flatpak = source == PackageSource::Flatpak;
        items.push(InstalledApp {
            id: id.to_string(),
            name: name.to_string(),
            display_name: if display_name.is_empty() {
                name.to_string()
            } else {
                display_name.to_string()
            },
            summary: String::new(),
            version: String::new(),
            arch: None,
            source,
            installation: is_flatpak.then(|| {
                if id.starts_with("flatpak:user:") {
                    "user".to_string()
                } else {
                    "system".to_string()
                }
            }),
            repository: None,
            size_bytes,
            installed_at: None,
            is_app: false,
            read_only: false,
            install_reason: None,
            aliases: vec![],
            launcher_missing: false,
            category: None,
            runtime: None,
            protected: false,
            protected_reason: None,
        });
    }
    Some((generation, stamp, items))
}

fn largest_cache_path() -> Option<PathBuf> {
    let base = std::env::var_os("XDG_CACHE_HOME")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .or_else(|| {
            std::env::var_os("HOME")
                .filter(|value| !value.is_empty())
                .map(|home| PathBuf::from(home).join(".cache"))
        })
        .unwrap_or_else(std::env::temp_dir);
    Some(base.join("stacer-plus").join("largest-packages.v1.tsv"))
}

fn read_largest_cache(generation: u64, stamp: u128) -> Option<Vec<InstalledApp>> {
    let path = largest_cache_path()?;
    let metadata = std::fs::metadata(&path).ok()?;
    if metadata.len() > 256 * 1024 {
        return None;
    }
    let content = std::fs::read_to_string(&path).ok()?;
    let (cached_generation, cached_stamp, items) = parse_largest_cache(&content)?;
    (cached_generation == generation && cached_stamp == stamp).then_some(items)
}

fn write_largest_cache(generation: u64, stamp: u128, items: &[InstalledApp]) {
    let Some(path) = largest_cache_path() else {
        return;
    };
    let Some(dir) = path.parent() else {
        return;
    };
    if std::fs::create_dir_all(dir).is_err() {
        return;
    }
    static TEMP_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let tmp = path.with_extension(format!("{}-{seq}.tmp", std::process::id()));
    let body = serialize_largest_cache(generation, stamp, items);
    let written = std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(&tmp)
        .and_then(|mut file| file.write_all(body.as_bytes()));
    if written.is_err() {
        let _ = std::fs::remove_file(&tmp);
        return;
    }
    let _ = std::fs::rename(&tmp, &path);
}

fn collect_largest_rpm(
    desktop: &[DesktopEntry],
    owned: &mut HashSet<String>,
) -> (Vec<InstalledApp>, Vec<(String, IconHint)>) {
    let Some(rpm) = find_program("rpm") else {
        return (Vec::new(), Vec::new());
    };
    let Ok(output) = run_program(&rpm, &["-qa", "--qf", RPM_SIZE_FORMAT]) else {
        return (Vec::new(), Vec::new());
    };
    if !output.status.success() {
        return (Vec::new(), Vec::new());
    }
    let mut records = parse_rpm_size_records(&String::from_utf8_lossy(&output.stdout));
    records.sort_by(|a, b| b.1.cmp(&a.1));
    records.truncate(48);
    let mut warnings = Vec::new();
    let entries =
        desktop_entries_by_package(&rpm, desktop, owned, &mut HashSet::new(), &mut warnings);
    let mut items = Vec::with_capacity(records.len());
    let mut hints = Vec::new();
    for (key, size_bytes) in records {
        let mut parts = key.splitn(3, ':');
        let (Some(name), Some(arch), Some(version)) = (parts.next(), parts.next(), parts.next())
        else {
            continue;
        };
        let version = version.strip_prefix("0:").unwrap_or(version);
        let key = format!("{name}:{arch}:{version}");
        let name = name.to_string();
        let entry = entries.get(&name);
        if let Some(icon) = entry.and_then(|entry| entry.icon.clone()) {
            hints.push((
                format!("rpm:{key}"),
                IconHint {
                    icon,
                    source: PackageSource::Rpm,
                },
            ));
        }
        let display_name = entry
            .map(|entry| entry.name.clone())
            .filter(|name| !name.is_empty())
            .unwrap_or_else(|| name.clone());
        let summary = entry
            .and_then(|entry| entry.comment.clone())
            .filter(|comment| !comment.is_empty())
            .unwrap_or_else(|| "RPM package".to_string());
        let protection = rpm_protection(&name);
        items.push(InstalledApp {
            id: format!("rpm:{key}"),
            name: name.clone(),
            display_name,
            summary,
            version: version.into(),
            arch: Some(arch.into()),
            source: PackageSource::Rpm,
            installation: None,
            repository: None,
            size_bytes,
            installed_at: None,
            is_app: entry.is_some(),
            read_only: false,
            install_reason: None,
            aliases: vec![],
            launcher_missing: false,
            category: entry.and_then(|entry| entry.category.clone()),
            runtime: None,
            protected: protection.is_some(),
            protected_reason: protection.map(str::to_string),
        });
    }
    (items, hints)
}

fn collect_largest() -> Vec<InstalledApp> {
    let (mut items, hints) = std::thread::scope(|scope| {
        let rpm_handle = scope.spawn(|| {
            let desktop = collect_desktop_entries();
            let mut owned = HashSet::new();
            let (mut items, mut hints) = collect_largest_rpm(&desktop, &mut owned);
            items.extend(collect_local(&desktop, &owned, &mut hints));
            (items, hints)
        });
        let flatpak_handle = scope.spawn(|| {
            let mut warnings = Vec::new();
            let mut hints = Vec::new();
            let mut items = collect_flatpak(&mut warnings, &mut hints);
            items.extend(collect_snap(&mut warnings, &mut hints));
            (items, hints)
        });
        let (mut rpm_items, mut rpm_hints) = rpm_handle
            .join()
            .unwrap_or_else(|_| (Vec::new(), Vec::new()));
        let (flatpak_items, flatpak_hints) = flatpak_handle
            .join()
            .unwrap_or_else(|_| (Vec::new(), Vec::new()));
        rpm_hints.extend(flatpak_hints);
        let mut all = Vec::new();
        all.append(&mut rpm_items);
        all.extend(flatpak_items);
        (all, rpm_hints)
    });
    merge_icon_hints(hints);
    items.retain(|item| item.size_bytes > 0);
    items.sort_by(|a, b| {
        b.size_bytes
            .cmp(&a.size_bytes)
            .then_with(|| a.display_name.cmp(&b.display_name))
    });
    items.truncate(LARGEST_LIMIT);
    items
}

pub fn collect_largest_cached() -> Vec<InstalledApp> {
    static CACHE: OnceLock<Mutex<Option<(u64, u128, Vec<InstalledApp>)>>> = OnceLock::new();
    let generation = CACHE_GENERATION.load(Ordering::Relaxed);
    let stamp = inventory_stamp();
    let cache = CACHE.get_or_init(|| Mutex::new(None));
    if let Ok(guard) = cache.lock() {
        if let Some((cached_generation, cached_stamp, items)) = guard.as_ref() {
            if *cached_generation == generation && *cached_stamp == stamp {
                return items.clone();
            }
        }
    }
    if let Some(items) = read_largest_cache(generation, stamp) {
        if let Ok(mut guard) = cache.lock() {
            *guard = Some((generation, stamp, items.clone()));
        }
        return items;
    }
    let items = collect_largest();
    write_largest_cache(generation, stamp, &items);
    if let Ok(mut guard) = cache.lock() {
        *guard = Some((generation, stamp, items.clone()));
    }
    items
}

pub fn collect_updates() -> UpdatesPayload {
    let sources = source_statuses();
    let mut warnings = Vec::new();
    let mut items = collect_zypper_updates(&mut warnings);
    // The list shows cached package sizes. The privileged RPM review uses
    // Zypper's fresh transaction download total instead.
    crate::downloads::populate_sizes(Path::new("/var/cache/zypp/raw"), &mut items);
    items.extend(collect_flatpak_updates(&mut warnings));
    items.extend(collect_snap_updates(&mut warnings));

    let rpm_entries = if items.iter().any(|item| item.source == PackageSource::Rpm) {
        find_program("rpm")
            .map(|rpm| {
                desktop_entries_by_package(
                    &rpm,
                    &collect_desktop_entries(),
                    &mut HashSet::new(),
                    &mut HashSet::new(),
                    &mut Vec::new(),
                )
            })
            .unwrap_or_default()
    } else {
        HashMap::new()
    };
    let snap_icons = collect_snap_desktop_meta().1;
    let mut hints = HashMap::new();
    for item in &mut items {
        let icon = match item.source {
            PackageSource::Rpm => rpm_entries.get(&item.name).and_then(|entry| {
                item.display_name = entry.name.clone();
                entry.icon.clone()
            }),
            PackageSource::Snap => snap_icons.get(&item.name).cloned(),
            _ => None,
        }
        .unwrap_or_else(|| item.name.clone());
        hints.insert(
            item.id.clone(),
            IconHint {
                icon,
                source: item.source,
            },
        );
    }
    if let Ok(mut icons) = update_icons().lock() {
        if let Ok(mut cache) = icon_data_cache().lock() {
            cache.retain(|key, _| !icons.contains_key(key) && !hints.contains_key(key));
        }
        *icons = hints;
    }

    items.sort_by(|a, b| {
        b.security.cmp(&a.security).then_with(|| {
            a.display_name
                .to_lowercase()
                .cmp(&b.display_name.to_lowercase())
        })
    });

    UpdatesPayload {
        checked_at_ms: crate::util::now_ms(),
        items,
        sources,
        incomplete_sources: incomplete_update_sources(&warnings),
        warnings,
        reboot_needed: find_program("zypper")
            .and_then(|exe| {
                run_program(
                    &exe,
                    &["--no-refresh", "--non-interactive", "needs-rebooting"],
                )
                .ok()
            })
            .and_then(|result| match result.status.code() {
                Some(102) => Some(true),
                Some(0) => Some(false),
                _ => None,
            }),
    }
}

pub fn checked_updates(source: PackageSource) -> Result<Vec<UpdateItem>, IpcError> {
    let mut warnings = Vec::new();
    let items = match source {
        PackageSource::Rpm => collect_zypper_updates(&mut warnings),
        PackageSource::Flatpak => collect_flatpak_updates(&mut warnings),
        PackageSource::Snap => collect_snap_updates(&mut warnings),
        PackageSource::Local => {
            return Err(IpcError::new(
                "unsupported_source",
                "Local apps do not support updates.",
            ))
        }
    };
    if !warnings.is_empty() {
        return Err(IpcError::new(
            "updates_incomplete",
            format!(
                "The {} update scan is incomplete. Check again before continuing.",
                source.label()
            ),
        ));
    }
    Ok(items)
}

fn incomplete_update_sources(warnings: &[String]) -> Vec<PackageSource> {
    let mut sources = Vec::new();
    if warnings.iter().any(|warning| {
        warning.starts_with("Checking RPM updates")
            || warning.starts_with("Zypper skipped")
            || warning.starts_with("Could not list RPM updates")
            || warning.starts_with("Could not understand zypper")
    }) {
        sources.push(PackageSource::Rpm);
    }
    if warnings.iter().any(|warning| {
        warning.contains("Flatpak updates") || warning.contains("Flatpak update records")
    }) {
        sources.push(PackageSource::Flatpak);
    }
    if warnings
        .iter()
        .any(|warning| warning.starts_with("Could not list Snap updates"))
    {
        sources.push(PackageSource::Snap);
    }
    sources
}

fn collect_zypper_updates(warnings: &mut Vec<String>) -> Vec<UpdateItem> {
    let (Some(zypper), Some(_)) = (find_program("zypper"), find_program("rpm")) else {
        if find_program("rpm").is_some() {
            warnings.push("Checking RPM updates requires zypper.".into());
        }
        return Vec::new();
    };
    let output = match run_program(
        &zypper,
        &[
            "--xmlout",
            "--non-interactive",
            "--no-refresh",
            "list-updates",
        ],
    ) {
        Ok(output) => output,
        Err(error) => {
            warnings.push(format!("Could not list RPM updates: {error}"));
            return Vec::new();
        }
    };
    let xml = String::from_utf8_lossy(&output.stdout);
    if !(output.status.success() || matches!(output.status.code(), Some(100 | 104 | 106))) {
        let message = zypper_error(&xml).unwrap_or_else(|| {
            let error = first_error_line(&output);
            if error.starts_with('<') {
                format!(
                    "Zypper returned {}. Check your repositories and try again.",
                    output.status
                )
            } else {
                error
            }
        });
        warnings.push(format!("Could not list RPM updates: {}", message));
        return Vec::new();
    }
    if output.status.code() == Some(106) {
        warnings.push("Zypper skipped one or more repositories. Refresh metadata to retry.".into());
    }
    match parse_zypper_updates_xml(&xml) {
        Ok(updates) => updates,
        Err(error) => {
            warnings.push(format!(
                "Could not understand zypper's update list: {error}"
            ));
            Vec::new()
        }
    }
}

fn zypper_error(xml: &str) -> Option<String> {
    let doc = roxmltree::Document::parse(xml).ok()?;
    doc.descendants()
        .find(|n| n.has_tag_name("message") && n.attribute("type") == Some("error"))
        .and_then(|n| n.text())
        .and_then(non_empty)
        .map(|s| s.chars().take(240).collect())
}

pub fn parse_zypper_updates_xml(xml: &str) -> Result<Vec<UpdateItem>, String> {
    let doc = roxmltree::Document::parse(xml).map_err(|error| error.to_string())?;
    if doc
        .descendants()
        .any(|node| node.has_tag_name("message") && node.attribute("type") == Some("error"))
    {
        return Err("Zypper reported an error while listing updates".into());
    }
    let mut items = Vec::new();
    let statuses: Vec<_> = doc
        .descendants()
        .filter(|n| n.has_tag_name("update-status"))
        .collect();
    if statuses.len() != 1 {
        return Err("Missing or ambiguous update status".into());
    }
    let status = statuses[0];
    if status.children().filter(|n| n.is_element()).any(|n| {
        !matches!(
            n.tag_name().name(),
            "update" | "update-list" | "blocked-update-list"
        )
    }) {
        return Err("Unknown update status format".into());
    }
    let direct = status.children().filter(|n| n.has_tag_name("update"));
    let nested = status
        .children()
        .filter(|n| n.has_tag_name("update-list"))
        .flat_map(|n| n.children().filter(|child| child.is_element()));
    for node in direct.chain(nested) {
        if !node.has_tag_name("update") {
            return Err("Unknown update record".into());
        }
        let Some(name) = node
            .attribute("name")
            .map(str::trim)
            .filter(|value| !value.is_empty())
        else {
            return Err("Missing update name".into());
        };
        let kind = node.attribute("kind").unwrap_or("package").to_string();
        let category = node.attribute("category").unwrap_or("").to_string();
        let severity = node.attribute("severity").unwrap_or("").to_string();
        let edition = node
            .attribute("edition")
            .or_else(|| node.attribute("edition-new"))
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .ok_or("Missing update edition")?
            .to_string();
        let edition_old = node
            .attribute("edition-old")
            .filter(|value| !value.is_empty())
            .map(str::to_string);
        let arch = node
            .attribute("arch")
            .filter(|value| !value.is_empty())
            .map(str::to_string);
        let summary = node
            .children()
            .find(|child| child.has_tag_name("summary"))
            .and_then(|child| child.text())
            .unwrap_or("")
            .trim()
            .to_string();
        let repository = node
            .children()
            .find(|child| child.has_tag_name("source"))
            .and_then(|child| child.attribute("alias"))
            .filter(|value| !value.is_empty())
            .map(str::to_string);
        let security = category.eq_ignore_ascii_case("security")
            || severity.eq_ignore_ascii_case("critical")
            || severity.eq_ignore_ascii_case("important");
        let id = format!(
            "rpm:{}:{}:{}",
            name,
            arch.as_deref().unwrap_or("noarch"),
            edition
        );
        items.push(UpdateItem {
            id,
            name: name.to_string(),
            display_name: name.to_string(),
            summary: if summary.is_empty() {
                if kind == "patch" {
                    "RPM patch".to_string()
                } else {
                    "RPM package update".to_string()
                }
            } else {
                summary
            },
            current_version: edition_old,
            available_version: non_empty(&edition),
            arch,
            source: PackageSource::Rpm,
            installation: None,
            repository,
            kind: Some(kind),
            security,
            size_bytes: None,
        });
    }
    Ok(items)
}

fn collect_flatpak_updates(warnings: &mut Vec<String>) -> Vec<UpdateItem> {
    let Some(flatpak) = find_program("flatpak") else {
        return Vec::new();
    };
    let mut items = Vec::new();
    for scope in ["system", "user"] {
        let installation_arg = format!("--{scope}");
        let args = [
            installation_arg.as_str(),
            "remote-ls",
            "--updates",
            "--all",
            "--arch=*",
            "--columns",
            FLATPAK_UPDATE_COLUMNS,
        ];
        let output = match run_program(&flatpak, &args) {
            Ok(output) => output,
            Err(error) => {
                warnings.push(format!("Could not list {scope} Flatpak updates: {error}"));
                continue;
            }
        };
        if !output.status.success() {
            warnings.push(format!(
                "Could not list {scope} Flatpak updates: {}",
                first_error_line(&output)
            ));
            continue;
        }
        let stdout = String::from_utf8_lossy(&output.stdout);
        let non_empty_rows = stdout
            .lines()
            .filter(|line| !line.trim().is_empty())
            .count();
        let standard_rows = parse_flatpak_update_rows(&stdout);
        if standard_rows.len() != non_empty_rows {
            warnings.push(format!(
                "Some {scope} Flatpak update records were unreadable."
            ));
        }
        if standard_rows.is_empty() {
            continue;
        }
        let current_versions = flatpak_installed_versions(&flatpak, scope);
        for [app_id, name, version, branch, origin, download, arch, commit] in standard_rows {
            let reference = format!("{app_id}/{arch}/{branch}");
            let current_version = current_versions.get(&reference).cloned();
            let available_version = non_empty(if version.is_empty() {
                branch.as_str()
            } else {
                version.as_str()
            });
            items.push(UpdateItem {
                id: format!("flatpak:{scope}:{reference}"),
                name: app_id.clone(),
                display_name: if name.is_empty() { app_id } else { name },
                summary: format!("Flatpak update · {scope} · {branch} · {commit}"),
                current_version,
                available_version,
                arch: non_empty(&arch),
                source: PackageSource::Flatpak,
                installation: Some(scope.to_string()),
                repository: non_empty(&origin),
                kind: Some("flatpak".to_string()),
                security: false,
                size_bytes: non_empty(&download).and_then(|value| {
                    let bytes = parse_size_to_bytes(&value);
                    (bytes > 0 || matches!(value.trim(), "0" | "0 B" | "0 bytes")).then_some(bytes)
                }),
            });
        }
    }
    items
}

fn parse_flatpak_update_rows(stdout: &str) -> Vec<[String; 8]> {
    stdout
        .lines()
        .filter_map(|line| {
            if line.trim().is_empty() {
                return None;
            }
            let fields: [&str; 8] = line
                .split('\t')
                .map(str::trim)
                .collect::<Vec<_>>()
                .try_into()
                .ok()?;
            // Runtimes can omit a version. The commit also distinguishes rebuilds.
            if [0, 3, 4, 6].iter().any(|&index| fields[index].is_empty())
                || !(12..=64).contains(&fields[7].len())
                || !fields[7].bytes().all(|byte| byte.is_ascii_hexdigit())
            {
                return None;
            }
            Some(fields.map(str::to_owned))
        })
        .collect()
}

fn flatpak_installed_versions(flatpak: &std::path::Path, scope: &str) -> HashMap<String, String> {
    let installation_arg = format!("--{scope}");
    let Ok(output) = run_program(
        flatpak,
        &[
            installation_arg.as_str(),
            "list",
            "--all",
            "--columns",
            "ref,version",
        ],
    ) else {
        return HashMap::new();
    };
    if !output.status.success() {
        return HashMap::new();
    }
    String::from_utf8_lossy(&output.stdout)
        .lines()
        .filter_map(|line| {
            let (app_id, version) = line.split_once('\t')?;
            Some((app_id.trim().to_string(), version.trim().to_string()))
        })
        .collect()
}

fn collect_snap_updates(warnings: &mut Vec<String>) -> Vec<UpdateItem> {
    let Some(snap) = find_program("snap") else {
        return Vec::new();
    };
    let output = match run_program(&snap, &["refresh", "--list"]) {
        Ok(output) => output,
        Err(error) => {
            warnings.push(format!("Could not list Snap updates: {error}"));
            return Vec::new();
        }
    };
    if !output.status.success() {
        warnings.push(format!(
            "Could not list Snap updates: {}",
            first_error_line(&output)
        ));
        return Vec::new();
    }
    let current_versions = match run_program(&snap, &["list"]) {
        Ok(list) if list.status.success() => {
            parse_snap_versions(&String::from_utf8_lossy(&list.stdout))
        }
        _ => HashMap::new(),
    };
    let stdout = String::from_utf8_lossy(&output.stdout);
    let rows = stdout
        .lines()
        .filter(|line| !matches!(line.split_whitespace().next(), None | Some("Name")))
        .count();
    let items = parse_snap_updates(&stdout, &current_versions);
    if items.len() != rows {
        warnings.push("Could not list Snap updates: some records were unreadable.".into());
    }
    items
}

fn parse_snap_versions(stdout: &str) -> HashMap<String, String> {
    stdout
        .lines()
        .filter_map(|line| {
            let parts: Vec<&str> = line.split_whitespace().collect();
            (parts.len() >= 2 && parts[0] != "Name")
                .then(|| (parts[0].to_string(), parts[1].to_string()))
        })
        .collect()
}

pub fn parse_snap_updates(
    stdout: &str,
    current_versions: &HashMap<String, String>,
) -> Vec<UpdateItem> {
    stdout
        .lines()
        .filter_map(|line| {
            let parts: Vec<&str> = line.split_whitespace().collect();
            // A refresh row includes name, version, revision, channel, publisher and notes.
            if parts.len() < 6 || parts[0] == "Name" || parts[2].parse::<u64>().is_err() {
                return None;
            }
            let name = parts[0];
            if !name
                .chars()
                .all(|ch| ch.is_ascii_lowercase() || ch.is_ascii_digit() || ch == '-')
            {
                return None;
            }
            Some(UpdateItem {
                id: format!("snap:{name}"),
                name: name.to_string(),
                display_name: name.to_string(),
                summary: format!("Snap revision {} · {}", parts[2], parts[3]),
                current_version: current_versions.get(name).cloned(),
                available_version: non_empty(parts[1]),
                arch: None,
                source: PackageSource::Snap,
                installation: Some("system".to_string()),
                repository: Some("Snap Store".to_string()),
                kind: Some("snap".to_string()),
                security: false,
                size_bytes: None,
            })
        })
        .collect()
}

pub fn inventory_csv(items: &[InstalledApp]) -> String {
    let mut out = String::from(
        "id,name,display_name,version,source,installation,repository,size_bytes,is_app,protected,summary,arch,install_reason,launcher_missing,aliases,read_only\n",
    );
    for item in items {
        let fields = [
            item.id.clone(),
            item.name.clone(),
            item.display_name.clone(),
            item.version.clone(),
            item.source.key().to_string(),
            item.installation.clone().unwrap_or_default(),
            item.repository.clone().unwrap_or_default(),
            item.size_bytes.to_string(),
            item.is_app.to_string(),
            item.protected.to_string(),
            item.summary.clone(),
            item.arch.clone().unwrap_or_default(),
            item.install_reason
                .map(|reason| format!("{reason:?}"))
                .unwrap_or_default(),
            item.launcher_missing.to_string(),
            item.aliases.join("; "),
            item.read_only.to_string(),
        ];
        let row = fields
            .iter()
            .map(|field| csv_escape(field))
            .collect::<Vec<_>>()
            .join(",");
        out.push_str(&row);
        out.push('\n');
    }
    out
}

fn csv_escape(value: &str) -> String {
    let neutralized = if value
        .chars()
        .next()
        .is_some_and(|ch| matches!(ch, '=' | '+' | '-' | '@' | '\t' | '\r'))
    {
        format!("'{value}")
    } else {
        value.to_string()
    };
    if neutralized.contains([',', '"', '\n', '\r']) {
        format!("\"{}\"", neutralized.replace('"', "\"\""))
    } else {
        neutralized
    }
}

fn non_empty(value: &str) -> Option<String> {
    let trimmed = value.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_string())
}

/// Resolves the installation-scoped id of a Flatpak app, rejecting malformed scopes.
pub fn split_flatpak_target(id: &str) -> Option<(&str, &str)> {
    let rest = id.strip_prefix("flatpak:")?;
    let (installation, name) = rest.split_once(':')?;
    let parts: Vec<_> = name.split('/').collect();
    let ["app", app, arch, branch] = parts[..] else {
        return None;
    };
    let safe_name = !name.contains("..")
        && crate::protection::validate_package_name(PackageSource::Flatpak, app)
        && crate::util::is_safe_token(arch, 64, false)
        && crate::util::is_safe_token(branch, 128, false);
    (validate_installation(installation) && safe_name).then_some((installation, name))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn update_review_scans_only_its_source_and_rejects_partial_results() {
        use std::os::unix::fs::PermissionsExt;
        // Use a child test process so PATH and the icon cache are isolated.
        if std::env::var_os("STACER_REVIEW_FIXTURE").is_some() {
            let items = checked_updates(PackageSource::Snap).unwrap();
            assert_eq!(items.len(), 1);
            assert_eq!(items[0].current_version.as_deref(), Some("1.0"));
            assert!(update_icons().lock().unwrap().is_empty());
            for source in [PackageSource::Rpm, PackageSource::Flatpak] {
                assert_eq!(
                    checked_updates(source).unwrap_err().code,
                    "updates_incomplete"
                );
            }
            return;
        }
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        for (name, body) in [
            ("snap", "case $1 in refresh) echo 'demo 2.0 5 stable publisher -';; list) echo 'demo 1.0';; esac"),
            ("zypper", "echo '<stream><update-status/></stream>'; exit 106"),
            ("flatpak", "echo 'incomplete'"),
            ("rpm", "exit 1"),
        ] {
            let path = dir.join(name);
            std::fs::write(&path, format!("#!/bin/sh\necho {name} >> calls\n{body}\n")).unwrap();
            std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        let result = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "packages::tests::update_review_scans_only_its_source_and_rejects_partial_results",
            ])
            .current_dir(dir)
            .env("PATH", dir)
            .env("STACER_REVIEW_FIXTURE", "1")
            .output()
            .unwrap();
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stdout)
        );
        assert_eq!(
            std::fs::read_to_string(dir.join("calls")).unwrap(),
            "snap\nsnap\nzypper\nflatpak\nflatpak\n"
        );
    }

    #[test]
    fn directory_remnants_are_read_only_and_never_follow_links() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("ZCode");
        std::fs::create_dir_all(root.join("resources/empty")).unwrap();
        let item = local_residue(&root, &[]).unwrap();
        assert!(item.id.starts_with("local-residue:") && item.read_only);
        assert!(!item.is_app && !item.launcher_missing);
        let launcher = parse_desktop_entry(
            &format!("[Desktop Entry]\nName=ZCode\nExec={}/zcode", root.display()),
            "/example.desktop",
        )
        .unwrap();
        assert!(local_residue(&root, &[launcher]).is_none());
        let link = root.join("link");
        std::os::unix::fs::symlink(tmp.path(), &link).unwrap();
        assert!(local_residue(&root, &[]).is_none());
        std::fs::remove_file(link).unwrap();
        std::fs::write(root.join("resources/data"), "app").unwrap();
        assert!(local_residue(&root, &[]).is_none());
    }

    #[test]
    fn largest_cache_accepts_local_and_snap_sizes_use_active_revision() {
        let row = format!("{LARGEST_CACHE_HEADER} generation=1 stamp=1\nlocal:/home/me/App\t/home/me/App\tApp\t1234\tlocal\n");
        assert_eq!(
            parse_largest_cache(&row).unwrap().2[0].source,
            PackageSource::Local
        );
        let tmp = tempfile::tempdir().unwrap();
        std::fs::write(tmp.path().join("code_23.snap"), "size").unwrap();
        assert_eq!(snap_size(tmp.path(), "code", "23"), 4);
        assert_eq!(snap_size(tmp.path(), "code", "24"), 0);
    }

    #[test]
    fn flatpak_runtime_updates_can_lack_version_and_download_estimate() {
        let row = "org.demo.Locale\tDemo locale\t\tstable\tflathub\t\tx86_64\tcfb6e037e813";
        assert_eq!(parse_flatpak_update_rows(row).len(), 1);
        assert!(parse_flatpak_update_rows(&row.replace("cfb6e037e813", "")).is_empty());
        assert!(parse_flatpak_update_rows(&row.replace("flathub", "")).is_empty());
    }

    #[test]
    fn incomplete_update_lists_cannot_be_treated_as_clean_scans() {
        for body in [
            r#"<message type="error">failed</message><update-status/>"#,
            "<update-status/><update-status/>",
            r#"<update-status><update name="missing-version"/></update-status>"#,
        ] {
            assert!(parse_zypper_updates_xml(&format!("<stream>{body}</stream>")).is_err());
        }
        assert!(
            parse_flatpak_update_rows("org.demo.Test\tDemo\t1\t\tflathub\t2 MB\tx86_64").is_empty()
        );
        assert!(parse_snap_updates("demo 2.0", &HashMap::new()).is_empty());
    }

    #[test]
    fn reads_zypper_update_list_but_not_blocked_patches() {
        let xml = r#"<stream><update-status version="0.6"><update-list>
          <update kind="package" name="demo" edition="2" edition-old="1" arch="noarch"/>
          </update-list><blocked-update-list><update name="blocked"/></blocked-update-list>
          </update-status></stream>"#;
        let items = parse_zypper_updates_xml(xml).unwrap();
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].name, "demo");
        assert!(parse_zypper_updates_xml("<stream><error/></stream>").is_err());
        assert!(parse_zypper_updates_xml(
            "<stream><update-status><unknown/></update-status></stream>"
        )
        .is_err());
    }

    #[test]
    fn distinguishes_flatpak_branches() {
        let row = "org.demo.App\tDemo\tComment\t1\tstable\tx86_64\tflathub\torg.demo.App/x86_64/stable\t1 MB\torg.runtime";
        let apps = parse_flatpak_apps(
            &format!("{}\n{}", row, row.replace("stable", "beta")),
            "user",
            true,
        );
        assert_ne!(apps[0].id, apps[1].id);
        let runtime = parse_flatpak_apps("org.demo.Locale\tTranslations\t\t\tstable\tx86_64\tflathub\torg.demo.Locale/x86_64/stable\t512 bytes", "system",false);
        assert!(runtime[0].read_only && !runtime[0].is_app);
        assert!(split_flatpak_target(&runtime[0].id).is_none());
    }

    #[test]
    fn parses_rpm_metadata() {
        let stdout = "firefox\t143.0-1.1\tx86_64\t262144000\t1766000000\tMozilla Firefox Web Browser\nlibzypp\t17.37.0-1.1\tx86_64\t9216000\t1765900000\tLibrary for package management\n";
        let records = parse_rpm_records(stdout);
        assert_eq!(records.len(), 2);
        assert_eq!(records[0].name, "firefox");
        assert_eq!(records[0].version, "143.0-1.1");
        assert_eq!(records[0].arch.as_deref(), Some("x86_64"));
        assert_eq!(records[0].size_bytes, 262_144_000);
        assert_eq!(records[0].installed_at, Some(1_766_000_000));
        assert_eq!(records[0].summary, "Mozilla Firefox Web Browser");
        assert_eq!(records[1].name, "libzypp");
    }

    #[test]
    fn matches_explicit_zero_epoch_but_preserves_nonzero_epochs() {
        let rows = parse_rpm_records("cline\t0:0.0.49-1\tx86_64\nother\t2:1-1\tnoarch\n");
        assert_eq!(rows[0].version, "0.0.49-1");
        assert_eq!(rows[1].version, "2:1-1");
    }
    #[test]
    fn matches_exact_installed_edition_and_arch_across_repos() {
        let parsed = parse_zypper_packages("i+ | oss | git | 1.0-1 | x86_64\ni+ | extra | git | 1.0-1 | x86_64\nv | ignored | git | 1.0-2 | x86_64\ni | oss | git | 1.0-1 | i586");
        assert_eq!(parsed.len(), 2);
        assert_eq!(
            parsed["rpm:git:x86_64:1.0-1"].reason,
            Some(InstallReason::Explicit)
        );
        assert_eq!(parsed["rpm:git:x86_64:1.0-1"].repositories.len(), 2);
        assert_eq!(
            parsed["rpm:git:i586:1.0-1"].reason,
            Some(InstallReason::Automatic)
        );
    }

    #[test]
    fn env_launcher_with_missing_target_is_visible_but_not_installed() {
        let entry = parse_desktop_entry(
            "[Desktop Entry]\nName=Example Code\nExec=env DISPLAY_MODE=wayland \"/opt/Example Code/missing-test-124\" %U\nIcon=example-code",
            "/example.desktop",
        ).unwrap();
        let mut hints = vec![];
        let rows = collect_local(&[entry], &HashSet::new(), &mut hints);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].name, "/opt/Example Code/missing-test-124");
        assert!(!rows[0].is_app && rows[0].read_only);
        assert_eq!(hints[0].1.icon, "example-code");
    }

    #[test]
    fn missing_scripts_and_shell_wrappers_are_not_local_apps() {
        for exec in [
            "/opt/example/shortcut.sh",
            "env FLAG=1 sh -c /opt/app",
            "env -S /opt/app",
            "/usr/bin/env bash /opt/script",
        ] {
            let entry = parse_desktop_entry(
                &format!("[Desktop Entry]\nName=Shortcut\nExec={exec}"),
                "/example.desktop",
            )
            .unwrap();
            assert!(collect_local(&[entry], &HashSet::new(), &mut vec![]).is_empty());
        }
    }

    #[test]
    fn local_application_icons_use_icon_directories_only() {
        let home = dirs::home_dir().unwrap();
        assert!(icon_path_allowed(&home.join(
            ".local/example.app/share/icons/hicolor/512x512/apps/example.png"
        )));
        assert!(!icon_path_allowed(
            &home.join(".local/example.app/data/private.png")
        ));
    }

    #[test]
    fn nested_entries_obey_hidden_overrides_and_scripts_are_not_apps() {
        use std::os::unix::fs::PermissionsExt;
        let tmp = tempfile::tempdir().unwrap();
        let user = tmp.path().join("user");
        let system = tmp.path().join("system");
        std::fs::create_dir_all(system.join("YaST2")).unwrap();
        std::fs::create_dir(&user).unwrap();
        let file = system.join("YaST2/scanner.desktop");
        let script = tmp.path().join("shortcut.sh");
        std::fs::write(&script, "#!/bin/sh\nexit 1").unwrap();
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        std::fs::write(
            file,
            format!(
                "[Desktop Entry]\nType=Application\nName=Scanner\nExec={}",
                script.display()
            ),
        )
        .unwrap();
        let entries = scan_desktop_dirs([system.clone()]);
        assert_eq!(entries[0].name, "Scanner");
        assert!(collect_local(&entries, &HashSet::new(), &mut vec![]).is_empty());
        std::fs::write(
            user.join("YaST2-scanner.desktop"),
            "[Desktop Entry]\nHidden=true",
        )
        .unwrap();
        assert!(scan_desktop_dirs([user, system]).is_empty());
    }

    #[test]
    fn parses_desktop_entries_and_skips_hidden_tools() {
        let content = "[Desktop Entry]\nType=Application\nName=Firefox\nName[fr]=Firefox\nComment=Browse the web\nIcon=firefox\nCategories=Network;WebBrowser;\nNoDisplay=false\n\n[Desktop Action new-window]\nName=New Window\n";
        let entry =
            parse_desktop_entry(content, "/usr/share/applications/firefox.desktop").unwrap();
        assert_eq!(entry.name, "Firefox");
        assert_eq!(entry.comment.as_deref(), Some("Browse the web"));
        assert_eq!(
            category_label(entry.category.as_deref().unwrap()),
            "Internet"
        );
        assert_eq!(entry.icon.as_deref(), Some("firefox"));

        let hidden = content.replace("NoDisplay=false", "NoDisplay=true");
        assert!(parse_desktop_entry(&hidden, "/usr/share/applications/firefox.desktop").is_none());
        let library = content.replace("Type=Application", "Type=Link");
        assert!(parse_desktop_entry(&library, "/usr/share/applications/firefox.desktop").is_none());
    }

    #[test]
    fn maps_desktop_entries_back_to_rpm_packages() {
        let stdout = "P\tfirefox\nF\t/usr/lib/firefox/firefox\nF\t/usr/share/applications/firefox.desktop\nP\tother\nF\t/usr/share/applications/other.desktop\n";
        let mut paths = HashSet::new();
        paths.insert("/usr/share/applications/firefox.desktop");
        let owners = parse_desktop_owners(stdout, &paths, &mut HashSet::new());
        assert_eq!(
            owners
                .get("/usr/share/applications/firefox.desktop")
                .map(String::as_str),
            Some("firefox")
        );
        assert_eq!(owners.len(), 1);
    }

    #[test]
    fn parses_flatpak_apps_with_scope_and_size() {
        let stdout = "org.mozilla.firefox\tFirefox\tFast, private web browser\t143.0\tstable\tx86_64\tflathub\tapp/org.mozilla.firefox/x86_64/stable\t1.2 GB\torg.freedesktop.Platform/x86_64/24.08\n";
        let apps = parse_flatpak_apps(stdout, "system", true);
        assert_eq!(apps.len(), 1);
        let app = &apps[0];
        assert_eq!(
            app.id,
            "flatpak:system:app/org.mozilla.firefox/x86_64/stable"
        );
        assert_eq!(app.display_name, "Firefox");
        assert_eq!(app.version, "143.0");
        assert_eq!(app.installation.as_deref(), Some("system"));
        assert_eq!(app.repository.as_deref(), Some("flathub"));
        assert_eq!(app.size_bytes, 1_200_000_000);
        assert!(app.is_app);
        assert!(split_flatpak_target(&app.id).is_some());
        assert!(split_flatpak_target("flatpak:system:../evil").is_none());
    }

    #[test]
    fn parses_snap_list_and_updates() {
        let mut names = HashMap::new();
        names.insert("code".to_string(), "Visual Studio Code".to_string());
        let installed = parse_snap_list(
            "Name               Version   Rev    Tracking       Publisher   Notes\ncode               1.96.0    180    latest/stable  vscode      classic\ncore22             20241201  1780   latest/stable  canonical   base\nsnapd              2.66.1    23700  latest/stable  canonical   snapd\n",
            &names,
        );
        assert_eq!(installed.len(), 3);
        assert_eq!(installed[0].display_name, "Visual Studio Code");
        assert!(installed[0].is_app);
        assert!(!installed[0].protected);
        assert!(installed[1].protected);
        assert!(installed[2].protected);

        let mut versions = HashMap::new();
        versions.insert("code".to_string(), "1.96.0".to_string());
        let updates = parse_snap_updates(
            "Name  Version  Rev   Channel  Publisher  Notes\ncode  1.97.0   190   latest/stable  vscode  classic\n",
            &versions,
        );
        assert_eq!(updates.len(), 1);
        assert_eq!(updates[0].current_version.as_deref(), Some("1.96.0"));
        assert_eq!(updates[0].available_version.as_deref(), Some("1.97.0"));
    }

    #[test]
    fn parses_zypper_update_xml() {
        let xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<stream>
  <update-status version="0.6">
    <update kind="package" name="firefox" edition="143.0.1-1.1" edition-old="143.0-1.1" arch="x86_64">
      <summary>Mozilla Firefox Web Browser</summary>
      <source url="https://download.opensuse.org/tumbleweed/repo/oss/" alias="openSUSE-Tumbleweed-Oss"/>
    </update>
    <update kind="patch" name="openSUSE-2026-999" edition="1" arch="noarch" category="security" severity="critical" status="needed">
      <summary>Security update for the Linux kernel</summary>
      <source url="https://download.opensuse.org/update/tumbleweed/" alias="openSUSE-Tumbleweed-Update"/>
    </update>
  </update-status>
</stream>"#;
        let updates = parse_zypper_updates_xml(xml).unwrap();
        assert_eq!(updates.len(), 2);
        assert_eq!(updates[0].name, "firefox");
        assert_eq!(updates[0].current_version.as_deref(), Some("143.0-1.1"));
        assert_eq!(updates[0].available_version.as_deref(), Some("143.0.1-1.1"));
        assert_eq!(
            updates[0].repository.as_deref(),
            Some("openSUSE-Tumbleweed-Oss")
        );
        assert!(!updates[0].security);
        assert!(updates[1].security);
        assert_eq!(updates[1].kind.as_deref(), Some("patch"));

        let empty =
            parse_zypper_updates_xml("<stream><update-status version=\"0.6\"/></stream>").unwrap();
        assert!(empty.is_empty());
        assert!(parse_zypper_updates_xml("<not-xml").is_err());
    }

    #[test]
    fn exports_escaped_csv() {
        let item = InstalledApp {
            id: "rpm:demo".into(),
            name: "demo".into(),
            display_name: "Demo, \"Quoted\"".into(),
            summary: "Line one\nline two".into(),
            version: "1.0".into(),
            arch: Some("x86_64".into()),
            source: PackageSource::Rpm,
            installation: None,
            repository: None,
            size_bytes: 1024,
            read_only: false,
            install_reason: None,
            aliases: vec![],
            launcher_missing: false,
            installed_at: None,
            is_app: false,
            category: None,
            runtime: None,
            protected: false,
            protected_reason: None,
        };
        let csv = inventory_csv(&[item]);
        assert!(csv.contains("\"Demo, \"\"Quoted\"\"\""));
        assert!(csv.contains("\"Line one\nline two\""));
        assert_eq!(csv.lines().count(), 3);
        assert_eq!(csv_escape("=CMD|' /C calc'!A0"), "'=CMD|' /C calc'!A0");
    }

    #[test]
    fn parses_rpm_size_records() {
        let records = parse_rpm_size_records(
            "firefox\t250000000\nkernel-default\t0\n(none)\t12\nbad-line\nwebkit2gtk\t9000000000\n",
        );
        assert_eq!(
            records,
            vec![
                ("firefox".to_string(), 250000000),
                ("webkit2gtk".to_string(), 9000000000),
            ]
        );
    }

    #[test]
    fn roundtrips_largest_cache() {
        let item = InstalledApp {
            id: "rpm:firefox".into(),
            name: "firefox".into(),
            display_name: "Mozilla Firefox".into(),
            summary: String::new(),
            version: String::new(),
            arch: None,
            source: PackageSource::Rpm,
            installation: None,
            repository: None,
            size_bytes: 250_000_000,
            read_only: false,
            install_reason: None,
            aliases: vec![],
            launcher_missing: false,
            installed_at: None,
            is_app: true,
            category: None,
            runtime: None,
            protected: false,
            protected_reason: None,
        };
        let body = serialize_largest_cache(7, 123456789, &[item.clone()]);
        let (generation, stamp, parsed) = parse_largest_cache(&body).unwrap();
        assert_eq!(generation, 7);
        assert_eq!(stamp, 123456789);
        assert_eq!(parsed.len(), 1);
        assert_eq!(parsed[0].id, item.id);
        assert_eq!(parsed[0].name, item.name);
        assert_eq!(parsed[0].display_name, item.display_name);
        assert_eq!(parsed[0].size_bytes, item.size_bytes);
        assert_eq!(parsed[0].source, item.source);
        assert_eq!(parsed[0].installation, None);

        assert!(parse_largest_cache("# v1 generation=7\n").is_none());
        assert!(parse_largest_cache("garbage\n").is_none());
        assert!(
            parse_largest_cache("# v1 generation=1 stamp=2\nrpm:x\tx\tX\tnope\trpm\n").is_none()
        );
        assert!(
            parse_largest_cache("# v1 generation=1 stamp=2\nrpm:x\tx\tX\t10\tunknown\n").is_none()
        );
        let too_many = format!(
            "# v1 generation=1 stamp=2\n{}",
            "rpm:x\tx\tX\t10\trpm\n".repeat(LARGEST_LIMIT + 1)
        );
        assert!(parse_largest_cache(&too_many).is_none());
    }

    #[test]
    fn validates_app_ids_and_icon_names() {
        assert!(valid_app_id("rpm:firefox"));
        assert!(valid_app_id("flatpak:system:org.mozilla.firefox"));
        assert!(valid_app_id("snap:code"));
        assert!(!valid_app_id(""));
        assert!(!valid_app_id("rpm:../etc/passwd"));
        assert!(!valid_app_id("rpm:fire fox"));
        assert!(!valid_app_id(&"a".repeat(241)));

        assert_eq!(
            safe_icon_stem("firefox"),
            Some(("firefox", &["png", "svg"][..]))
        );
        assert_eq!(
            safe_icon_stem("org.gnome.Files.svg"),
            Some(("org.gnome.Files", &["svg"][..]))
        );
        assert!(safe_icon_stem("../secret").is_none());
        assert!(safe_icon_stem("dir/icon").is_none());
        assert!(safe_icon_stem("").is_none());

        assert_eq!(
            sniff_image_mime(b"\x89PNG\r\n\x1a\nrest"),
            Some("image/png")
        );
        assert_eq!(
            sniff_image_mime(b"<svg xmlns=\"http://www.w3.org/2000/svg\"></svg>"),
            Some("image/svg+xml")
        );
        assert!(sniff_image_mime(b"not an image").is_none());
        assert!(!icon_path_allowed(Path::new("/etc/passwd")));
        assert!(icon_data_uri(&IconHint {
            icon: "stacer-plus-missing-icon-xyz".into(),
            source: PackageSource::Rpm,
        })
        .is_none());
    }
}
