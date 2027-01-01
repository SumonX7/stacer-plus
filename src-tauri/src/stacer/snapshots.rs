use stacer_plus_shared::{IpcError, SnapshotItem};
use std::collections::HashSet;
use std::process::Command;

pub struct SnapshotManager;

const SNAPPER_LIST_COLUMNS: &str =
    "config,subvolume,number,default,active,type,pre-number,date,user,used-space,cleanup,description,userdata,read-only";

fn parse_csv_records(csv: &str) -> Result<Vec<Vec<String>>, String> {
    let mut records = Vec::new();
    let mut row = Vec::new();
    let mut field = String::new();
    let mut in_quotes = false;
    let mut chars = csv.chars().peekable();
    while let Some(ch) = chars.next() {
        match ch {
            '"' if in_quotes && chars.peek() == Some(&'"') => {
                field.push('"');
                chars.next();
            }
            '"' => in_quotes = !in_quotes,
            ',' if !in_quotes => {
                row.push(std::mem::take(&mut field));
            }
            '\n' if !in_quotes => {
                row.push(std::mem::take(&mut field));
                if row.iter().any(|value| !value.trim().is_empty()) {
                    records.push(std::mem::take(&mut row));
                } else {
                    row.clear();
                }
            }
            '\r' if !in_quotes => {}
            _ => field.push(ch),
        }
    }
    if in_quotes {
        return Err("Snapper returned malformed CSV with an unterminated quoted field.".into());
    }
    if !field.is_empty() || !row.is_empty() {
        row.push(field);
        records.push(row);
    }
    Ok(records)
}

fn column_index(header: &[String], names: &[&str]) -> Result<usize, String> {
    let matches: Vec<usize> = header
        .iter()
        .enumerate()
        .filter_map(|(index, column)| {
            names
                .iter()
                .any(|name| column.trim().eq_ignore_ascii_case(name))
                .then_some(index)
        })
        .collect();
    match matches.as_slice() {
        [index] => Ok(*index),
        [] => Err(format!("Snapper did not return the {} column.", names[0])),
        _ => Err(format!(
            "Snapper returned an ambiguous {} column.",
            names[0]
        )),
    }
}

fn yes(value: Option<&String>) -> Option<bool> {
    match value?.trim().to_ascii_lowercase().as_str() {
        "yes" | "true" | "active" => Some(true),
        "no" | "false" => Some(false),
        _ => None,
    }
}

pub fn parse_snapshots_csv(csv: &str) -> Result<Vec<SnapshotItem>, String> {
    let records = parse_csv_records(csv)?;
    let Some(header) = records.first() else {
        return Err("Snapper returned no snapshot columns.".into());
    };
    let id = column_index(header, &["#", "number"])?;
    let config = column_index(header, &["config"])?;
    let subvolume = column_index(header, &["subvolume"])?;
    let active = column_index(header, &["active"])?;
    let default = column_index(header, &["default"])?;
    let read_only = column_index(header, &["read-only"])?;
    let type_idx = column_index(header, &["type"]).ok();
    let date = column_index(header, &["date"]).ok();
    let user = column_index(header, &["user"]).ok();
    let cleanup = column_index(header, &["cleanup"]).ok();
    let description = column_index(header, &["description"]).ok();
    let mut seen_ids = HashSet::new();
    let mut items = Vec::new();
    for row in records.iter().skip(1) {
        if row.len() != header.len() {
            return Err("Snapper returned an incomplete snapshot row.".into());
        }
        let id = row[id]
            .trim()
            .parse::<u32>()
            .map_err(|_| "Snapper returned an invalid snapshot number.")?;
        if !seen_ids.insert(id) {
            return Err("Snapper returned duplicate snapshot numbers.".into());
        }
        let is_active = yes(row.get(active)).ok_or("Snapper returned an unknown active status.")?;
        let is_default =
            yes(row.get(default)).ok_or("Snapper returned an unknown default status.")?;
        let is_read_only =
            yes(row.get(read_only)).ok_or("Snapper returned an unknown read-only status.")?;
        let is_root = row[subvolume].trim() == "/" && row[config].trim() == "root";
        let snapshot_type = type_idx
            .and_then(|idx| row.get(idx))
            .cloned()
            .unwrap_or_default();
        let can_rollback = is_root
            && !id.eq(&0)
            && !is_active
            && !is_default
            && is_read_only
            && date.is_some_and(|idx| !row[idx].trim().is_empty())
            && user.is_some_and(|idx| !row[idx].trim().is_empty())
            && matches!(
                snapshot_type.trim().to_ascii_lowercase().as_str(),
                "single" | "pre" | "post"
            );
        items.push(SnapshotItem {
            id,
            snapshot_type,
            date: date
                .and_then(|idx| row.get(idx))
                .cloned()
                .unwrap_or_default(),
            user: user
                .and_then(|idx| row.get(idx))
                .cloned()
                .unwrap_or_default(),
            cleanup: cleanup
                .and_then(|idx| row.get(idx))
                .cloned()
                .unwrap_or_default(),
            description: description
                .and_then(|idx| row.get(idx))
                .cloned()
                .unwrap_or_default(),
            is_active,
            is_default,
            can_rollback,
        });
    }
    items.sort_by(|a, b| b.id.cmp(&a.id));
    Ok(items)
}

pub fn validate_rollback(items: &[SnapshotItem], id: u32) -> Result<(), IpcError> {
    if items.iter().filter(|item| item.id == id).count() != 1 {
        return Err(IpcError::new(
            "invalid_snapshot",
            "The selected snapshot is no longer available.",
        ));
    }
    let item = &items.iter().find(|item| item.id == id).ok_or_else(|| {
        IpcError::new(
            "invalid_snapshot",
            "The selected snapshot is no longer available.",
        )
    })?;
    let valid_type = matches!(
        item.snapshot_type.trim().to_ascii_lowercase().as_str(),
        "single" | "pre" | "post"
    );
    if !item.can_rollback
        || item.is_active
        || item.is_default
        || item.id == 0
        || item.date.trim().is_empty()
        || item.user.trim().is_empty()
        || !valid_type
    {
        return Err(IpcError::new(
            "invalid_snapshot",
            "This snapshot is active, writable, incomplete, or is not a root snapshot.",
        ));
    }
    Ok(())
}

pub fn snapper_error(stderr: &str) -> IpcError {
    if stderr.to_ascii_lowercase().contains("permission")
        || stderr.to_ascii_lowercase().contains("accessdenied")
        || stderr.to_ascii_lowercase().contains("access denied")
        || stderr
            .to_ascii_lowercase()
            .contains("operation not permitted")
        || stderr.to_ascii_lowercase().contains("not authorized")
        || stderr.to_ascii_lowercase().contains("eacces")
    {
        IpcError::new(
            "snapshots_permission_denied",
            "Snapper could not access the root snapshot configuration.",
        )
        .with_detail(stderr.to_string())
    } else {
        IpcError::new("snapshots_unavailable", "Snapper could not list snapshots.")
            .with_detail(stderr.to_string())
    }
}

impl SnapshotManager {
    pub fn list() -> Result<Vec<SnapshotItem>, IpcError> {
        let output = Command::new("snapper")
            .args([
                "--config",
                "root",
                "--csvout",
                "list",
                "--columns",
                SNAPPER_LIST_COLUMNS,
            ])
            .env("LC_ALL", "C")
            .env("LANG", "C")
            .output()
            .map_err(|error| {
                if error.kind() == std::io::ErrorKind::NotFound {
                    IpcError::new(
                        "snapshots_unavailable",
                        "Snapper is not installed on this system.",
                    )
                } else {
                    IpcError::new(
                        "snapshots_unavailable",
                        format!("Could not run snapper: {error}"),
                    )
                }
            })?;
        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            return Err(snapper_error(stderr.trim()));
        }
        parse_snapshots_csv(&String::from_utf8_lossy(&output.stdout))
            .map_err(|message| IpcError::new("snapshots_unavailable", message))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const HEADER: &str =
        "number,config,subvolume,active,default,read-only,type,date,user,description\n";
    const RUNNING: &str = "8,root,/,yes,yes,no,single,2026-02-01,root,running\n";
    const TARGET: &str = "7,root,/,no,no,yes,pre,2026-01-01,root,before upgrade\n";

    #[test]
    fn parses_reordered_columns_and_produces_rollback_eligibility() {
        let csv = "description,read-only,user,date,type,default,active,subvolume,config,number\n\
before upgrade,yes,root,2026-01-01,pre,no,no,/,root,7\n";
        let items = parse_snapshots_csv(csv).unwrap();
        assert_eq!(items[0].id, 7);
        assert!(items[0].can_rollback);
    }

    #[test]
    fn only_a_valid_inactive_read_only_root_target_can_roll_back() {
        let items = parse_snapshots_csv(&format!("{HEADER}{RUNNING}{TARGET}")).unwrap();
        assert!(validate_rollback(&items, 7).is_ok());
        for id in [0, 8, 9, 10_000_000] {
            assert!(validate_rollback(&items, id).is_err());
        }
        for row in [
            TARGET.replace("7,", "0,"),
            TARGET.replace("root,/,", "other,/,"),
            TARGET.replace(",/,", ",/home,"),
            TARGET.replace("no,no,yes", "yes,no,yes"),
            TARGET.replace("no,no,yes", "no,yes,yes"),
            TARGET.replace("no,no,yes", "no,no,no"),
            TARGET.replace("pre", "unknown"),
            TARGET.replace("2026-01-01", ""),
        ] {
            let items = parse_snapshots_csv(&format!("{HEADER}{row}")).unwrap();
            assert!(validate_rollback(&items, 7).is_err());
        }
    }

    #[test]
    fn a_stale_eligibility_flag_cannot_authorize_the_current_snapshot() {
        let mut items = parse_snapshots_csv(&format!("{HEADER}{TARGET}")).unwrap();
        items[0].is_active = true;
        assert!(validate_rollback(&items, 7).is_err());
        items[0].is_active = false;
        items[0].is_default = true;
        assert!(validate_rollback(&items, 7).is_err());
    }

    #[test]
    fn missing_activity_flags_cannot_authorize_rollback() {
        let input = format!("{HEADER}{}", TARGET.replace("no,no,yes", ",,yes"));
        assert!(parse_snapshots_csv(&input).is_err());
    }

    #[test]
    fn malformed_or_ambiguous_rows_are_rejected() {
        for csv in [
            String::new(),
            format!("{HEADER}{TARGET}{TARGET}"),
            format!("{HEADER}7,root,/"),
        ] {
            assert!(parse_snapshots_csv(&csv).is_err());
        }
        let items = parse_snapshots_csv("number,snapshot,description\n5,yes,active\n");
        assert!(items.is_err());
    }

    #[test]
    fn permission_errors_are_distinct() {
        assert_eq!(
            snapper_error("Permission denied").code,
            "snapshots_permission_denied"
        );
        assert_eq!(
            snapper_error("Unknown config").code,
            "snapshots_unavailable"
        );
    }

    #[test]
    fn parses_quoted_commas_and_newlines() {
        let csv = format!(
            "{HEADER}15,root,/,no,no,yes,single,2026-01-01,root,\"note, \"\"quoted\"\"\nline 2\"\n"
        );
        let items = parse_snapshots_csv(&csv).unwrap();
        assert_eq!(items[0].description, "note, \"quoted\"\nline 2");
    }
}
