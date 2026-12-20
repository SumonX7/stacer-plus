use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::time::{SystemTime, UNIX_EPOCH};

use std::os::unix::fs::PermissionsExt;

pub fn is_executable(path: &Path) -> bool {
    path.metadata()
        .map(|meta| meta.is_file() && meta.permissions().mode() & 0o111 != 0)
        .unwrap_or(false)
}

pub fn find_program(name: &str) -> Option<PathBuf> {
    if name.contains('/') {
        let path = PathBuf::from(name);
        return is_executable(&path).then_some(path);
    }

    let mut dirs: Vec<PathBuf> = std::env::var_os("PATH")
        .map(|paths| std::env::split_paths(&paths).collect())
        .unwrap_or_default();
    for dir in ["/usr/bin", "/usr/local/bin", "/usr/sbin", "/sbin", "/bin"] {
        let path = PathBuf::from(dir);
        if !dirs.contains(&path) {
            dirs.push(path);
        }
    }

    dirs.into_iter()
        .map(|dir| dir.join(name))
        .find(|candidate| is_executable(candidate))
}

pub fn run_program(program: &Path, args: &[&str]) -> std::io::Result<Output> {
    Command::new(program)
        .args(args)
        .env("LC_ALL", "C")
        .env("LANG", "C")
        .stdin(Stdio::null())
        .output()
}

pub fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as i64
}

/// Parses the human-readable sizes printed by Flatpak and Snap (for example `1.2 GB`).
pub fn parse_size_to_bytes(input: &str) -> u64 {
    let cleaned = input.trim();
    if cleaned.is_empty() || cleaned == "-" {
        return 0;
    }
    let number_end = cleaned
        .char_indices()
        .take_while(|(_, ch)| ch.is_ascii_digit() || *ch == '.' || *ch == ',')
        .last()
        .map(|(idx, ch)| idx + ch.len_utf8())
        .unwrap_or(0);
    if number_end == 0 {
        return 0;
    }
    let raw_number = &cleaned[..number_end];
    let number: f64 = match raw_number.replace(',', "").parse() {
        Ok(value) => value,
        Err(_) => return 0,
    };
    let unit = cleaned[number_end..].trim().to_ascii_lowercase();
    let factor = match unit.as_str() {
        "" | "b" | "byte" | "bytes" => 1.0,
        "k" | "kb" => 1_000.0,
        "m" | "mb" => 1_000_000.0,
        "g" | "gb" => 1_000_000_000.0,
        "t" | "tb" => 1_000_000_000_000.0,
        "kib" | "ki" => 1_024.0,
        "mib" | "mi" => 1_048_576.0,
        "gib" | "gi" => 1_073_741_824.0,
        "tib" | "ti" => 1_099_511_627_776.0,
        _ => return 0,
    };
    (number * factor).round().max(0.0) as u64
}

pub fn is_safe_token(value: &str, max_len: usize, allow_colon: bool) -> bool {
    let mut chars = value.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    if value.len() > max_len || !first.is_ascii_alphanumeric() {
        return false;
    }
    chars.all(|ch| {
        ch.is_ascii_alphanumeric()
            || matches!(ch, '.' | '_' | '-' | '+')
            || (allow_colon && ch == ':')
    })
}

pub fn is_safe_operation_id(value: &str) -> bool {
    (6..=64).contains(&value.len())
        && value
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || ch == '-' || ch == '_')
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_flatpak_sizes() {
        assert_eq!(parse_size_to_bytes("1.2 GB"), 1_200_000_000);
        assert_eq!(parse_size_to_bytes("512.0 MB"), 512_000_000);
        assert_eq!(parse_size_to_bytes("940 kB"), 940_000);
        assert_eq!(parse_size_to_bytes("1.5 GiB"), 1_610_612_736);
        assert_eq!(parse_size_to_bytes("2,048 bytes"), 2_048);
        assert_eq!(parse_size_to_bytes("850.3M"), 850_300_000);
        assert_eq!(parse_size_to_bytes("-"), 0);
        assert_eq!(parse_size_to_bytes("garbage"), 0);
    }

    #[test]
    fn validates_operation_ids_and_tokens() {
        assert!(is_safe_operation_id("op-m4x9k2-abc123"));
        assert!(!is_safe_operation_id("short"));
        assert!(!is_safe_operation_id("op/evil;rm -rf"));
        assert!(is_safe_token("libstdc++6", 200, false));
        assert!(is_safe_token("org.mozilla.firefox", 200, false));
        assert!(!is_safe_token("--force", 200, false));
        assert!(!is_safe_token("foo bar", 200, false));
        assert!(!is_safe_token("foo;bar", 200, false));
        assert!(!is_safe_token("", 200, false));
    }
}
