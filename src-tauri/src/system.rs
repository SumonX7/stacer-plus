use std::collections::HashMap;
use std::io::Read;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::OnceLock;
use std::time::{SystemTime, UNIX_EPOCH};

use stacer_plus_shared::{Installation, IpcError, Overview};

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

    let kernel_version =
        read_trim("/proc/sys/kernel/osrelease").unwrap_or_else(|| "Unknown".into());
    let hostname = read_trim("/proc/sys/kernel/hostname")
        .or_else(|| read_trim("/etc/hostname"))
        .unwrap_or_else(|| "localhost".into());

    let desktop = std::env::var("XDG_CURRENT_DESKTOP")
        .or_else(|_| std::env::var("XDG_SESSION_DESKTOP"))
        .ok()
        .filter(|value| !value.trim().is_empty())
        .map(|value| {
            value
                .split(':')
                .next()
                .unwrap_or(value.as_str())
                .to_string()
        });

    let gnome_version = collect_gnome_version();

    let cpuinfo = std::fs::read_to_string("/proc/cpuinfo").unwrap_or_default();
    let cpu_model = parse_cpu_model(&cpuinfo).unwrap_or_else(|| "Processor".to_string());

    Ok(Overview {
        os_name,
        os_version,
        os_pretty,
        kernel_version,
        desktop,
        gnome_version,
        hostname,
        installation: detect_installation(),
        cpu_model,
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
        .filter(|seconds| seconds.is_finite() && *seconds >= 0.0)
        .map(|seconds| seconds as u64)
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

fn unix_seconds(time: SystemTime) -> Option<i64> {
    time.duration_since(UNIX_EPOCH)
        .ok()?
        .as_secs()
        .try_into()
        .ok()
}

fn yast_install_time(dir: &Path) -> Option<i64> {
    // YaST writes separate dumps for installation starts, upgrades and errors.
    // Only the first has a timestamp specific to the original installation.
    std::fs::read_dir(dir)
        .ok()?
        .flatten()
        .filter_map(|entry| {
            let name = entry.file_name();
            let name = name.to_str()?;
            if !name.starts_with("dump_")
                || !name.ends_with(".yml")
                || !entry.file_type().ok()?.is_file()
            {
                return None;
            }
            let file = std::fs::File::open(entry.path()).ok()?;
            let mut header = Vec::new();
            file.take(512).read_to_end(&mut header).ok()?;
            let description = header
                .split(|&b| b == b'\n')
                .find(|line| !line.is_empty() && *line != b"---")?;
            if description != b"description: Starting installation" {
                return None;
            }
            unix_seconds(entry.metadata().ok()?.modified().ok()?)
        })
        .filter(|&time| time > 0)
        .min()
}

fn earliest_rpm(output: &str) -> Option<i64> {
    output
        .lines()
        .filter_map(|line| {
            let (name, seconds) = line.split_once('\t')?;
            if name.is_empty() || name == "gpg-pubkey" {
                return None;
            }
            seconds.parse::<i64>().ok().filter(|&time| time > 0)
        })
        .min()
}

fn installation(
    record: Option<i64>,
    estimates: impl IntoIterator<Item = Option<i64>>,
    now: i64,
) -> Option<Installation> {
    let valid = |time: &i64| (1..=now).contains(time);
    let record = record.filter(valid);
    let seconds = record.or_else(|| estimates.into_iter().flatten().filter(valid).min())?;
    Some(Installation {
        timestamp_ms: seconds.checked_mul(1000)?,
        estimated: record.is_none(),
    })
}

fn detect_installation() -> Option<Installation> {
    let now = unix_seconds(SystemTime::now())?;
    let record = yast_install_time(Path::new("/var/log/YaST2/installation_info"));
    let created = |path| unix_seconds(std::fs::metadata(path).ok()?.created().ok()?);
    let dates = [
        created("/"),
        created("/etc/fstab"),
        created("/etc/machine-id"),
    ];
    // Avoid a second package scan at startup when the system already has birth times.
    installation(record, dates, now).or_else(|| {
        let rpm = find_program("rpm")?;
        let output = run_program(&rpm, &["-qa", "--qf", "%{NAME}\t%{INSTALLTIME}\n"]).ok()?;
        if !output.status.success() {
            return None;
        }
        installation(
            None,
            [earliest_rpm(&String::from_utf8_lossy(&output.stdout))],
            now,
        )
    })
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
        assert_eq!(parse_uptime("NaN"), None);
        assert_eq!(parse_uptime("-1"), None);
        let cpu = "processor\t: 0\nvendor_id\t: AuthenticAMD\nmodel name\t: AMD Ryzen 7 7840U\n";
        assert_eq!(parse_cpu_model(cpu).as_deref(), Some("AMD Ryzen 7 7840U"));
    }

    #[test]
    fn installer_start_takes_priority_over_filesystem_estimates() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("dump_123_000.yml");
        std::fs::write(&path, "---\ndescription: Starting update\n").unwrap();
        assert_eq!(yast_install_time(dir.path()), None);
        std::fs::write(
            &path,
            "---\ndescription: Starting installation\npackager:\n",
        )
        .unwrap();
        let now = crate::util::now_ms() / 1000 + 1;
        let record = yast_install_time(dir.path()).unwrap();
        let installed = installation(Some(record), [Some(now - 86400)], now).unwrap();
        assert_eq!(installed.timestamp_ms, record * 1000);
        assert!(!installed.estimated);
    }

    #[test]
    fn install_estimate_excludes_keys_and_invalid_or_future_times() {
        let rpm = earliest_rpm("gpg-pubkey\t100\nfoo\t203\nbar\t201\nbad\t0\n");
        assert_eq!(rpm, Some(201));
        let result = installation(Some(300), [Some(200), rpm, Some(220)], 250).unwrap();
        assert_eq!(result.timestamp_ms, 200_000);
        assert!(result.estimated);
        assert_eq!(installation(None, [None, Some(0), Some(300)], 250), None);
    }
}
