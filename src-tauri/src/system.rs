use std::collections::HashMap;
use std::ffi::CString;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::OnceLock;

use stacer_plus_shared::{IpcError, Overview};

use crate::util::{find_program, run_program};

pub fn collect_overview() -> Result<Overview, IpcError> {
    let os_release = std::fs::read_to_string("/etc/os-release").unwrap_or_default();
    let os = parse_os_release(&os_release);
    let os_name = os
        .get("NAME")
        .cloned()
        .unwrap_or_else(|| "Linux".to_string());
    let os_version = os.get("VERSION_ID").cloned();
    let os_pretty = os
        .get("PRETTY_NAME")
        .cloned()
        .unwrap_or_else(|| os_name.clone());

    let kernel_version = read_trim("/proc/sys/kernel/osrelease").unwrap_or_else(|| "Unknown".into());
    let hostname = read_trim("/proc/sys/kernel/hostname")
        .or_else(|| read_trim("/etc/hostname"))
        .unwrap_or_else(|| "localhost".into());

    let desktop = std::env::var("XDG_CURRENT_DESKTOP")
        .or_else(|_| std::env::var("XDG_SESSION_DESKTOP"))
        .ok()
        .filter(|value| !value.trim().is_empty())
        .map(|value| value.split(':').next().unwrap_or(value.as_str()).to_string());

    let gnome_version = collect_gnome_version();

    let uptime_seconds = std::fs::read_to_string("/proc/uptime")
        .ok()
        .and_then(|content| parse_uptime(&content))
        .unwrap_or(0);

    let cpuinfo = std::fs::read_to_string("/proc/cpuinfo").unwrap_or_default();
    let cpu_model = parse_cpu_model(&cpuinfo).unwrap_or_else(|| "Processor".to_string());
    let cpu_cores = std::thread::available_parallelism()
        .map(|count| count.get() as u32)
        .unwrap_or(1);

    let meminfo = std::fs::read_to_string("/proc/meminfo").unwrap_or_default();
    let mem = parse_meminfo(&meminfo);
    let memory_total_bytes = *mem.get("MemTotal").unwrap_or(&0);
    let memory_available_bytes = *mem
        .get("MemAvailable")
        .or_else(|| mem.get("MemFree"))
        .unwrap_or(&0);
    let swap_total_bytes = *mem.get("SwapTotal").unwrap_or(&0);

    let (disk_total_bytes, disk_used_bytes, disk_free_bytes) = root_disk_usage();

    Ok(Overview {
        os_name,
        os_version,
        os_pretty,
        kernel_version,
        desktop,
        gnome_version,
        hostname,
        uptime_seconds,
        cpu_model,
        cpu_cores,
        memory_total_bytes,
        memory_available_bytes: memory_available_bytes.min(memory_total_bytes),
        swap_total_bytes,
        disk_total_bytes,
        disk_used_bytes,
        disk_free_bytes,
    })
}

fn read_trim(path: &str) -> Option<String> {
    std::fs::read_to_string(path)
        .ok()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
}

/// Detects the GNOME Shell version once on a background thread. The first
/// overview snapshot never waits on `gnome-shell --version`; later refreshes
/// pick up the cached version.
fn collect_gnome_version() -> Option<String> {
    static CACHED: OnceLock<Option<String>> = OnceLock::new();
    static STARTED: AtomicBool = AtomicBool::new(false);
    if let Some(version) = CACHED.get() {
        return version.clone();
    }
    if !STARTED.swap(true, Ordering::AcqRel) {
        std::thread::spawn(|| {
            let _ = CACHED.set(detect_gnome_version());
        });
    }
    None
}

fn detect_gnome_version() -> Option<String> {
    let gnome_shell = find_program("gnome-shell")?;
    let output = run_program(&gnome_shell, &["--version"]).ok()?;
    if !output.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&output.stdout);
    parse_gnome_version(&text)
}

pub fn parse_gnome_version(output: &str) -> Option<String> {
    let line = output.lines().next()?.trim();
    let version = line.split_whitespace().last()?;
    let starts_with_digit = version.chars().next().is_some_and(|ch| ch.is_ascii_digit());
    starts_with_digit.then(|| version.to_string())
}

pub fn parse_os_release(content: &str) -> HashMap<String, String> {
    let mut map = HashMap::new();
    for line in content.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let value = unquote(value.trim());
        map.insert(key.trim().to_string(), value);
    }
    map
}

fn unquote(value: &str) -> String {
    if value.len() >= 2 {
        let bytes = value.as_bytes();
        if (bytes[0] == b'"' && bytes[bytes.len() - 1] == b'"')
            || (bytes[0] == b'\'' && bytes[bytes.len() - 1] == b'\'')
        {
            let inner = &value[1..value.len() - 1];
            return inner
                .replace("\\\"", "\"")
                .replace("\\'", "'")
                .replace("\\\\", "\\");
        }
    }
    value.to_string()
}

/// Reads kB-valued fields from `/proc/meminfo` and returns bytes.
pub fn parse_meminfo(content: &str) -> HashMap<String, u64> {
    let mut map = HashMap::new();
    for line in content.lines() {
        let Some((key, rest)) = line.split_once(':') else {
            continue;
        };
        let mut parts = rest.split_whitespace();
        let Some(number) = parts.next().and_then(|value| value.parse::<u64>().ok()) else {
            continue;
        };
        let unit = parts.next().unwrap_or("kB");
        let bytes = if unit.eq_ignore_ascii_case("kb") {
            number.saturating_mul(1024)
        } else {
            number
        };
        map.insert(key.trim().to_string(), bytes);
    }
    map
}

pub fn parse_uptime(content: &str) -> Option<u64> {
    content
        .split_whitespace()
        .next()?
        .parse::<f64>()
        .ok()
        .map(|seconds| seconds.max(0.0) as u64)
}

pub fn parse_cpu_model(content: &str) -> Option<String> {
    let mut fallback = None;
    for line in content.lines() {
        let Some((key, value)) = line.split_once(':') else {
            continue;
        };
        let key = key.trim();
        let value = value.trim();
        if value.is_empty() {
            continue;
        }
        if key == "model name" {
            return Some(value.to_string());
        }
        if key == "Hardware" && fallback.is_none() {
            fallback = Some(value.to_string());
        }
    }
    fallback
}

fn root_disk_usage() -> (u64, u64, u64) {
    let Ok(path) = CString::new("/") else {
        return (0, 0, 0);
    };
    let mut stats: libc::statvfs = unsafe { std::mem::zeroed() };
    let ok = unsafe { libc::statvfs(path.as_ptr(), &mut stats) } == 0;
    if !ok {
        return (0, 0, 0);
    }
    let block_size = if stats.f_frsize > 0 {
        stats.f_frsize as u64
    } else {
        stats.f_bsize as u64
    };
    let total = (stats.f_blocks as u64).saturating_mul(block_size);
    let free = (stats.f_bavail as u64).saturating_mul(block_size);
    let used = (stats.f_blocks.saturating_sub(stats.f_bfree) as u64).saturating_mul(block_size);
    (total, used, free)
}

#[cfg(test)]
mod tests {
    use super::*;

    const OS_RELEASE: &str = r#"NAME="openSUSE Tumbleweed"
VERSION_ID="20261217"
PRETTY_NAME="openSUSE Tumbleweed"
ID="opensuse-tumbleweed"
ANSI_COLOR="0;32"
# comment
VERSION="20261217 (Tumbleweed)"
"#;

    #[test]
    fn parses_os_release_quotes_and_comments() {
        let parsed = parse_os_release(OS_RELEASE);
        assert_eq!(parsed.get("NAME").unwrap(), "openSUSE Tumbleweed");
        assert_eq!(parsed.get("VERSION_ID").unwrap(), "20261217");
        assert_eq!(parsed.get("ID").unwrap(), "opensuse-tumbleweed");
        assert!(!parsed.contains_key("# comment"));
    }

    #[test]
    fn parses_gnome_shell_version() {
        assert_eq!(
            parse_gnome_version("GNOME Shell 51.2\n").as_deref(),
            Some("51.2")
        );
        assert_eq!(parse_gnome_version("not gnome"), None);
    }

    #[test]
    fn parses_meminfo_in_bytes() {
        let mem = parse_meminfo(
            "MemTotal:       16384000 kB\nMemFree:         2000000 kB\nMemAvailable:    9000000 kB\nSwapTotal:       2097152 kB\n",
        );
        assert_eq!(mem["MemTotal"], 16_384_000 * 1024);
        assert_eq!(mem["MemAvailable"], 9_000_000 * 1024);
        assert_eq!(mem["SwapTotal"], 2_097_152 * 1024);
    }

    #[test]
    fn parses_uptime_and_cpu() {
        assert_eq!(parse_uptime("12345.67 98765.43\n"), Some(12345));
        let cpu = "processor\t: 0\nvendor_id\t: AuthenticAMD\nmodel name\t: AMD Ryzen 7 7840U\n";
        assert_eq!(parse_cpu_model(cpu).as_deref(), Some("AMD Ryzen 7 7840U"));
    }
}
