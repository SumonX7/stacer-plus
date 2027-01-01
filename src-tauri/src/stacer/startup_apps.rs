use stacer_plus_shared::StartupAppItem;
use std::collections::HashSet;
use std::ffi::OsStr;
use std::fs;
use std::path::{Path, PathBuf};

pub struct StartupAppManager;

fn system_autostart_dirs(config_dirs: Option<&OsStr>) -> Vec<PathBuf> {
    let dirs = config_dirs
        .filter(|value| !value.is_empty())
        .unwrap_or(OsStr::new("/etc/xdg"));
    std::env::split_paths(dirs)
        .filter(|dir| dir.is_absolute())
        .map(|dir| dir.join("autostart"))
        .collect()
}

fn try_exec_available(exec: &str) -> bool {
    let path = Path::new(exec);
    if path.is_absolute() {
        return crate::util::is_executable(path);
    }
    !exec.contains('/')
        && std::env::var_os("PATH").is_some_and(|paths| {
            std::env::split_paths(&paths).any(|dir| crate::util::is_executable(&dir.join(exec)))
        })
}

impl StartupAppManager {
    fn parse_desktop_content(
        content: &str,
        path: &Path,
        is_system_wide: bool,
        desktops: &str,
    ) -> Option<StartupAppItem> {
        let matches_desktop = |list: &str| {
            desktops
                .split(':')
                .filter(|d| !d.is_empty())
                .any(|d| list.split(';').any(|entry| entry.trim() == d))
        };
        let mut name = String::new();
        let mut comment = String::new();
        let mut exec = String::new();
        let mut hidden = false;
        let mut gnome_enabled = true;
        let mut delay_seconds = 0;
        let mut in_desktop_entry = false;
        let mut saw_desktop_entry = false;

        for line in content.lines() {
            let trimmed = line.trim();
            if trimmed.starts_with('[') && trimmed.ends_with(']') {
                if saw_desktop_entry && in_desktop_entry {
                    break;
                }
                in_desktop_entry = trimmed == "[Desktop Entry]";
                if in_desktop_entry {
                    saw_desktop_entry = true;
                }
                continue;
            }
            if !in_desktop_entry {
                continue;
            }
            let Some((key, value)) = trimmed.split_once('=') else {
                continue;
            };
            let value = value.trim();
            match key.trim() {
                "Type" if value != "Application" => return None,
                "OnlyShowIn" if !matches_desktop(value) => return None,
                "NotShowIn" if matches_desktop(value) => return None,
                "TryExec" if !value.is_empty() && !try_exec_available(value) => return None,
                "Name" if name.is_empty() => name = value.to_string(),
                "Comment" if comment.is_empty() => comment = value.to_string(),
                "Exec" if exec.is_empty() => exec = value.to_string(),
                "Hidden" => hidden = value.eq_ignore_ascii_case("true"),
                "X-GNOME-Autostart-enabled" => gnome_enabled = !value.eq_ignore_ascii_case("false"),
                "X-GNOME-Autostart-Delay" => delay_seconds = value.parse().unwrap_or(0),
                _ => {}
            }
        }

        if !saw_desktop_entry {
            return None;
        }
        if name.is_empty() {
            name = path
                .file_stem()
                .map(|s| s.to_string_lossy().to_string())
                .unwrap_or_else(|| "Unknown".to_string());
        }

        let enabled = !hidden && gnome_enabled;

        Some(StartupAppItem {
            file_path: path.to_string_lossy().to_string(),
            name,
            comment,
            exec,
            enabled,
            is_system_wide,
            is_override: false,
            delay_seconds,
        })
    }

    fn parse_desktop_file(
        path: &Path,
        is_system_wide: bool,
        desktops: &str,
    ) -> Option<StartupAppItem> {
        let content = fs::read_to_string(path).ok()?;
        Self::parse_desktop_content(&content, path, is_system_wide, desktops)
    }

    /// Replaces or appends keys strictly within `[Desktop Entry]`, preserving
    /// any subsequent `[Desktop Action ...]` sections verbatim.
    fn update_desktop_entry_keys(content: &str, updates: &[(&str, Option<String>)]) -> String {
        let mut out: Vec<String> = Vec::new();
        let mut applied = vec![false; updates.len()];
        let mut in_desktop_entry = false;
        let mut saw_desktop_entry = false;
        let mut inserted_missing = false;

        let flush_missing = |out: &mut Vec<String>, applied: &mut [bool]| {
            for (idx, (key, value)) in updates.iter().enumerate() {
                if !applied[idx] {
                    if let Some(val) = value {
                        out.push(format!("{key}={val}"));
                    }
                    applied[idx] = true;
                }
            }
        };

        for line in content.lines() {
            let trimmed = line.trim();
            if trimmed.starts_with('[') && trimmed.ends_with(']') {
                if in_desktop_entry && !inserted_missing {
                    flush_missing(&mut out, &mut applied);
                    inserted_missing = true;
                }
                in_desktop_entry = trimmed == "[Desktop Entry]";
                if in_desktop_entry {
                    saw_desktop_entry = true;
                }
                out.push(line.to_string());
                continue;
            }
            if in_desktop_entry {
                if let Some((idx, (key, value))) = updates.iter().enumerate().find(|(_, (k, _))| {
                    trimmed
                        .split_once('=')
                        .is_some_and(|(key, _)| key.trim() == *k)
                }) {
                    if let Some(val) = value {
                        if !applied[idx] {
                            out.push(format!("{key}={val}"));
                            applied[idx] = true;
                        }
                    } else {
                        applied[idx] = true;
                    }
                    continue;
                }
            }
            out.push(line.to_string());
        }

        if !saw_desktop_entry {
            out.push("[Desktop Entry]".to_string());
            flush_missing(&mut out, &mut applied);
        } else if in_desktop_entry && !inserted_missing {
            flush_missing(&mut out, &mut applied);
        }

        out.join("\n") + "\n"
    }

    fn escape_value(value: &str) -> String {
        value
            .replace('\\', "\\\\")
            .replace('\n', "\\n")
            .replace('\r', "\\r")
            .replace('\t', "\\t")
            .trim()
            .to_string()
    }

    fn unique_target(user_autostart_dir: &Path, sanitized_name: &str) -> PathBuf {
        let base = if sanitized_name.is_empty() {
            "stacer-startup".to_string()
        } else {
            sanitized_name.to_lowercase()
        };
        let first = user_autostart_dir.join(format!("{base}.desktop"));
        if !first.exists() {
            return first;
        }
        for suffix in 2..10_000 {
            let candidate = user_autostart_dir.join(format!("{base}-{suffix}.desktop"));
            if !candidate.exists() {
                return candidate;
            }
        }
        user_autostart_dir.join(format!("{base}-{}.desktop", std::process::id()))
    }

    fn write_desktop_file(
        target_path: &Path,
        name: &str,
        exec: &str,
        comment: &str,
        delay_seconds: u32,
    ) -> Result<(), String> {
        let mut content = format!(
            "[Desktop Entry]\nType=Application\nName={}\nExec={}\nComment={}\nHidden=false\nX-GNOME-Autostart-enabled=true\n",
            Self::escape_value(name),
            Self::escape_value(exec),
            Self::escape_value(comment)
        );
        if delay_seconds > 0 {
            content.push_str(&format!("X-GNOME-Autostart-Delay={}\n", delay_seconds));
        }
        fs::write(target_path, content).map_err(|e| e.to_string())
    }

    pub fn list_apps() -> Vec<StartupAppItem> {
        let user = dirs::config_dir().map(|dir| dir.join("autostart"));
        let system = system_autostart_dirs(std::env::var_os("XDG_CONFIG_DIRS").as_deref());
        let desktops = std::env::var("XDG_CURRENT_DESKTOP").unwrap_or_default();
        Self::list_apps_in(user.as_deref(), &system, &desktops)
    }

    fn list_apps_in(
        user: Option<&Path>,
        system: &[PathBuf],
        desktops: &str,
    ) -> Vec<StartupAppItem> {
        let mut apps = Vec::new();
        let mut seen = HashSet::new();
        for dir in user.into_iter().chain(system.iter().map(PathBuf::as_path)) {
            let Ok(entries) = fs::read_dir(dir) else {
                continue;
            };
            for entry in entries.flatten() {
                let path = entry.path();
                // Even an excluded or hidden entry shadows lower-priority files.
                if path.extension() != Some(OsStr::new("desktop"))
                    || !seen.insert(entry.file_name())
                    || !path.is_file()
                {
                    continue;
                }
                if let Some(mut item) = Self::parse_desktop_file(&path, Some(dir) != user, desktops)
                {
                    if !item.is_system_wide {
                        // XDG shadowing depends on the filename, even for hidden entries.
                        item.is_override =
                            Self::has_system_entry(&entry.file_name(), system).unwrap_or(true);
                    }
                    apps.push(item);
                }
            }
        }

        apps.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
        apps
    }

    fn reject_escaping_symlink(path: &Path, root: &Path) -> Result<(), String> {
        match fs::symlink_metadata(path) {
            Ok(meta) if meta.file_type().is_symlink() => {
                let resolved = path
                    .canonicalize()
                    .map_err(|_| "Startup entry link is broken.".to_string())?;
                if resolved.parent() != Some(root) {
                    return Err("Startup entry links outside the autostart folder.".to_string());
                }
                Ok(())
            }
            _ => Ok(()),
        }
    }

    fn validate_desktop_path_in(
        file_path: &str,
        allow_system: bool,
        config_dir: &Path,
        system_dirs: &[PathBuf],
    ) -> Result<(PathBuf, bool), String> {
        if file_path.contains('\0') {
            return Err("Invalid startup entry path.".to_string());
        }
        let path = Path::new(file_path);
        let file_name = path
            .file_name()
            .and_then(|name| name.to_str())
            .filter(|name| name.ends_with(".desktop") && !name.starts_with('.'))
            .ok_or_else(|| "Startup entries must be .desktop files.".to_string())?;
        if !path.is_absolute()
            || path
                .components()
                .any(|component| matches!(component, std::path::Component::ParentDir))
        {
            return Err("Startup entries must live in the autostart folders.".to_string());
        }
        let parent = path
            .parent()
            .ok_or_else(|| "Invalid startup entry path.".to_string())?;
        let parent_canonical = parent
            .canonicalize()
            .map_err(|_| "Startup entry folder does not exist.".to_string())?;

        if system_dirs
            .iter()
            .any(|dir| dir.canonicalize().as_ref().ok() == Some(&parent_canonical))
        {
            if !allow_system {
                return Err(
                    "System-wide startup entries are read-only. Disable it instead.".to_string(),
                );
            }
            return Ok((parent_canonical.join(file_name), true));
        }

        let user_dir = if config_dir.exists() {
            config_dir.canonicalize().map_err(|e| e.to_string())?
        } else {
            config_dir.to_path_buf()
        };
        if parent_canonical != user_dir {
            return Err(
                "Startup entries can only be changed inside your autostart folder.".to_string(),
            );
        }
        let candidate = user_dir.join(file_name);
        Self::reject_escaping_symlink(&candidate, &user_dir)?;
        Ok((candidate, false))
    }

    fn validate_desktop_path(
        file_path: &str,
        allow_system: bool,
    ) -> Result<(PathBuf, bool), String> {
        let config_dir = dirs::config_dir()
            .ok_or_else(|| "Could not determine config dir".to_string())?
            .join("autostart");
        let system_dirs = system_autostart_dirs(std::env::var_os("XDG_CONFIG_DIRS").as_deref());
        Self::validate_desktop_path_in(file_path, allow_system, &config_dir, &system_dirs)
    }

    pub fn toggle_app(file_path: &str, enable: bool) -> Result<(), String> {
        let user_autostart_dir = dirs::config_dir()
            .ok_or_else(|| "Could not determine config dir".to_string())?
            .join("autostart");
        let system_dirs = system_autostart_dirs(std::env::var_os("XDG_CONFIG_DIRS").as_deref());
        Self::toggle_app_in(file_path, enable, &user_autostart_dir, &system_dirs)
    }

    fn toggle_app_in(
        file_path: &str,
        enable: bool,
        user_autostart_dir: &Path,
        system_dirs: &[PathBuf],
    ) -> Result<(), String> {
        let (path, is_system) =
            Self::validate_desktop_path_in(file_path, true, user_autostart_dir, system_dirs)?;

        if !user_autostart_dir.exists() {
            fs::create_dir_all(user_autostart_dir).map_err(|e| e.to_string())?;
        }
        let user_autostart_dir = user_autostart_dir
            .canonicalize()
            .map_err(|e| e.to_string())?;

        let target_file = if is_system {
            if system_dirs
                .iter()
                .any(|dir| dir.canonicalize().as_ref().ok() == Some(&user_autostart_dir))
            {
                return Err("Your autostart folder points to a system folder.".to_string());
            }
            // Copy system desktop file to user autostart to override cleanly without root
            let file_name = path
                .file_name()
                .ok_or_else(|| "Invalid file path".to_string())?;
            let candidate = user_autostart_dir.join(file_name);
            Self::reject_escaping_symlink(&candidate, &user_autostart_dir)?;
            candidate
        } else {
            path.clone()
        };

        let content = if target_file.exists() {
            fs::read_to_string(&target_file).map_err(|e| e.to_string())?
        } else {
            fs::read_to_string(&path).map_err(|e| e.to_string())?
        };

        let updated = Self::update_desktop_entry_keys(
            &content,
            &[
                (
                    "Hidden",
                    Some(if enable { "false" } else { "true" }.to_string()),
                ),
                (
                    "X-GNOME-Autostart-enabled",
                    Some(if enable { "true" } else { "false" }.to_string()),
                ),
            ],
        );

        fs::write(&target_file, updated).map_err(|e| e.to_string())?;

        Ok(())
    }

    pub fn add_app(
        name: &str,
        exec: &str,
        comment: &str,
        delay_seconds: u32,
    ) -> Result<(), String> {
        let user_autostart_dir = dirs::config_dir()
            .ok_or_else(|| "Could not determine config dir".to_string())?
            .join("autostart");

        if !user_autostart_dir.exists() {
            fs::create_dir_all(&user_autostart_dir).map_err(|e| e.to_string())?;
        }

        let sanitized_name: String = name
            .chars()
            .filter(|c| c.is_alphanumeric() || *c == '-' || *c == '_')
            .collect();

        let target_path = Self::unique_target(&user_autostart_dir, &sanitized_name);
        Self::write_desktop_file(&target_path, name, exec, comment, delay_seconds)
    }

    pub fn edit_app(edit: &stacer_plus_shared::StartupAppEdit) -> Result<(), String> {
        let (path, _) = Self::validate_desktop_path(&edit.file_path, false)?;
        let path = path.as_path();
        if !path.exists() {
            return Err("That startup entry no longer exists.".to_string());
        }
        if edit.name.trim().is_empty() || edit.exec.trim().is_empty() {
            return Err("Name and command are required.".to_string());
        }
        let content = fs::read_to_string(path).map_err(|e| e.to_string())?;
        let delay_update = (edit.delay_seconds > 0).then(|| edit.delay_seconds.to_string());
        let updated = Self::update_desktop_entry_keys(
            &content,
            &[
                ("Name", Some(Self::escape_value(&edit.name))),
                ("Exec", Some(Self::escape_value(&edit.exec))),
                ("Comment", Some(Self::escape_value(&edit.comment))),
                ("X-GNOME-Autostart-Delay", delay_update),
            ],
        );
        fs::write(path, updated).map_err(|e| e.to_string())
    }

    fn has_system_entry(name: &OsStr, system: &[PathBuf]) -> Result<bool, String> {
        for dir in system {
            match fs::symlink_metadata(dir.join(name)) {
                Ok(_) => return Ok(true),
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
                Err(error) => {
                    return Err(format!("Could not check the system startup entry: {error}"))
                }
            }
        }
        Ok(false)
    }

    pub fn delete_app(file_path: &str, restore_default: bool) -> Result<(), String> {
        let user = dirs::config_dir()
            .ok_or_else(|| "Could not determine config dir".to_string())?
            .join("autostart");
        let system = system_autostart_dirs(std::env::var_os("XDG_CONFIG_DIRS").as_deref());
        Self::delete_app_in(file_path, restore_default, &user, &system)
    }

    fn delete_app_in(
        file_path: &str,
        restore_default: bool,
        user: &Path,
        system: &[PathBuf],
    ) -> Result<(), String> {
        let (path, _) = Self::validate_desktop_path_in(file_path, false, user, system)?;
        let name = path.file_name().ok_or("Invalid startup entry path.")?;
        if Self::has_system_entry(name, system)? != restore_default {
            return Err(
                "The system startup entry has changed. Refresh Startup Apps and review it again."
                    .into(),
            );
        }
        fs::remove_file(path).map_err(|error| error.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn config_dirs_use_xdg_order_and_ignore_relative_paths() {
        let default = [PathBuf::from("/etc/xdg/autostart")];
        assert_eq!(system_autostart_dirs(None), default);
        assert_eq!(system_autostart_dirs(Some(OsStr::new(""))), default);
        assert_eq!(
            system_autostart_dirs(Some(OsStr::new("/opt/xdg:relative::/usr/etc/xdg"))),
            [
                PathBuf::from("/opt/xdg/autostart"),
                PathBuf::from("/usr/etc/xdg/autostart")
            ]
        );
    }

    #[test]
    fn filename_priority_precedes_desktop_filtering_and_hidden_overrides() {
        let root = tempfile::tempdir().unwrap();
        let user = root.path().join("user/autostart");
        let first = root.path().join("site/autostart");
        let second = root.path().join("vendor/autostart");
        for dir in [&user, &first, &second] {
            fs::create_dir_all(dir).unwrap();
        }
        let write = |dir: &Path, file: &str, name: &str, rules: &str| {
            fs::write(
                dir.join(file),
                format!("[Desktop Entry]\nType=Application\nName={name}\nExec=demo\n{rules}\n"),
            )
            .unwrap();
        };
        write(&user, "a.desktop", "User", "Hidden=true");
        write(&first, "a.desktop", "Shadowed", "");
        write(&first, "b.desktop", "Excluded", "NotShowIn=KDE;GNOME;");
        write(&second, "b.desktop", "Shadowed", "");
        write(&first, "c.desktop", "Site", "OnlyShowIn=GNOME;KDE;");
        write(&second, "c.desktop", "Shadowed", "");
        write(&second, "d.desktop", "Vendor", "NotShowIn=GNOME-Classic;");
        write(&second, "e.desktop", "Wrong desktop", "OnlyShowIn=KDE;");
        write(
            &second,
            "f.desktop",
            "Missing command",
            "TryExec=/nonexistent/stacer-missing",
        );
        let apps = StartupAppManager::list_apps_in(Some(&user), &[first, second], "ubuntu:GNOME");
        let rows: Vec<_> = apps
            .iter()
            .map(|app| (app.name.as_str(), app.enabled, app.is_system_wide))
            .collect();
        assert_eq!(
            rows,
            [
                ("Site", true, true),
                ("User", false, false),
                ("Vendor", true, true)
            ]
        );
    }

    #[test]
    fn removal_must_match_current_override_even_for_an_excluded_system_file() {
        let temp = tempfile::tempdir().unwrap();
        let user = temp.path().join("user");
        let dirs = [temp.path().join("site"), temp.path().join("vendor")];
        fs::create_dir(&user).unwrap();
        fs::create_dir(&dirs[1]).unwrap();
        let custom = user.join("demo.desktop");
        let system = dirs[1].join("demo.desktop");
        let path = custom.to_str().unwrap();
        fs::write(&custom, "[Desktop Entry]\nHidden=true\n").unwrap();
        assert!(!StartupAppManager::list_apps_in(Some(&user), &dirs, "GNOME")[0].is_override);
        fs::write(&system, "[Desktop Entry]\nOnlyShowIn=KDE;\n").unwrap();
        assert!(StartupAppManager::list_apps_in(Some(&user), &dirs, "GNOME")[0].is_override);
        assert!(StartupAppManager::delete_app_in(path, false, &user, &dirs).is_err());
        assert!(custom.exists());
        StartupAppManager::delete_app_in(path, true, &user, &dirs).unwrap();
        assert!(!custom.exists() && system.is_file());
        fs::write(&custom, "[Desktop Entry]\nName=Demo\n").unwrap();
        fs::remove_file(system).unwrap();
        assert!(StartupAppManager::delete_app_in(path, true, &user, &dirs).is_err());
        assert!(custom.is_file());
        StartupAppManager::delete_app_in(path, false, &user, &dirs).unwrap();
        assert!(!custom.exists());
    }

    #[test]
    fn vendor_toggle_only_changes_the_user_override() {
        let root = tempfile::tempdir().unwrap();
        let user = root.path().join("user/autostart");
        let dirs = [
            root.path().join("site/autostart"),
            root.path().join("vendor/autostart"),
        ];
        fs::create_dir_all(&dirs[1]).unwrap();
        let vendor = dirs[1].join("test.desktop");
        let content = "[Desktop Entry]\nName=Example\nExec=demo\nOnlyShowIn=GNOME;\n";
        fs::write(&vendor, content).unwrap();
        let filename = vendor.to_str().unwrap();
        assert!(
            StartupAppManager::validate_desktop_path_in(filename, false, &user, &dirs).is_err()
        );
        StartupAppManager::toggle_app_in(filename, false, &user, &dirs).unwrap();
        let apps = StartupAppManager::list_apps_in(Some(&user), &dirs, "GNOME");
        assert_eq!(apps.len(), 1);
        assert!(!apps[0].enabled);
        assert!(!apps[0].is_system_wide);
        StartupAppManager::toggle_app_in(&apps[0].file_path, true, &user, &dirs).unwrap();
        assert!(StartupAppManager::list_apps_in(Some(&user), &dirs, "GNOME")[0].enabled);
        assert!(StartupAppManager::list_apps_in(Some(&user), &dirs, "KDE").is_empty());
        assert_eq!(fs::read_to_string(vendor).unwrap(), content);
    }

    #[test]
    fn test_parse_desktop_file() {
        let temp_dir = std::env::temp_dir();
        let test_file = temp_dir.join("puku_test_app.desktop");

        let mut file = fs::File::create(&test_file).expect("create test file");
        writeln!(file, "[Desktop Entry]").unwrap();
        writeln!(file, "Type=Application").unwrap();
        writeln!(file, "Name=Puku Test").unwrap();
        writeln!(file, "Exec=/usr/bin/puku-test --opt").unwrap();
        writeln!(file, "Comment=Unit test desktop file").unwrap();
        writeln!(file, "Hidden=false").unwrap();
        writeln!(file, "X-GNOME-Autostart-enabled=true").unwrap();

        let item = StartupAppManager::parse_desktop_file(&test_file, false, "GNOME")
            .expect("parse failed");
        assert_eq!(item.name, "Puku Test");
        assert_eq!(item.exec, "/usr/bin/puku-test --opt");
        assert_eq!(item.comment, "Unit test desktop file");
        assert!(item.enabled);

        let _ = fs::remove_file(&test_file);
    }

    fn temp_dir(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("stacer-plus-test-{}-{}", name, std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn startup_paths_outside_autostart_are_rejected() {
        let root = temp_dir("paths");
        let user_dir = root.join("config/autostart");
        let system_dir = root.join("etc/xdg/autostart");
        let system_dirs = std::slice::from_ref(&system_dir);
        fs::create_dir_all(&user_dir).unwrap();
        fs::create_dir_all(&system_dir).unwrap();

        let outside = root.join("bashrc.desktop");
        fs::write(&outside, "secret").unwrap();
        let outside_str = outside.to_string_lossy().to_string();
        assert!(StartupAppManager::validate_desktop_path_in(
            &outside_str,
            false,
            &user_dir,
            system_dirs
        )
        .is_err());
        assert!(StartupAppManager::delete_app(&outside_str, false).is_err());

        let bashrc = root.join("config/bashrc");
        fs::write(&bashrc, "x").unwrap();
        assert!(StartupAppManager::validate_desktop_path_in(
            &bashrc.to_string_lossy(),
            false,
            &user_dir,
            system_dirs
        )
        .is_err());

        let traversal = format!("{}/../bashrc.desktop", user_dir.to_string_lossy());
        assert!(StartupAppManager::validate_desktop_path_in(
            &traversal,
            false,
            &user_dir,
            system_dirs
        )
        .is_err());

        let sibling = root.join("etc/xdg/autostart-evil");
        fs::create_dir_all(&sibling).unwrap();
        let evil = sibling.join("evil.desktop");
        fs::write(&evil, "x").unwrap();
        assert!(StartupAppManager::validate_desktop_path_in(
            &evil.to_string_lossy(),
            true,
            &user_dir,
            system_dirs
        )
        .is_err());

        let sys_file = system_dir.join("app.desktop");
        fs::write(&sys_file, "[Desktop Entry]\n").unwrap();
        let sys_str = sys_file.to_string_lossy().to_string();
        assert!(StartupAppManager::validate_desktop_path_in(
            &sys_str,
            false,
            &user_dir,
            system_dirs
        )
        .is_err());
        let (resolved, is_system) =
            StartupAppManager::validate_desktop_path_in(&sys_str, true, &user_dir, system_dirs)
                .unwrap();
        assert!(is_system);
        assert_eq!(resolved, sys_file.canonicalize().unwrap());

        let user_file = user_dir.join("app.desktop");
        fs::write(&user_file, "[Desktop Entry]\n").unwrap();
        let (resolved, is_system) = StartupAppManager::validate_desktop_path_in(
            &user_file.to_string_lossy(),
            false,
            &user_dir,
            system_dirs,
        )
        .unwrap();
        assert!(!is_system);
        assert_eq!(resolved, user_file.canonicalize().unwrap());

        let _ = fs::remove_dir_all(&root);
    }

    #[cfg(unix)]
    #[test]
    fn symlink_escaping_autostart_is_rejected() {
        use std::os::unix::fs::symlink;
        let root = temp_dir("symlink");
        let user_dir = root.join("config/autostart");
        let system_dir = root.join("etc/xdg/autostart");
        fs::create_dir_all(&user_dir).unwrap();
        fs::create_dir_all(&system_dir).unwrap();
        let secret = root.join("bashrc");
        fs::write(&secret, "original").unwrap();
        let link = user_dir.join("evil.desktop");
        symlink(&secret, &link).unwrap();

        assert!(StartupAppManager::validate_desktop_path_in(
            &link.to_string_lossy(),
            false,
            &user_dir,
            &[system_dir]
        )
        .is_err());

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn desktop_parser_and_updater_stay_inside_desktop_entry_section() {
        let content = "[Desktop Entry]\nType=Application\nName=Main App\nExec=/usr/bin/main\n\n[Desktop Action alt]\nName=Alt Action\nHidden=true\nExec=/usr/bin/alt\n";
        let item = StartupAppManager::parse_desktop_content(
            content,
            Path::new("/tmp/main.desktop"),
            false,
            "GNOME",
        )
        .unwrap();
        assert_eq!(item.name, "Main App");
        assert_eq!(item.exec, "/usr/bin/main");
        assert!(item.enabled);

        let updated = StartupAppManager::update_desktop_entry_keys(
            content,
            &[
                ("Hidden", Some("true".to_string())),
                ("X-GNOME-Autostart-enabled", Some("false".to_string())),
            ],
        );
        let parsed_after = StartupAppManager::parse_desktop_content(
            &updated,
            Path::new("/tmp/main.desktop"),
            false,
            "GNOME",
        )
        .unwrap();
        assert!(!parsed_after.enabled);
        let action_pos = updated.find("[Desktop Action alt]").unwrap();
        let hidden_pos = updated.find("Hidden=true").unwrap();
        assert!(hidden_pos < action_pos);
        assert!(updated[action_pos..].contains("Name=Alt Action"));
        assert!(updated[action_pos..].contains("Exec=/usr/bin/alt"));
    }
}
