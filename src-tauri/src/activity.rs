use std::path::{Path, PathBuf};

use stacer_plus_shared::{ActivityEntry, IpcError};

const MAX_ENTRIES: usize = 100;
const MAX_LOG_LINES: usize = 400;

pub fn activity_file(app_data_dir: &Path) -> PathBuf {
    app_data_dir.join("activity.json")
}

pub fn load_from(app_data_dir: &Path) -> Result<Vec<ActivityEntry>, IpcError> {
    let path = activity_file(app_data_dir);
    let content = match std::fs::read_to_string(&path) {
        Ok(content) => content,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound && !path.is_symlink() => {
            return Ok(Vec::new());
        }
        Err(error) => {
            return Err(IpcError::new(
                "activity_read_failed",
                "Could not read activity.json. History was left unchanged.",
            )
            .with_detail(error.to_string()));
        }
    };
    let mut entries: Vec<ActivityEntry> = serde_json::from_str(&content).map_err(|error| {
        IpcError::new(
            "activity_invalid",
            "Invalid activity.json. History was left unchanged.",
        )
        .with_detail(error.to_string())
    })?;
    entries.truncate(MAX_ENTRIES);
    Ok(entries)
}

pub fn save_to(app_data_dir: &Path, entry: ActivityEntry) -> Result<Vec<ActivityEntry>, IpcError> {
    let mut entries = load_from(app_data_dir)?;
    entries.retain(|existing| existing.id != entry.id);
    entries.insert(0, entry);
    entries.truncate(MAX_ENTRIES);
    write_entries(app_data_dir, &entries)?;
    Ok(entries)
}

pub fn clear_in(app_data_dir: &Path) -> Result<(), IpcError> {
    load_from(app_data_dir)?;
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
        IpcError::new(
            "activity_write_failed",
            "Activity history could not be encoded.",
        )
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
        let omitted = log.len() - MAX_LOG_LINES + 1; // Reserve a line for the marker.
        log.drain(0..omitted);
        log.insert(0, format!("… {omitted} earlier lines omitted"));
    }
    for line in log.iter_mut() {
        if line.chars().count() > 2_000 {
            *line = line.chars().take(1_998).collect::<String>() + " …";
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
        let loaded = load_from(dir.path()).unwrap();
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
        let loaded = load_from(dir.path()).unwrap();
        assert_eq!(loaded.len(), 1);
        assert!(!loaded[0].success);
        clear_in(dir.path()).unwrap();
        assert!(load_from(dir.path()).unwrap().is_empty());
    }

    #[test]
    fn trims_old_log_lines() {
        let mut log: Vec<String> = (0..450).map(|idx| format!("line {idx}")).collect();
        log[448] = "界".repeat(2_500);
        trim_log(&mut log);
        let trimmed = log.clone();
        trim_log(&mut log);
        assert_eq!(log[0], trimmed[0]);
        assert_eq!(log, trimmed);
        assert_eq!(log.len(), MAX_LOG_LINES);
        assert_eq!(log[0], "… 51 earlier lines omitted");
        assert_eq!(log[398].chars().count(), 2_000);
        assert_eq!(log.last().unwrap(), "line 449");
    }

    #[test]
    fn preserves_unreadable_or_invalid_history_on_save_and_clear() {
        let dir = tempfile::tempdir().unwrap();
        let path = activity_file(dir.path());
        for original in [b"not json".as_slice(), b"\xff", b"", b"[{}]"] {
            std::fs::write(&path, original).unwrap();
            assert!(load_from(dir.path()).is_err());
            assert!(save_to(dir.path(), sample("new")).is_err());
            assert!(clear_in(dir.path()).is_err());
            assert_eq!(std::fs::read(&path).unwrap(), original);
        }
    }
}
