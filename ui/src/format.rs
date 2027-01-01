use stacer_plus_shared::PackageSource;

pub fn format_bytes(bytes: u64) -> String {
    if bytes == 0 {
        return "0 B".to_string();
    }
    const UNITS: [&str; 5] = ["B", "KiB", "MiB", "GiB", "TiB"];
    let mut value = bytes as f64;
    let mut unit = 0usize;
    while value >= 1024.0 && unit < UNITS.len() - 1 {
        value /= 1024.0;
        unit += 1;
    }
    if unit == 0 {
        format!("{bytes} B")
    } else if value >= 100.0 {
        format!("{value:.0} {}", UNITS[unit])
    } else {
        format!("{value:.1} {}", UNITS[unit])
    }
}

pub fn download_mb(bytes: u64) -> String {
    if (1..10_000).contains(&bytes) {
        "<0.01 MB".into()
    } else {
        format!("{:.2} MB", bytes as f64 / 1_000_000.0)
    }
}

pub fn download_total(sizes: impl IntoIterator<Item = Option<u64>>) -> String {
    let mut bytes = 0u64;
    let mut unknown = 0;
    let mut known = false;
    for size in sizes {
        if let Some(size) = size {
            known = true;
            bytes = bytes.saturating_add(size);
        } else {
            unknown += 1;
        }
    }
    match (known, unknown) {
        (_, 0) => download_mb(bytes),
        (true, n) => format!("{} + {n} unknown", download_mb(bytes)),
        (false, n) => format!("{n} unknown"),
    }
}

pub fn format_size_optional(bytes: u64) -> String {
    if bytes == 0 {
        "—".to_string()
    } else {
        format_bytes(bytes)
    }
}

pub fn format_percent(part: u64, total: u64) -> u32 {
    if total == 0 {
        return 0;
    }
    (((part as f64 / total as f64) * 100.0).round() as u32).min(100)
}

pub fn format_uptime(seconds: u64) -> String {
    let days = seconds / 86_400;
    let hours = (seconds % 86_400) / 3_600;
    let minutes = (seconds % 3_600) / 60;
    if days > 0 {
        format!("{days}d {hours}h")
    } else if hours > 0 {
        format!("{hours}h {minutes}m")
    } else {
        format!("{minutes}m")
    }
}

pub fn format_duration_ms(ms: u64) -> String {
    if ms < 1_000 {
        format!("{ms} ms")
    } else if ms < 60_000 {
        let tenths = (ms as f64 / 100.0).round() / 10.0;
        format!("{tenths:.1} s")
    } else {
        let minutes = ms / 60_000;
        let seconds = (ms % 60_000) / 1_000;
        format!("{minutes}m {seconds}s")
    }
}

pub fn now_ms() -> f64 {
    js_sys::Date::now()
}

pub fn format_timestamp(ms: i64) -> String {
    let date = js_sys::Date::new(&wasm_bindgen::JsValue::from_f64(ms as f64));
    format!(
        "{:04}-{:02}-{:02} {:02}:{:02}",
        date.get_full_year(),
        date.get_month() + 1,
        date.get_date(),
        date.get_hours(),
        date.get_minutes()
    )
}

pub fn format_date(ms: i64) -> String {
    let date = js_sys::Date::new(&wasm_bindgen::JsValue::from_f64(ms as f64));
    format!(
        "{:04}-{:02}-{:02}",
        date.get_full_year(),
        date.get_month() + 1,
        date.get_date()
    )
}

pub fn relative_time(ms: i64) -> String {
    let delta = now_ms() - ms as f64;
    if delta < 0.0 {
        return format_timestamp(ms);
    }
    let minutes = (delta / 60_000.0).floor() as u64;
    if minutes < 1 {
        "just now".to_string()
    } else if minutes < 60 {
        format!("{minutes} min ago")
    } else if minutes < 1_440 {
        let hours = minutes / 60;
        format!("{hours} hr ago")
    } else if minutes < 2_880 {
        "yesterday".to_string()
    } else {
        format_date(ms)
    }
}

pub fn source_label(source: PackageSource) -> &'static str {
    source.label()
}

pub fn source_full_label(source: PackageSource, installation: Option<&str>) -> String {
    match (source, installation) {
        (PackageSource::Flatpak, Some(scope)) => format!("Flatpak · {scope}"),
        (PackageSource::Snap, _) => "Snap · system".to_string(),
        _ => source.label().to_string(),
    }
}

pub fn monogram(name: &str) -> String {
    let parts = name
        .split(|ch: char| !ch.is_alphanumeric())
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>();
    let letters: String = match parts.as_slice() {
        [] => name.chars().take(2).collect(),
        [only] => only.chars().take(2).collect(),
        many => many
            .iter()
            .filter_map(|part| part.chars().next())
            .take(2)
            .collect(),
    };
    letters.to_uppercase()
}

/// Stable tone bucket (0..=5) derived from the package name for monogram tiles.
pub fn tone_for(name: &str) -> usize {
    let mut hash: u32 = 2_166_136_261;
    for byte in name.bytes() {
        hash ^= byte as u32;
        hash = hash.wrapping_mul(16_777_619);
    }
    (hash % 6) as usize
}

pub fn pluralize(count: usize, singular: &str, plural: &str) -> String {
    if count == 1 {
        format!("1 {singular}")
    } else {
        format!("{count} {plural}")
    }
}

pub fn action_label(action: &str) -> &'static str {
    match action {
        "uninstall" => "Uninstall",
        "update" => "Update",
        "refresh" => "Refresh",
        "dist-upgrade" => "Upgrade",
        "cleanup" => "Cleanup",
        "rollback" => "Rollback",
        _ => "Change",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_sizes_and_percentages() {
        assert_eq!(format_bytes(0), "0 B");
        assert_eq!(format_bytes(512), "512 B");
        assert_eq!(format_bytes(1_536), "1.5 KiB");
        assert_eq!(format_bytes(142_606_336_000), "133 GiB");
        assert_eq!(download_mb(20_086_433), "20.09 MB");
        assert_eq!(download_mb(1), "<0.01 MB");
        assert_eq!(
            download_total([Some(1_000_000), None, Some(0)]),
            "1.00 MB + 1 unknown"
        );
        assert_eq!(download_total([None, None]), "2 unknown");
        assert_eq!(format_size_optional(0), "—");
        assert_eq!(format_percent(50, 200), 25);
        assert_eq!(format_percent(10, 0), 0);
    }

    #[test]
    fn formats_uptime_and_duration() {
        assert_eq!(format_uptime(3 * 86_400 + 4 * 3_600 + 20), "3d 4h");
        assert_eq!(format_uptime(5 * 3_600 + 9 * 60), "5h 9m");
        assert_eq!(format_uptime(42 * 60), "42m");
        assert_eq!(format_duration_ms(420), "420 ms");
        assert_eq!(format_duration_ms(1_250), "1.3 s");
    }

    #[test]
    fn builds_monograms_stably() {
        assert_eq!(monogram("Mozilla Firefox"), "MF");
        assert_eq!(monogram("org.mozilla.firefox"), "OM");
        assert_eq!(monogram("code"), "CO");
        assert_eq!(monogram("libstdc++6"), "L6");
        assert_eq!(tone_for("firefox"), tone_for("firefox"));
        assert!(tone_for("firefox") < 6);
    }

    #[test]
    fn pluralizes_counts() {
        assert_eq!(pluralize(1, "app", "apps"), "1 app");
        assert_eq!(pluralize(3, "app", "apps"), "3 apps");
        assert_eq!(pluralize(0, "app", "apps"), "0 apps");
        assert_eq!(action_label("rollback"), "Rollback");
        assert_eq!(action_label("cleanup"), "Cleanup");
        assert_eq!(action_label("dist-upgrade"), "Upgrade");
    }
}
