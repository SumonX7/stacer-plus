use stacer_plus_shared::SnapshotItem;
use std::process::Command;

pub struct SnapshotManager;

fn parse_csv_line(line: &str) -> Vec<String> {
    let mut fields = Vec::new();
    let mut current = String::new();
    let mut chars = line.chars().peekable();
    let mut in_quotes = false;
    while let Some(ch) = chars.next() {
        match ch {
            '"' if in_quotes && chars.peek() == Some(&'"') => {
                current.push('"');
                chars.next();
            }
            '"' => in_quotes = !in_quotes,
            ',' if !in_quotes => {
                fields.push(current.trim().to_string());
                current.clear();
            }
            _ => current.push(ch),
        }
    }
    fields.push(current.trim().to_string());
    fields
}

pub fn parse_snapshots_csv(csv: &str) -> Vec<SnapshotItem> {
    let mut items = Vec::new();
    let mut id_idx = 4usize;
    let mut type_idx = 3usize;
    let mut active_idx = 2usize;
    let mut date_idx = 6usize;
    let mut user_idx = 7usize;
    let mut cleanup_idx = 8usize;
    let mut desc_idx = 9usize;
    let mut saw_header = false;

    for line in csv.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let fields = parse_csv_line(trimmed);
        if !saw_header && fields.first().is_some_and(|v| v.eq_ignore_ascii_case("config")) {
            saw_header = true;
            for (idx, col) in fields.iter().enumerate() {
                match col.to_ascii_lowercase().as_str() {
                    "#" | "number" => id_idx = idx,
                    "type" => type_idx = idx,
                    "active" | "snapshot" => active_idx = idx,
                    "date" => date_idx = idx,
                    "user" => user_idx = idx,
                    "cleanup" => cleanup_idx = idx,
                    "description" => desc_idx = idx,
                    _ => {}
                }
            }
            continue;
        }
        if fields.len() <= id_idx {
            continue;
        }
        let Ok(id) = fields[id_idx].parse::<u32>() else {
            continue;
        };
        let description = fields.get(desc_idx).cloned().unwrap_or_default();
        let active_field = fields.get(active_idx).map(String::as_str).unwrap_or("");
        let is_active = active_field.eq_ignore_ascii_case("active")
            || active_field.eq_ignore_ascii_case("yes")
            || active_field.eq_ignore_ascii_case("true");
        items.push(SnapshotItem {
            id,
            snapshot_type: fields.get(type_idx).cloned().unwrap_or_default(),
            date: fields.get(date_idx).cloned().unwrap_or_default(),
            user: fields.get(user_idx).cloned().unwrap_or_default(),
            cleanup: fields.get(cleanup_idx).cloned().unwrap_or_default(),
            description,
            is_active,
        });
    }
    items.sort_by(|a, b| b.id.cmp(&a.id));
    items
}

impl SnapshotManager {
    pub fn list() -> Result<Vec<SnapshotItem>, String> {
        let output = Command::new("snapper")
            .args(["--csvout", "list"])
            .env("LC_ALL", "C")
            .env("LANG", "C")
            .output()
            .map_err(|error| {
                if error.kind() == std::io::ErrorKind::NotFound {
                    "Snapper is not installed on this system.".to_string()
                } else {
                    format!("Could not run snapper: {error}")
                }
            })?;
        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            return Err(if stderr.trim().is_empty() {
                "Snapper could not list snapshots. Root access or a btrfs root may be required."
                    .to_string()
            } else {
                stderr.trim().to_string()
            });
        }
        Ok(parse_snapshots_csv(&String::from_utf8_lossy(&output.stdout)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_snapper_csv_and_sorts_newest_first() {
        let csv = "Config,Subvolume,Snapshot,Type,#,Pre #,Date,User,Cleanup,Description,Userdata\n\
\"root\",\"/\",\"single\",\"single\",\"12\",\"\",\"2026-12-18 10:00:00\",\"root\",\"number\",\"before update\",\"\"\n\
\"root\",\"/\",\"single\",\"single\",\"8\",\"\",\"2026-12-01 09:00:00\",\"root\",\"\",\"manual, baseline\",\"\"\n";
        let items = parse_snapshots_csv(csv);
        assert_eq!(items.len(), 2);
        assert_eq!(items[0].id, 12);
        assert_eq!(items[1].description, "manual, baseline");
    }

    #[test]
    fn description_containing_active_does_not_mark_snapshot_active() {
        let csv = "config,subvolume,number,default,active,date,user,used-space,cleanup,description,userdata\n\
root,/,10,no,no,2026-12-18 10:00:00,root,1 MiB,number,before active directory setup,\n\
root,/,11,yes,yes,2026-12-19 10:00:00,root,2 MiB,number,current system,\n";
        let items = parse_snapshots_csv(csv);
        assert_eq!(items.len(), 2);
        assert_eq!(items[0].id, 11);
        assert!(items[0].is_active);
        assert_eq!(items[1].id, 10);
        assert!(!items[1].is_active);
    }
}
