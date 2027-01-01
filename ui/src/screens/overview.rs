use leptos::prelude::*;
use stacer_plus_shared::{DiskInfo, Installation, InstalledApp, Overview, SystemMetrics};

use crate::components::{AppIcon, ErrorPanel, Fact, SkeletonRows};
use crate::format::{
    format_bytes, format_percent, format_timestamp, format_uptime, pluralize, source_label,
};
use crate::icons::Icon;
use crate::state::{AppState, Load, Route};

pub(super) const THRESHOLDS: &str = "Elevated at 75% · Critical at 90%";

#[component]
pub fn OverviewScreen(state: AppState) -> impl IntoView {
    view! {
        <div class="screen screen--dashboard">
            <DashboardHero state />
            <MetricsWarning state />
            {move || state.metrics.with(|sample| sample.data.as_ref().map(pulse_card))}
            <LiveSignalsPanel state />
            {move || match state.overview.get() {
                Load::Loading => view! {
                    <div class="skeleton-page" aria-hidden="true">
                        <div class="stat-grid">
                            {(0..3)
                                .map(|_| view! { <div class="skeleton skeleton--stat"></div> })
                                .collect::<Vec<_>>()}
                        </div>
                        <div class="overview-lower">
                            <div class="skeleton skeleton--panel"></div>
                            <div class="skeleton skeleton--panel"></div>
                        </div>
                    </div>
                }
                .into_any(),
                Load::Failed(error) => view! {
                    <ErrorPanel
                        title="Could not read system details".to_string()
                        message=error.message.clone()
                        detail=error.detail.clone()
                        retry_label="Retry overview".to_string()
                        on_retry=Callback::new(move |_| state.reload_overview())
                    />
                }
                .into_any(),
                Load::Ready(overview) => ready_overview(state, overview),
            }}
        </div>
    }
}

#[component]
fn DashboardHero(state: AppState) -> impl IntoView {
    let context = move || match state.overview.get() {
        Load::Ready(overview) => format!(
            "{} · {} · {}",
            overview.os_pretty,
            desktop_summary(&overview),
            overview.hostname
        ),
        Load::Failed(_) => "System details are unavailable right now.".to_string(),
        Load::Loading => "Reading machine details…".to_string(),
    };
    view! {
        <header class="dash-hero" aria-labelledby="dash-headline">
            <div class="dash-hero-copy">
                <h1 id="dash-headline" class="dash-headline">"System pulse"</h1>
                <p class="dash-context">{context}</p>
            </div>
            <div class="dash-hero-side">
                <button
                    type="button"
                    class="btn btn--primary dash-cta"
                    disabled=move || state.refreshing.get() || state.metrics_busy.get()
                    on:click=move |_| state.load_all(true)
                >
                    <span class=move || if state.refreshing.get() { "spin" } else { "" }>
                        <Icon name="refresh" size=18 />
                    </span>
                    {move || if state.refreshing.get() { "Refreshing…" } else { "Refresh all" }}
                </button>
                <p class="dash-cta-note">"Rescan packages, updates and system information."</p>
            </div>
        </header>
    }
}

fn desktop_summary(overview: &Overview) -> String {
    match (&overview.gnome_version, &overview.desktop) {
        (Some(gnome), _) => format!("GNOME {gnome}"),
        (None, Some(desktop)) => desktop.clone(),
        (None, None) => "Desktop unknown".to_string(),
    }
}

fn calendar_day(timestamp_ms: i64, offset_minutes: i64) -> i64 {
    (timestamp_ms + offset_minutes * 60_000).div_euclid(86_400_000)
}

fn local_offset(timestamp_ms: i64) -> i64 {
    let date = js_sys::Date::new(&wasm_bindgen::JsValue::from_f64(timestamp_ms as f64));
    -date.get_timezone_offset() as i64
}

fn local_day(timestamp_ms: i64) -> i64 {
    calendar_day(timestamp_ms, local_offset(timestamp_ms))
}

fn offset_label(minutes: i64) -> String {
    let sign = if minutes < 0 { '-' } else { '+' };
    let minutes = minutes.unsigned_abs();
    format!("{sign}{:02}:{:02}", minutes / 60, minutes % 60)
}

fn installation_facts(installation: Option<Installation>) -> (String, String) {
    let Some(installation) = installation else {
        return ("Unknown".into(), "Unknown".into());
    };
    let ms = installation.timestamp_ms;
    let days = local_day(js_sys::Date::now() as i64) - local_day(ms);
    let confidence = if installation.estimated {
        " · Estimated"
    } else {
        ""
    };
    let installed = format!(
        "{} ({}){confidence}",
        format_timestamp(ms),
        offset_label(local_offset(ms))
    );
    let age = pluralize(days.max(0) as usize, "calendar day", "calendar days");
    (installed, format!("{age}{confidence}"))
}

pub(super) fn cpu_topology(cores: Option<usize>, threads: usize) -> String {
    let physical = cores
        .map(|n| pluralize(n, "physical core", "physical cores"))
        .unwrap_or_else(|| "Physical cores unknown".to_string());
    format!(
        "{physical} · {}",
        pluralize(threads, "logical CPU", "logical CPUs")
    )
}

pub(super) fn primary_disk(disks: &[DiskInfo]) -> Option<&DiskInfo> {
    disks
        .iter()
        .filter(|disk| disk.total_space > 0)
        .max_by_key(|disk| (disk.mount_point == "/", disk.total_space))
}

pub(super) fn disk_percent(disk: &DiskInfo) -> u32 {
    format_percent(disk.used_space, disk.total_space)
}

#[component]
pub(super) fn MetricsWarning(state: AppState) -> impl IntoView {
    move || {
        state.metrics.with(|sample| {
        let metrics = sample.data.as_ref()?;
        let error = sample.error.as_ref()?;
        let ms = metrics.sampled_at_ms;
        let date = js_sys::Date::new(&wasm_bindgen::JsValue::from_f64(ms as f64));
        let last = format!("{}:{:02}", format_timestamp(ms), date.get_seconds());
        Some(view! {
            <div class="signal-error" role="status">
                <span class="signal-error-icon" aria-hidden="true"><Icon name="alert" size=18 /></span>
                <div class="signal-error-copy">
                    <strong>"System metrics are stale. Last successful update: " {last}</strong>
                    <span>{error.message.clone()} " Retrying automatically."</span>
                </div>
            </div>
        })
    })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn topology_does_not_infer_physical_cores_from_logical_cpus() {
        assert_eq!(
            cpu_topology(Some(6), 12),
            "6 physical cores · 12 logical CPUs"
        );
        assert_eq!(
            cpu_topology(None, 12),
            "Physical cores unknown · 12 logical CPUs"
        );
    }

    #[test]
    fn installation_labels_show_offset_and_confidence() {
        assert_eq!(offset_label(360), "+06:00");
        assert_eq!(offset_label(-210), "-03:30");
        assert_eq!(
            installation_facts(None),
            ("Unknown".into(), "Unknown".into())
        );
    }

    #[test]
    fn late_installation_counts_the_next_local_midnight() {
        let installed = calendar_day(1_786_900_148_000, 360);
        assert_eq!(calendar_day(1_798_653_600_000, 360) - installed, 137);
        assert_eq!(calendar_day(1_798_739_999_000, 360) - installed, 137);
        assert_eq!(calendar_day(1_798_740_000_000, 360) - installed, 138);
        // The UTC offsets at each endpoint can differ across a DST change.
        assert_eq!(
            calendar_day(86_400_000 - 7_200_000, 120) - calendar_day(0, 60),
            1
        );
    }

    #[test]
    fn storage_uses_allocated_blocks_and_names_the_selected_mount() {
        let disk = DiskInfo {
            name: "test".into(),
            mount_point: "/home".into(),
            file_system: "ext4".into(),
            total_space: 10_000,
            used_space: 7270,
            available_space: 2323,
            reserved_space: 407,
            is_removable: false,
        };
        assert!(primary_disk(&[]).is_none());
        assert_eq!(
            primary_disk(std::slice::from_ref(&disk))
                .unwrap()
                .mount_point,
            "/home"
        );
        assert_eq!(disk_percent(&disk), 73);
        let root = DiskInfo {
            mount_point: "/".into(),
            total_space: 100,
            ..disk.clone()
        };
        assert_eq!(primary_disk(&[disk, root]).unwrap().mount_point, "/");
    }

    #[cfg(target_arch = "wasm32")]
    #[test]
    fn installation_age_counts_local_calendar_days() {
        let installed = js_sys::Date::new_with_year_month_day(2026, 7, 16).get_time() as i64;
        let current = js_sys::Date::new_with_year_month_day(2026, 11, 31).get_time() as i64;
        assert_eq!(local_day(current) - local_day(installed), 137);
        let midnight = js_sys::Date::new_with_year_month_day(2027, 0, 1).get_time() as i64;
        assert_eq!(local_day(midnight - 1) - local_day(installed), 137);
        assert_eq!(local_day(midnight) - local_day(installed), 138);
    }
}

struct Signal {
    label: &'static str,
    icon: &'static str,
    percent: u32,
    detail: String,
    level: u8,
}

pub(super) fn signal_level(percent: u32) -> u8 {
    if percent >= 90 {
        2
    } else if percent >= 75 {
        1
    } else {
        0
    }
}

fn usage_color(percent: u32) -> &'static str {
    match signal_level(percent) {
        2 => "var(--danger)",
        1 => "var(--warn)",
        _ => "var(--accent)",
    }
}

fn level_label(level: u8) -> &'static str {
    match level {
        2 => "Critical",
        1 => "Elevated",
        _ => "Steady",
    }
}

fn level_class(level: u8) -> &'static str {
    match level {
        2 => "critical",
        1 => "elevated",
        _ => "steady",
    }
}

fn build_signals(metrics: &SystemMetrics) -> Vec<Signal> {
    let cpu_usage = metrics.cpu_overall_usage;
    let cpu_percent = if cpu_usage.is_finite() {
        cpu_usage.round().clamp(0.0, 100.0) as u32
    } else {
        0
    };
    let mut signals = vec![Signal {
        label: "CPU",
        icon: "cpu",
        percent: cpu_percent,
        detail: cpu_topology(metrics.cpu_physical_cores, metrics.cpu_threads),
        level: signal_level(cpu_percent),
    }];

    let memory_percent = format_percent(metrics.used_memory, metrics.total_memory);
    signals.push(Signal {
        label: "Memory",
        icon: "activity",
        percent: memory_percent,
        detail: format!(
            "{} of {} used",
            format_bytes(metrics.used_memory),
            format_bytes(metrics.total_memory)
        ),
        level: signal_level(memory_percent),
    });

    if let Some(disk) = primary_disk(&metrics.disks) {
        let percent = disk_percent(disk);
        signals.push(Signal {
            label: "Disk",
            icon: "hard-drive",
            percent,
            detail: format!(
                "{} used of {} on {}",
                format_bytes(disk.used_space),
                format_bytes(disk.total_space),
                disk.mount_point
            ),
            level: signal_level(percent),
        });
    }
    signals
}

fn signal_tile(signal: Signal) -> impl IntoView {
    let class = level_class(signal.level);
    let badge = level_label(signal.level);
    let width = signal.percent.min(100);
    let percent_text = format!("{}%", signal.percent);
    view! {
        <article class=format!("signal-tile signal-tile--{class}")>
            <header class="signal-tile-head">
                <span class="signal-name">
                    <span class="signal-icon" aria-hidden="true">
                        <Icon name=signal.icon size=16 />
                    </span>
                    {signal.label}
                </span>
                <span class=format!("signal-badge signal-badge--{class}")>{badge}</span>
            </header>
            <p class="signal-value">{percent_text}</p>
            <div
                class="signal-track"
                role="progressbar"
                aria-label=format!("{} load", signal.label)
                aria-valuemin="0"
                aria-valuemax="100"
                aria-valuenow=signal.percent.to_string()
            >
                <span
                    class=format!("signal-fill signal-fill--{class}")
                    style=format!("width: {width}%")
                ></span>
            </div>
            <p class="signal-detail">{signal.detail}</p>
        </article>
    }
}

fn ready_signals(metrics: &SystemMetrics) -> AnyView {
    let signals = build_signals(metrics);
    let count = signals.len();
    let (mut attention, mut steady): (Vec<_>, Vec<_>) =
        signals.into_iter().partition(|s| s.level > 0);
    attention.sort_by(|a, b| b.percent.cmp(&a.percent));
    steady.sort_by(|a, b| b.percent.cmp(&a.percent));

    let has_attention = !attention.is_empty();
    let attention_count = attention.len();
    let steady_count = steady.len();
    let attention_note = if has_attention {
        format!("{attention_count} of {count} signals at or above 75%")
    } else {
        String::new()
    };
    let steady_note = format!("{steady_count} of {count} signals below 75%");

    view! {
        <div class="signal-body">
            {(count < 3).then(|| view! { <p class="signal-status">"Disk usage unavailable."</p> })}
            {(has_attention)
                .then(|| {
                    view! {
                        <section class="signal-group" aria-label="Signals that need attention">
                            <div class="signal-group-head">
                                <h3 class="signal-group-title">"Needs attention"</h3>
                                <span class="signal-group-note">{attention_note.clone()}</span>
                            </div>
                            <div class="signal-grid">
                                {attention.into_iter().map(signal_tile).collect::<Vec<_>>()}
                            </div>
                        </section>
                    }
                })}
            {(!has_attention || steady_count > 0)
                .then(|| {
                    let title = if has_attention || count < 3 { "Steady" } else { "All steady" };
                    view! {
                        <section class="signal-group" aria-label="Signals within normal range">
                            <div class="signal-group-head">
                                <h3 class="signal-group-title">{title}</h3>
                                <span class="signal-group-note">{steady_note.clone()}</span>
                            </div>
                            <div class="signal-grid">
                                {steady.into_iter().map(signal_tile).collect::<Vec<_>>()}
                            </div>
                        </section>
                    }
                })}
        </div>
    }
    .into_any()
}

fn pulse_card(metrics: &SystemMetrics) -> impl IntoView {
    let disk = primary_disk(&metrics.disks);
    let memory_percent = format_percent(metrics.used_memory, metrics.total_memory);
    view! {
        <section class="pulse-card" aria-label="Storage and memory at a glance">
            <div class="pulse-copy">
                {disk.map(|d| view! {
                    <p class="pulse-label">"Available space on " {d.mount_point.clone()}</p>
                    <p class="pulse-big">
                        <span class="pulse-big-value">{format_bytes(d.available_space)}</span>
                        <span class="pulse-big-unit">"available"</span>
                    </p>
                    <p class="pulse-sub">{format!("{} used of {} · {} reserved",
                        format_bytes(d.used_space), format_bytes(d.total_space), format_bytes(d.reserved_space))}</p>
                })}
                {disk.is_none().then(|| view! { <p class="pulse-sub">"Storage unavailable"</p> })}
                <div class="pulse-stats">
                    <div class="pulse-stat">
                        <span class="pulse-stat-label">"Memory"</span>
                        <span class="pulse-stat-value">
                            {format_bytes(metrics.used_memory)} " of " {format_bytes(metrics.total_memory)}
                        </span>
                        <span class="pulse-bar" aria-hidden="true">
                            <span class="pulse-bar-fill" style=format!("width: {memory_percent}%; background: {}", usage_color(memory_percent))></span>
                        </span>
                    </div>
                    <div class="pulse-stat">
                        <span class="pulse-stat-label">"Uptime"</span>
                        <span class="pulse-stat-value">{format_uptime(metrics.uptime_secs)}</span>
                    </div>
                </div>
            </div>
            {disk.map(|d| {
                let percent = disk_percent(d);
                view! {
                    <div class="pulse-ring-wrap">
                        <svg class="pulse-ring" viewBox="0 0 240 240" role="img"
                            aria-label=format!("{} filesystem {percent} percent used", d.mount_point)>
                            <circle class="pulse-ring-track" cx="120" cy="120" r="100" fill="none" stroke-width="16"></circle>
                            <circle class="pulse-ring-value" cx="120" cy="120" r="100" fill="none"
                                stroke-width="16" stroke-linecap="round" pathLength="100"
                                style=format!("--pulse-value: {percent}; stroke: {}", usage_color(percent))></circle>
                        </svg>
                        <div class="pulse-ring-center" aria-hidden="true">
                            <span class="pulse-number">{percent}"%"</span>
                            <span class="pulse-caption">"used"</span>
                        </div>
                    </div>
                }
            })}
        </section>
    }
}

#[component]
fn LiveSignalsPanel(state: AppState) -> impl IntoView {
    view! {
        <section class="panel signal-panel" aria-labelledby="live-signals-title">
            <header class="panel-head">
                <div>
                    <h2 id="live-signals-title">"System signals"</h2>
                    <p class="panel-sub">{THRESHOLDS}</p>
                </div>
                {move || state.metrics.with(|sample| match (&sample.data, &sample.error) {
                    (Some(_), None) => view! {
                        <span class="live-pill"><span class="live-dot" aria-hidden="true"></span>"Live · 2s"</span>
                    }.into_any(),
                    (Some(_), Some(_)) => view! { <span class="badge badge--warn">"Stale"</span> }.into_any(),
                    _ => ().into_any(),
                })}
            </header>
            {move || state.metrics.with(|sample| match (&sample.data, &sample.error) {
                (None, None) => view! {
                    <div class="signal-body" aria-busy="true">
                        <p class="signal-status">"Sampling live metrics…"</p>
                        <div class="signal-grid" aria-hidden="true">
                            {(0..3)
                                .map(|_| view! { <div class="skeleton skeleton--signal"></div> })
                                .collect::<Vec<_>>()}
                        </div>
                    </div>
                }
                .into_any(),
                (None, Some(error)) => view! {
                    <div class="signal-body">
                        <div class="signal-error" role="alert">
                            <span class="signal-error-icon" aria-hidden="true">
                                <Icon name="alert" size=18 />
                            </span>
                            <div class="signal-error-copy">
                                <strong>"Live metrics are unavailable"</strong>
                                <span>{error.message.clone()}</span>
                            </div>
                            <button
                                type="button"
                                class="btn btn--secondary"
                                disabled=move || state.metrics_busy.get()
                                on:click=move |_| state.reload_metrics()
                            >
                                <Icon name="refresh" size=16 />
                                "Retry live metrics"
                            </button>
                        </div>
                    </div>
                }
                .into_any(),
                (Some(metrics), _) => ready_signals(metrics),
            })}
        </section>
    }
}

fn value_class(ready: impl Fn() -> bool + Copy + 'static) -> impl Fn() -> &'static str {
    move || {
        if ready() {
            "stat-value"
        } else {
            "stat-value stat-value--text"
        }
    }
}

fn ready_overview(state: AppState, overview: Overview) -> AnyView {
    let desktop = desktop_summary(&overview);
    let installation = overview.installation;
    // A dashboard left open overnight should count the new local date on the next poll.
    let dates = Memo::new(move |_| {
        state.metrics.track();
        installation_facts(installation)
    });

    let installed_ready = move || state.installed.with(|load| matches!(load, Load::Ready(_)));
    let apps_value = move || {
        state.installed.with(|load| match load {
            Load::Ready(payload) => payload
                .items
                .iter()
                .filter(|item| item.is_app)
                .count()
                .to_string(),
            Load::Failed(_) => "Retry scan".to_string(),
            Load::Loading => "Scan on open".to_string(),
        })
    };
    let system_value = move || {
        state.installed.with(|load| match load {
            Load::Ready(payload) => payload
                .items
                .iter()
                .filter(|item| crate::state::InstalledScope::Automatic.includes(item))
                .count()
                .to_string(),
            Load::Failed(_) => "Retry scan".to_string(),
            Load::Loading => "Scan on open".to_string(),
        })
    };
    let installed_meta = move || {
        state.installed.with(|load| match load {
            Load::Ready(_) => "Open to browse and uninstall",
            Load::Failed(_) => "Last scan failed · open to retry",
            Load::Loading => "Fetched on demand when you open Installed",
        })
    };
    let updates_ready = move || state.updates.with(|load| matches!(load, Load::Ready(_)));
    let updates_value = move || {
        state.updates.with(|load| match load {
            Load::Ready(payload) if payload.items.is_empty() && !payload.warnings.is_empty() => {
                "Incomplete".into()
            }
            Load::Ready(payload) => payload.items.len().to_string(),
            Load::Failed(_) => "Retry scan".to_string(),
            Load::Loading => "Scan on open".to_string(),
        })
    };
    let updates_meta = move || {
        state.updates.with(|load| match load {
            Load::Ready(payload) if !payload.warnings.is_empty() => {
                "Some sources could not be checked"
            }
            Load::Ready(_) => "Review and install",
            Load::Failed(_) => "Last scan failed · open to retry",
            Load::Loading => "Checked on demand when you open Updates",
        })
    };
    let updates_attention = move || {
        state
            .updates
            .with(|load| matches!(load, Load::Ready(p) if !p.items.is_empty()))
    };

    view! {
        <div class="stat-grid">
            <button type="button" class="stat-card" on:click=move |_| state.browse(crate::state::InstalledScope::Apps)>
                <span class="stat-icon"><Icon name="package" size=22 /></span>
                <span class="stat-label">"Installed apps"</span>
                <span class=move || value_class(installed_ready)()>{apps_value}</span>
                <span class="stat-meta"><span>{installed_meta}</span><Icon name="arrow-right" size=16 /></span>
            </button>
            <button type="button" class="stat-card" on:click=move |_| state.browse(crate::state::InstalledScope::Automatic)>
                <span class="stat-icon"><Icon name="hard-drive" size=22 /></span>
                <span class="stat-label">"Automatic RPMs"</span>
                <span class=move || value_class(installed_ready)()>
                    {system_value}
                </span>
                <span class="stat-meta"><span>{installed_meta}</span><Icon name="arrow-right" size=16 /></span>
            </button>
            <button
                type="button"
                class="stat-card"
                class:stat-card--attention=updates_attention
                on:click=move |_| state.navigate(Route::Updates)
            >
                <span class="stat-icon"><Icon name="download" size=22 /></span>
                <span class="stat-label">"Pending updates"</span>
                <span class=move || value_class(updates_ready)()>
                    {updates_value}
                    {move || {
                        updates_attention()
                            .then(|| view! { <span class="stat-dot" aria-hidden="true"></span> })
                    }}
                </span>
                <span class="stat-meta"><span>{updates_meta}</span><Icon name="arrow-right" size=16 /></span>
            </button>
        </div>

        <div class="overview-lower">
            <section class="panel">
                <header class="panel-head">
                    <div>
                        <h2>"Largest installed packages"</h2>
                        <p class="panel-sub">"Loaded separately from a cached package scan"</p>
                    </div>
                </header>
                {move || match state.largest.get() {
                    Load::Loading => view! { <SkeletonRows rows=5 /> }.into_any(),
                    Load::Failed(error) => view! {
                        <div class="panel-error" role="alert">
                            <span class="signal-error-icon" aria-hidden="true">
                                <Icon name="alert" size=18 />
                            </span>
                            <div class="signal-error-copy">
                                <strong>"Package sizes could not be loaded"</strong>
                                <span>{error.message}</span>
                            </div>
                            <button
                                type="button"
                                class="btn btn--secondary"
                                on:click=move |_| state.reload_largest()
                            >
                                <Icon name="refresh" size=16 />
                                "Retry scan"
                            </button>
                        </div>
                    }.into_any(),
                    Load::Ready(items) => {
                        let items: Vec<InstalledApp> = items.into_iter().take(5).collect();
                        if items.is_empty() {
                            return view! {
                                <p class="muted-note">"No package sizes were reported by your package tools."</p>
                            }.into_any();
                        }
                        let max_size = items.first().map(|item| item.size_bytes).unwrap_or(1).max(1);
                        view! {
                            <ol class="largest-list">
                                {items.into_iter().map(|item| {
                                    let width = (item.size_bytes as f64 / max_size as f64 * 100.0).round() as u32;
                                    view! {
                                        <li class="largest-row">
                                            <AppIcon id=item.id.clone() label=item.display_name.clone() />
                                            <span class="largest-main">
                                                <span class="largest-line">
                                                    <span class="largest-name">{item.display_name.clone()}</span>
                                                    <span class="largest-size">{format_bytes(item.size_bytes)}</span>
                                                </span>
                                                <span class="largest-bar" aria-hidden="true">
                                                    <span class="largest-bar-fill" style=format!("width: {width}%")></span>
                                                </span>
                                            </span>
                                            <span class=format!("badge badge--{}", item.source.key())>{source_label(item.source)}</span>
                                        </li>
                                    }
                                }).collect::<Vec<_>>()}
                            </ol>
                        }.into_any()
                    }
                }}
                <footer class="panel-foot">
                    <button type="button" class="btn btn--ghost" on:click=move |_| state.navigate(Route::Installed)>
                        "Open installed software"
                        <Icon name="arrow-right" size=18 />
                    </button>
                </footer>
            </section>

            <section class="panel">
                <header class="panel-head">
                    <div>
                        <h2>"This system"</h2>
                        <p class="panel-sub">"Read from the running kernel and openSUSE release"</p>
                    </div>
                </header>
                <dl class="facts">
                    <Fact label="Operating system" value=overview.os_pretty.clone() />
                    <Fact label="Kernel" value=overview.kernel_version.clone() />
                    {move || {
                        let (installed, age) = dates.get();
                        view! {
                            <Fact label="Installed on" value=installed />
                            <Fact label="OS age" value=age />
                        }
                    }}
                    <Fact label="Desktop" value=desktop.clone() />
                    <Fact label="Hostname" value=overview.hostname.clone() />
                    <Fact label="Processor" value=overview.cpu_model />
                    {move || state.metrics.with(|sample| {
                        let (topology, memory, swap) = match &sample.data {
                            Some(m) => (
                                cpu_topology(m.cpu_physical_cores, m.cpu_threads),
                                format!("{} used of {}", format_bytes(m.used_memory), format_bytes(m.total_memory)),
                                if m.total_swap == 0 { "Not configured".into() } else {
                                    format!("{} used of {}", format_bytes(m.used_swap), format_bytes(m.total_swap))
                                },
                            ),
                            None => ("Unknown".into(), "Unknown".into(), "Unknown".into()),
                        };
                        view! {
                            <Fact label="CPU layout" value=topology />
                            <Fact label="Memory" value=memory />
                            <Fact label="Swap" value=swap />
                        }
                    })}
                </dl>
            </section>
        </div>
    }
    .into_any()
}
