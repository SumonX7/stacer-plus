use stacer_plus_shared::{CleanCategoryScan, CleanFileItem, CleanResult};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use walkdir::WalkDir;

pub struct SystemCleaner;

impl SystemCleaner {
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

    pub fn scan_categories() -> Vec<CleanCategoryScan> {
        let mut categories = Vec::new();

        // 1. User Application Cache (~/.cache)
        let pip_cache_dir = dirs::home_dir().map(|home| home.join(".cache/pip"));
        if let Some(cache_dir) = dirs::cache_dir() {
            let mut items = Vec::new();
            let mut total_bytes = 0;
            let mut file_count = 0;

            if let Ok(entries) = fs::read_dir(&cache_dir) {
                for entry in entries.filter_map(|e| e.ok()) {
                    let path = entry.path();
                    // Pip cache is reported in the dedicated Developer Build Caches category.
                    if pip_cache_dir.as_deref() == Some(path.as_path()) {
                        continue;
                    }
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
                    if bytes > 0 {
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
            }

            // sort descending by size
            items.sort_by(|a, b| b.size_bytes.cmp(&a.size_bytes));

            categories.push(CleanCategoryScan {
                id: "user_cache".to_string(),
                name: "Application Caches".to_string(),
                description: "Temporary data and cached assets from installed applications (~/.cache)".to_string(),
                file_count,
                total_bytes,
                items,
                is_dangerous: false,
            });
        }

        // 2. Trash Bin (~/.local/share/Trash)
        if let Some(home) = dirs::home_dir() {
            let trash_files = home.join(".local/share/Trash/files");
            let mut items = Vec::new();
            let mut total_bytes = 0;
            let mut file_count = 0;

            if trash_files.exists() {
                if let Ok(entries) = fs::read_dir(&trash_files) {
                    for entry in entries.filter_map(|e| e.ok()) {
                        let path = entry.path();
                        let Ok(meta) = fs::symlink_metadata(&path) else {
                            continue;
                        };
                        let is_dir = !meta.file_type().is_symlink() && meta.is_dir();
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
            }

            items.sort_by(|a, b| b.size_bytes.cmp(&a.size_bytes));

            categories.push(CleanCategoryScan {
                id: "trash".to_string(),
                name: "Trash Bin".to_string(),
                description: "Files and folders moved to user trash".to_string(),
                file_count,
                total_bytes,
                items,
                is_dangerous: false,
            });
        }

        // 3. Developer Caches (Cargo, NPM, Pip)
        if let Some(home) = dirs::home_dir() {
            let dev_paths = vec![
                ("Cargo Cache", home.join(".cargo/registry/cache")),
                ("NPM Cache", home.join(".npm/_cacache")),
                ("Pip Cache", home.join(".cache/pip")),
            ];

            let mut items = Vec::new();
            let mut total_bytes = 0;
            let mut file_count = 0;

            for (name, path) in dev_paths {
                if path.exists() {
                    let (count, bytes) = Self::calculate_dir_size(&path);
                    if bytes > 0 {
                        file_count += count;
                        total_bytes += bytes;
                        items.push(CleanFileItem {
                            path: path.to_string_lossy().to_string(),
                            name: name.to_string(),
                            size_bytes: bytes,
                            is_directory: true,
                        });
                    }
                }
            }

            categories.push(CleanCategoryScan {
                id: "dev_cache".to_string(),
                name: "Developer Build Caches".to_string(),
                description: "Cargo, npm, and pip package download and compile caches".to_string(),
                file_count,
                total_bytes,
                items,
                is_dangerous: false,
            });
        }

        // 4. System Crash Reports (/var/crash)
        let crash_dir = PathBuf::from("/var/crash");
        if crash_dir.exists() {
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
        let (journal_bytes, journal_desc) = Self::journal_disk_usage_info();

        if journal_bytes > 0 {
            categories.push(CleanCategoryScan {
                id: "journal_logs".to_string(),
                name: "Systemd Journal Logs".to_string(),
                description: journal_desc,
                file_count: 1,
                total_bytes: journal_bytes,
                items: vec![CleanFileItem {
                    path: "journalctl".to_string(),
                    name: "Archived Journal Logs (Vacuum to 50M)".to_string(),
                    size_bytes: journal_bytes.saturating_sub(50 * 1024 * 1024),
                    is_directory: false,
                }],
                is_dangerous: false,
            });
        }

        categories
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
            "/", "/etc", "/usr", "/bin", "/sbin", "/lib", "/lib64", "/opt", "/boot",
            "/home", "/root", "/var", "/proc", "/sys", "/dev", "/run", "/tmp",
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

    fn journal_disk_usage_info() -> (u64, String) {
        let fallback = "Systemd binary journal log archives".to_string();
        let output = Command::new("journalctl")
            .arg("--disk-usage")
            .env("LC_ALL", "C")
            .env("LANG", "C")
            .output();
        let Ok(output) = output else {
            return (0, fallback);
        };
        if !output.status.success() {
            return (0, fallback);
        }
        let stdout = String::from_utf8_lossy(&output.stdout);
        let desc = stdout.trim().to_string();
        let bytes = stdout
            .find("take up ")
            .and_then(|marker| stdout[marker + 8..].split_whitespace().next())
            .map(crate::util::parse_size_to_bytes)
            .unwrap_or(0);
        (bytes, if desc.is_empty() { fallback } else { desc })
    }

    fn journal_disk_usage() -> Option<u64> {
        let (bytes, _) = Self::journal_disk_usage_info();
        (bytes > 0).then_some(bytes)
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

    pub fn clean_items(paths: Vec<String>, category_ids: Vec<String>) -> Vec<CleanResult> {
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

        // Clean user files/directories
        let mut freed_bytes: u64 = 0;
        let mut success_count = 0;
        let mut failed_count = 0;
        let had_paths = !paths.is_empty();

        for path_str in paths {
            let p = Path::new(&path_str);
            if !p.exists() {
                continue;
            }

            // Safety guard: normalize first so "/usr/" and "/usr/.." cannot bypass it.
            if Self::is_protected_path(p) {
                failed_count += 1;
                continue;
            }

            match Self::remove_path_counting(p) {
                Ok(size) => {
                    success_count += 1;
                    freed_bytes = freed_bytes.saturating_add(size);
                }
                Err(_) => {
                    failed_count += 1;
                }
            }
        }

        if had_paths || results.is_empty() {
            results.push(CleanResult {
                category_id: "files".to_string(),
                success_count,
                failed_count,
                freed_bytes,
            });
        }

        results
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn test_calculate_dir_size() {
        let temp_dir = std::env::temp_dir().join("puku_clean_test");
        let _ = fs::create_dir_all(&temp_dir);

        let test_file = temp_dir.join("test.txt");
        let mut f = fs::File::create(&test_file).unwrap();
        f.write_all(b"1234567890").unwrap();

        let (count, bytes) = SystemCleaner::calculate_dir_size(&temp_dir);
        assert_eq!(count, 1);
        assert_eq!(bytes, 10);

        let _ = fs::remove_dir_all(&temp_dir);
    }

    #[test]
    fn test_safety_guard_blocks_root() {
        let res = SystemCleaner::clean_items(vec!["/".to_string(), "/etc".to_string()], vec![]);
        assert_eq!(res.len(), 1);
        assert_eq!(res[0].failed_count, 2);
        assert_eq!(res[0].success_count, 0);
    }
}
