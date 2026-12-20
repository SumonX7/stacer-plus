use std::path::{Path, PathBuf};

use stacer_plus_shared::{ActivityEntry, IpcError};

const MAX_ENTRIES: usize = 100;
const MAX_LOG_LINES: usize = 400;

pub fn activity_file(app_data_dir: &Path) -> PathBuf {
    app_data_dir.join("activity.json")
}

pub fn load_from(app_data_dir: &Path) -> Vec<ActivityEntry> {
    let path = activity_file(app_data_dir);
    let Ok(content) = std::fs::read_to_string(&path) else {
        return Vec::new();
    };
    let mut entries: Vec<ActivityEntry> = serde_json::from_str(&content).unwrap_or_default();
    entries.truncate(MAX_ENTRIES);
    entries
}

pub fn save_to(
    app_data_dir: &Path,
    mut entry: ActivityEntry,
) -> Result<Vec<ActivityEntry>, IpcError> {
    trim_log(&mut entry.log);
    let mut entries = load_from(app_data_dir);
    entries.retain(|existing| existing.id != entry.id);
    entries.insert(0, entry);
    entries.truncate(MAX_ENTRIES);
    write_entries(app_data_dir, &entries)?;
    Ok(entries)
}

pub fn clear_in(app_data_dir: &Path) -> Result<(), IpcError> {
    write_entries(app_data_dir, &[])
}

fn write_entries(app_data_dir: &Path, entries: &[ActivityEntry]) -> Result<(), IpcError> {
    std::fs::create_dir_all(app_data_dir).map_err(|error| {
        IpcError::new(
            "activity_write_failed",
            "Stacer Plus could not open its data folder.",
        )
        .with_detail(error.to_string())
    })?;
    let path = activity_file(app_data_dir);
    static TEMP_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let seq = TEMP_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let temp_path = app_data_dir.join(format!("activity.json.tmp-{}-{seq}", std::process::id()));
    let json = serde_json::to_string_pretty(entries).map_err(|error| {
        IpcError::new("activity_write_failed", "Activity history could not be encoded.")
            .with_detail(error.to_string())
    })?;
    std::fs::write(&temp_path, json).map_err(|error| {
        IpcError::new(
            "activity_write_failed",
            "Activity history could not be saved.",
        )
        .with_detail(error.to_string())
    })?;
    std::fs::rename(&temp_path, &path).map_err(|error| {
        let _ = std::fs::remove_file(&temp_path);
        IpcError::new(
            "activity_write_failed",
            "Activity history could not be saved.",
        )
        .with_detail(error.to_string())
    })
}

pub fn trim_log(log: &mut Vec<String>) {
    if log.len() > MAX_LOG_LINES {
        let omitted = log.len() - MAX_LOG_LINES;
        log.drain(0..omitted);
        log.insert(0, format!("… {omitted} earlier lines omitted"));
    }
    for line in log.iter_mut() {
        if line.chars().count() > 2_000 {
            *line = line.chars().take(2_000).collect::<String>() + " …";
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use stacer_plus_shared::PackageSource;

    fn sample(id: &str) -> ActivityEntry {
        ActivityEntry {
            id: id.into(),
            timestamp_ms: 1_766_000_000_000,
            action: "uninstall".into(),
            target: "rpm:demo".into(),
            display_name: "Demo".into(),
            source: PackageSource::Rpm,
            success: true,
            exit_code: Some(0),
            summary: "Removed demo.".into(),
            log: vec!["ok".into()],
            duration_ms: 12,
        }
    }

    #[test]
    fn saves_newest_first_and_survives_reload() {
        let dir = tempfile::tempdir().unwrap();
        save_to(dir.path(), sample("first")).unwrap();
        save_to(dir.path(), sample("second")).unwrap();
        let loaded = load_from(dir.path());
        assert_eq!(loaded.len(), 2);
        assert_eq!(loaded[0].id, "second");
        assert_eq!(loaded[1].id, "first");
    }

    #[test]
    fn replaces_same_id_and_clears() {
        let dir = tempfile::tempdir().unwrap();
        save_to(dir.path(), sample("same")).unwrap();
        let mut replacement = sample("same");
        replacement.success = false;
        save_to(dir.path(), replacement).unwrap();
        let loaded = load_from(dir.path());
        assert_eq!(loaded.len(), 1);
        assert!(!loaded[0].success);
        clear_in(dir.path()).unwrap();
        assert!(load_from(dir.path()).is_empty());
    }

    #[test]
    fn trims_old_log_lines() {
        let mut log: Vec<String> = (0..450).map(|idx| format!("line {idx}")).collect();
        trim_log(&mut log);
        assert!(log.len() <= MAX_LOG_LINES + 1);
        assert!(log[0].contains("earlier lines omitted"));
        assert_eq!(log.last().unwrap(), "line 449");
    }

    #[test]
    fn ignores_corrupt_activity_file() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(activity_file(dir.path()), "not json").unwrap();
        assert!(load_from(dir.path()).is_empty());
    }
}
