use stacer_plus_shared::{CleanCategoryScan, CleanFileItem, CleanResult};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use walkdir::WalkDir;

pub struct SystemCleaner;

impl SystemCleaner {
    fn validate_cache_root(home: &Path, cache: &Path) -> Result<(), &'static str> {
        const UNSAFE: &str = "Cleaning stopped. Check HOME and XDG_CACHE_HOME. Application caches must be in a non-linked ~/.cache directory.";
        if !home.is_absolute()
            || home.parent().is_none()
            || cache != home.join(".cache")
            || !home.is_dir()
            || home.canonicalize().as_deref().ok() != Some(home)
        {
            return Err(UNSAFE);
        }
        match fs::symlink_metadata(cache) {
            Ok(meta) if meta.is_dir() => Ok(()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
            _ => Err(UNSAFE),
        }
    }

    fn checked_roots() -> Result<(PathBuf, PathBuf), &'static str> {
        let home = dirs::home_dir().ok_or("Cleaning stopped. Could not locate the home folder.")?;
        let cache = std::env::var_os("XDG_CACHE_HOME")
            .filter(|value| !value.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| home.join(".cache"));
        Self::validate_cache_root(&home, &cache)?;
        Ok((home, cache))
    }

    fn calculate_dir_size(path: &Path) -> (usize, u64) {
        if !path.exists() {
            return (0, 0);
        }

        let mut count = 0;
        let mut total_bytes = 0;

        for entry in WalkDir::new(path)
            .follow_links(false)
            .into_iter()
            .filter_map(|e| e.ok())
        {
            if let Ok(metadata) = entry.metadata() {
                if metadata.is_file() {
                    count += 1;
                    total_bytes += metadata.len();
                }
            }
        }

        (count, total_bytes)
    }

    fn dev_cache_roots(home: &Path) -> [(&'static str, PathBuf); 3] {
        [
            ("Cargo", home.join(".cargo/registry/cache")),
            ("npm", home.join(".npm/_cacache")),
            ("pip", home.join(".cache/pip")),
        ]
    }

    // The selection contains immediate children, never the cache or Trash root itself.
    fn scan_children(
        category: &mut CleanCategoryScan,
        root: &Path,
        label: Option<&str>,
        exclude: Option<&Path>,
    ) {
        if root.canonicalize().as_deref().ok() != Some(root) {
            return;
        }
        let Ok(entries) = fs::read_dir(root) else {
            return;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let (Some(path_str), Ok(meta)) = (path.to_str(), fs::symlink_metadata(&path)) else {
                continue;
            };
            if exclude == Some(path.as_path()) || meta.is_symlink() {
                continue;
            }
            let (count, bytes) = if meta.is_dir() {
                Self::calculate_dir_size(&path)
            } else {
                (1, meta.len())
            };
            if bytes == 0 && category.id != "trash" {
                continue;
            }
            let name = entry.file_name().to_string_lossy().into_owned();
            category.file_count += count.max(1);
            category.total_bytes += bytes;
            category.items.push(CleanFileItem {
                path: path_str.to_owned(),
                name: match label {
                    Some(label) => format!("{label}: {name}"),
                    None => name,
                },
                size_bytes: bytes,
                is_directory: meta.is_dir(),
            });
        }
    }

    fn scan_dev_cache(home: &Path) -> CleanCategoryScan {
        let mut category = CleanCategoryScan {
            id: "dev_cache".to_string(),
            name: "Developer Build Caches".to_string(),
            description: "Cargo, npm, and pip package download and compile caches".to_string(),
            file_count: 0,
            total_bytes: 0,
            items: Vec::new(),
            is_dangerous: false,
        };
        for (label, root) in Self::dev_cache_roots(home) {
            Self::scan_children(&mut category, &root, Some(label), None);
        }
        category
            .items
            .sort_by_key(|i| std::cmp::Reverse(i.size_bytes));
        category
    }

    fn scan_trash(home: &Path) -> CleanCategoryScan {
        let mut category = CleanCategoryScan {
            id: "trash".to_string(),
            name: "Trash Bin".to_string(),
            description: "Permanently deletes items in the Trash and their restore information."
                .to_string(),
            file_count: 0,
            total_bytes: 0,
            items: Vec::new(),
            is_dangerous: true,
        };
        let trash = home.join(".local/share/Trash");
        if !trash.is_symlink() {
            Self::scan_children(&mut category, &trash.join("files"), None, None);
        }
        category
            .items
            .sort_by_key(|i| std::cmp::Reverse(i.size_bytes));
        category
    }

    pub fn scan_categories() -> Result<Vec<CleanCategoryScan>, &'static str> {
        let mut categories = Vec::new();
        let (home, cache_dir) = Self::checked_roots()?;
        {
            // Pip is reported in the dedicated Developer Build Caches category.
            let pip = cache_dir.join("pip");
            let mut category = CleanCategoryScan {
                id: "user_cache".to_string(),
                name: "Application Caches".to_string(),
                description:
                    "Temporary data and cached assets from installed applications (~/.cache)"
                        .to_string(),
                file_count: 0,
                total_bytes: 0,
                items: Vec::new(),
                is_dangerous: false,
            };
            Self::scan_children(&mut category, &cache_dir, None, Some(&pip));
            category
                .items
                .sort_by_key(|i| std::cmp::Reverse(i.size_bytes));
            categories.push(category);
        }
        categories.push(Self::scan_trash(&home));
        categories.push(Self::scan_dev_cache(&home));

        // 4. System Crash Reports (/var/crash)
        let crash_dir = PathBuf::from("/var/crash");
        if crash_dir.canonicalize().ok().as_ref() == Some(&crash_dir) {
            let mut items = Vec::new();
            let mut total_bytes = 0;
            let mut file_count = 0;
            if let Ok(entries) = fs::read_dir(&crash_dir) {
                for entry in entries.filter_map(|e| e.ok()) {
                    let path = entry.path();
                    let Ok(meta) = fs::symlink_metadata(&path) else {
                        continue;
                    };
                    if meta.file_type().is_symlink() {
                        continue;
                    }
                    let is_dir = meta.is_dir();
                    let (count, bytes) = if is_dir {
                        Self::calculate_dir_size(&path)
                    } else {
                        (1, meta.len())
                    };
                    file_count += count;
                    total_bytes += bytes;
                    items.push(CleanFileItem {
                        path: path.to_string_lossy().to_string(),
                        name: entry.file_name().to_string_lossy().to_string(),
                        size_bytes: bytes,
                        is_directory: is_dir,
                    });
                }
            }

            categories.push(CleanCategoryScan {
                id: "crash_reports".to_string(),
                name: "System Crash Dumps".to_string(),
                description: "Core crash logs and kernel error dumps (/var/crash)".to_string(),
                file_count,
                total_bytes,
                items,
                is_dangerous: false,
            });
        }

        // 5. Systemd Journal Logs
        if let Some(journal) = Self::journal_disk_usage().and_then(Self::journal_category) {
            categories.push(journal);
        }

        Ok(categories)
    }

    fn normalize_path(path: &Path) -> PathBuf {
        use std::path::Component;
        let mut normalized = PathBuf::new();
        for component in path.components() {
            match component {
                Component::Prefix(prefix) => normalized.push(prefix.as_os_str()),
                Component::RootDir => normalized.push(Path::new("/")),
                Component::CurDir => {}
                Component::ParentDir => {
                    normalized.pop();
                }
                Component::Normal(part) => normalized.push(part),
            }
        }
        normalized
    }

    fn is_protected_path(path: &Path) -> bool {
        static PROTECTED: &[&str] = &[
            "/", "/etc", "/usr", "/bin", "/sbin", "/lib", "/lib64", "/opt", "/boot", "/home",
            "/root", "/var", "/proc", "/sys", "/dev", "/run", "/tmp",
        ];
        let normalized = Self::normalize_path(path);
        if PROTECTED
            .iter()
            .any(|protected| normalized == Path::new(protected))
        {
            return true;
        }
        dirs::home_dir()
            .map(|home| Self::normalize_path(&home) == normalized)
            .unwrap_or(true)
    }

    fn journal_category(usage: u64) -> Option<CleanCategoryScan> {
        let estimate = usage.saturating_sub(50 * 1024 * 1024);
        if estimate == 0 {
            return None;
        }
        Some(CleanCategoryScan {
            id: "journal_logs".to_string(),
            name: "Systemd Journal Logs".to_string(),
            description:
                "Estimate based on total usage above 50 MiB. Active logs cannot be removed."
                    .to_string(),
            file_count: 1,
            total_bytes: estimate,
            items: vec![CleanFileItem {
                path: "journalctl".to_string(),
                name: "Vacuum archived logs to a 50 MiB target".to_string(),
                size_bytes: estimate,
                is_directory: false,
            }],
            is_dangerous: false,
        })
    }

    fn parse_journal_usage(stdout: &str) -> Option<u64> {
        let size = stdout.split_once("take up ")?.1.split_whitespace().next()?;
        // journalctl's single-letter units are binary, unlike Flatpak's decimal units.
        let bytes = if size.ends_with(['K', 'M', 'G', 'T']) {
            crate::util::parse_size_to_bytes(&format!("{size}iB"))
        } else {
            crate::util::parse_size_to_bytes(size)
        };
        (bytes > 0 || matches!(size, "0" | "0B")).then_some(bytes)
    }

    fn journal_disk_usage() -> Option<u64> {
        let output = Command::new("journalctl")
            .arg("--disk-usage")
            .env("LC_ALL", "C")
            .env("LANG", "C")
            .output()
            .ok()?;
        if !output.status.success() {
            return None;
        }
        Self::parse_journal_usage(&String::from_utf8_lossy(&output.stdout))
    }

    fn remove_path_counting(path: &Path) -> std::io::Result<u64> {
        let metadata = fs::symlink_metadata(path)?;
        if metadata.file_type().is_symlink() || !metadata.is_dir() {
            let size = metadata.len();
            if metadata.is_dir() {
                fs::remove_dir(path)?;
            } else {
                fs::remove_file(path)?;
            }
            return Ok(size);
        }

        let mut freed = 0u64;
        for entry in fs::read_dir(path)? {
            freed = freed.saturating_add(Self::remove_path_counting(&entry?.path())?);
        }
        fs::remove_dir(path)?;
        Ok(freed)
    }

    pub fn clean_items(
        paths: Vec<String>,
        category_ids: Vec<String>,
    ) -> Result<Vec<CleanResult>, &'static str> {
        let (home, cache) = Self::checked_roots()?;
        let mut results = Vec::new();

        // Handle journal vacuum if requested
        if category_ids.contains(&"journal_logs".to_string()) {
            let before = Self::journal_disk_usage();
            let output = Command::new("journalctl")
                .args(["--vacuum-size=50M"])
                .env("LC_ALL", "C")
                .env("LANG", "C")
                .output();

            let success = output.map(|o| o.status.success()).unwrap_or(false);
            let after = Self::journal_disk_usage();
            let freed_bytes = match (before, after) {
                (Some(before), Some(after)) => before.saturating_sub(after),
                _ => 0,
            };
            results.push(CleanResult {
                category_id: "journal_logs".to_string(),
                success_count: if success { 1 } else { 0 },
                failed_count: if success { 0 } else { 1 },
                freed_bytes: if success { freed_bytes } else { 0 },
            });
        }

        if !paths.is_empty() || results.is_empty() {
            results.extend(Self::clean_files(
                paths,
                Some(&home),
                Some(&cache),
                category_ids.iter().any(|id| id == "trash"),
            ));
        }
        Ok(results)
    }

    fn is_safe_clean_path(path: &Path, roots: &[PathBuf]) -> bool {
        let Some(parent) = path.parent() else {
            return false;
        };
        if !path.is_absolute()
            || !roots.iter().any(|root| root == parent)
            || roots.iter().any(|root| root == path)
            || path.is_symlink()
            || parent.is_symlink()
            || Self::is_protected_path(path)
        {
            return false;
        }
        let (Ok(candidate), Ok(root)) = (path.canonicalize(), parent.canonicalize()) else {
            return false;
        };
        root == parent && candidate.parent() == Some(parent) && !Self::is_protected_path(&candidate)
    }

    fn remove_trash_info(trash: &Path, name: &std::ffi::OsStr) -> std::io::Result<()> {
        let info = trash.join("info");
        if trash.is_symlink() || info.is_symlink() {
            return Err(std::io::ErrorKind::InvalidInput.into());
        }
        let mut filename = name.to_owned();
        filename.push(".trashinfo");
        match fs::remove_file(info.join(filename)) {
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(()),
            result => result,
        }
    }

    fn clean_files(
        paths: Vec<String>,
        home: Option<&Path>,
        cache: Option<&Path>,
        trash_selected: bool,
    ) -> Vec<CleanResult> {
        let mut roots = vec![PathBuf::from("/var/crash")];
        if let Some(home) = home {
            if let Some(cache) = cache.filter(|path| Self::validate_cache_root(home, path).is_ok())
            {
                roots.push(cache.to_owned());
            }
            roots.extend(Self::dev_cache_roots(home).map(|(_, root)| root));
        }
        let trash = home.map(|home| home.join(".local/share/Trash"));
        let trash_files = trash.as_ref().map(|dir| dir.join("files"));
        if trash_selected {
            roots.extend(trash_files.clone());
        }

        let mut files = CleanResult {
            category_id: "files".to_string(),
            success_count: 0,
            failed_count: 0,
            freed_bytes: 0,
        };
        let mut skipped = 0;
        for path in paths {
            let path = Path::new(&path);
            let in_trash = trash.as_ref().filter(|dir| path.starts_with(dir));
            if in_trash.is_some_and(|dir| {
                !trash_selected || dir.is_symlink() || path.parent() != trash_files.as_deref()
            }) || !Self::is_safe_clean_path(path, &roots)
            {
                skipped += 1;
                continue;
            }
            match Self::remove_path_counting(path) {
                Ok(size) => {
                    files.freed_bytes = files.freed_bytes.saturating_add(size);
                    if let (Some(trash), Some(name)) = (in_trash, path.file_name()) {
                        if Self::remove_trash_info(trash, name).is_err() {
                            files.failed_count += 1;
                            continue;
                        }
                    }
                    files.success_count += 1;
                }
                Err(_) => files.failed_count += 1,
            }
        }

        let mut results = Vec::new();
        if files.success_count > 0 || files.failed_count > 0 || skipped == 0 {
            results.push(files);
        }
        // Keep validation skips separate from I/O failures in the existing IPC schema.
        if skipped > 0 {
            results.push(CleanResult {
                category_id: "skipped".to_string(),
                success_count: 0,
                failed_count: skipped,
                freed_bytes: 0,
            });
        }
        results
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;
    use tempfile::tempdir;

    #[test]
    fn test_calculate_dir_size() {
        let temp_dir = tempdir().unwrap();
        fs::write(temp_dir.path().join("test.txt"), b"1234567890").unwrap();
        let (count, bytes) = SystemCleaner::calculate_dir_size(temp_dir.path());
        assert_eq!(count, 1);
        assert_eq!(bytes, 10);
    }

    #[test]
    fn unsafe_clean_paths_are_rejected() {
        let temp = tempdir().unwrap();
        let home = temp.path();
        let outside = home.join("keep");
        fs::write(&outside, b"keep").unwrap();
        let paths = vec![outside.display().to_string(), "relative/path".to_string()];
        let results =
            SystemCleaner::clean_files(paths, Some(home), Some(&home.join(".cache")), false);
        assert_eq!(results.len(), 1);
        assert_eq!(results[0].category_id, "skipped");
        assert_eq!(results[0].failed_count, 2);
        assert_eq!(results[0].success_count, 0);
        assert_eq!(results[0].freed_bytes, 0);
        assert_eq!(fs::read(outside).unwrap(), b"keep");
    }

    #[test]
    fn rejects_unsafe_cache_settings_before_scan_or_vacuum() {
        let temp = tempdir().unwrap();
        let home = temp.path();
        for root in [
            home.to_owned(),
            home.join("Documents"),
            PathBuf::from("relative"),
            PathBuf::from("/"),
        ] {
            assert!(SystemCleaner::validate_cache_root(home, &root).is_err());
        }
        let cache = home.join(".cache");
        assert!(SystemCleaner::validate_cache_root(home, &cache).is_ok());
        symlink(home, &cache).unwrap();
        assert!(SystemCleaner::validate_cache_root(home, &cache).is_err());
    }

    #[test]
    fn misconfigured_cache_cannot_authorize_personal_files() {
        let temp = tempdir().unwrap();
        let home = temp.path().join("home");
        for root in [
            &home,
            &home.join("Documents"),
            temp.path(),
            &temp.path().join(".cache"),
        ] {
            fs::create_dir_all(root).unwrap();
            let keep = root.join("keep");
            fs::write(&keep, b"personal").unwrap();
            let paths = vec![keep.display().to_string()];
            let result = SystemCleaner::clean_files(paths, Some(&home), Some(root), false);
            assert!(keep.is_file());
            assert_eq!(result[0].category_id, "skipped");
        }
        let cache = home.join(".cache");
        fs::create_dir(&cache).unwrap();
        let file = cache.join("example");
        fs::write(&file, b"cache").unwrap();
        let paths = vec![file.display().to_string()];
        let result = SystemCleaner::clean_files(paths, Some(&home), Some(&cache), false);
        assert_eq!(result[0].success_count, 1);
        assert!(!file.exists());
    }

    #[test]
    fn symlinked_ancestors_are_excluded_from_scans_and_deletion() {
        let temp = tempdir().unwrap();
        let home = temp.path().join("home");
        let outside = temp.path().join("personal");
        fs::create_dir(&home).unwrap();
        fs::create_dir_all(outside.join("pip")).unwrap();
        fs::write(outside.join("pip/keep"), b"private").unwrap();
        symlink(&outside, home.join(".cache")).unwrap();
        let category = SystemCleaner::scan_dev_cache(&home);
        let paths = vec![home.join(".cache/pip/keep").display().to_string()];
        let result = SystemCleaner::clean_files(paths, Some(&home), None, false);
        assert!(outside.join("pip/keep").is_file());
        assert!(category.items.is_empty());
        assert_eq!(result[0].failed_count, 1);
    }

    #[test]
    fn developer_scan_cleans_children_and_reports_rejected_or_missing_paths() {
        let temp = tempdir().unwrap();
        let home = temp.path();
        let cargo = home.join(".cargo/registry/cache");
        let npm = home.join(".npm/_cacache");
        fs::create_dir_all(cargo.join("registry")).unwrap();
        fs::create_dir_all(&npm).unwrap();
        fs::write(cargo.join("registry/example.crate"), b"crate").unwrap();
        fs::write(npm.join("index"), b"npm").unwrap();
        let outside = home.join("keep");
        fs::write(&outside, b"keep").unwrap();
        symlink(&outside, npm.join("link")).unwrap();

        let category = SystemCleaner::scan_dev_cache(home);
        assert_eq!((category.file_count, category.total_bytes), (2, 8));
        let mut paths: Vec<_> = category.items.into_iter().map(|i| i.path).collect();
        assert_eq!(paths.len(), 2);
        for path in [&cargo, &npm, &npm.join("missing"), &npm.join("link")] {
            paths.push(path.display().to_string());
        }
        let results = SystemCleaner::clean_files(paths, Some(home), None, false);
        let files = results.iter().find(|r| r.category_id == "files").unwrap();
        assert_eq!(
            (files.success_count, files.failed_count, files.freed_bytes),
            (2, 0, 8)
        );
        let skipped = results.iter().find(|r| r.category_id == "skipped").unwrap();
        assert_eq!((skipped.success_count, skipped.failed_count), (0, 4));
        assert!(cargo.is_dir() && npm.is_dir() && outside.is_file());
        assert!(!cargo.join("registry").exists() && !npm.join("index").exists());
    }

    #[test]
    fn trash_requires_opt_in_and_only_removes_metadata_for_deleted_items() {
        let temp = tempdir().unwrap();
        let home = temp.path();
        let trash = home.join(".local/share/Trash");
        let files = trash.join("files");
        let info = trash.join("info");
        fs::create_dir_all(&files).unwrap();
        fs::create_dir_all(&info).unwrap();
        for name in ["photo.jpg", "gone"] {
            fs::write(files.join(name), b"data").unwrap();
            fs::write(info.join(format!("{name}.trashinfo")), b"info").unwrap();
        }
        let category = SystemCleaner::scan_trash(home);
        assert!(category.is_dangerous);
        let mut paths: Vec<_> = category.items.into_iter().map(|i| i.path).collect();
        let rejected = SystemCleaner::clean_files(paths.clone(), Some(home), None, false);
        assert_eq!(
            (rejected[0].success_count, rejected[0].failed_count),
            (0, 2)
        );
        assert!(files.join("photo.jpg").exists() && info.join("photo.jpg.trashinfo").exists());

        fs::remove_file(files.join("gone")).unwrap();
        paths.push(info.join("gone.trashinfo").display().to_string());
        let results = SystemCleaner::clean_files(paths, Some(home), None, true);
        assert_eq!(results.iter().map(|r| r.success_count).sum::<usize>(), 1);
        assert_eq!(results.iter().map(|r| r.failed_count).sum::<usize>(), 2);
        assert!(!files.join("photo.jpg").exists());
        assert!(!info.join("photo.jpg.trashinfo").exists());
        assert!(info.join("gone.trashinfo").is_file());
    }

    #[test]
    fn trash_metadata_failure_is_reported_without_following_info_symlink() {
        let temp = tempdir().unwrap();
        let home = temp.path();
        let trash = home.join(".local/share/Trash");
        fs::create_dir_all(trash.join("files")).unwrap();
        let file = trash.join("files/example");
        fs::write(&file, b"data").unwrap();
        let outside = home.join("example.trashinfo");
        fs::write(&outside, b"keep").unwrap();
        symlink(home, trash.join("info")).unwrap();

        let paths = vec![file.display().to_string()];
        let results = SystemCleaner::clean_files(paths, Some(home), None, true);
        assert!(outside.is_file());
        assert!(!file.exists());
        assert_eq!((results[0].success_count, results[0].failed_count), (0, 1));
    }

    #[test]
    fn journal_estimate_subtracts_binary_retention_target_without_underflow() {
        let usage = SystemCleaner::parse_journal_usage(
            "Archived and active journals take up 75.0M in the file system.",
        )
        .unwrap();
        let category = SystemCleaner::journal_category(usage).unwrap();
        assert_eq!(category.total_bytes, 25 * 1024 * 1024);
        assert_eq!(category.items[0].size_bytes, category.total_bytes);
        assert!(SystemCleaner::journal_category(50 * 1024 * 1024).is_none());
        assert!(SystemCleaner::journal_category(1024).is_none());
    }

    #[test]
    fn test_safety_guard_blocks_root() {
        for path in ["/", "/etc", "/home", "/tmp/../../etc"] {
            assert!(SystemCleaner::is_protected_path(Path::new(path)));
        }
    }
}
