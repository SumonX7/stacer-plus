use leptos::prelude::*;
use stacer_plus_shared::{DiskInfo, InstalledApp, Overview, SystemMetrics};

use crate::components::{AppIcon, ErrorPanel, Fact, SkeletonRows};
use crate::format::{format_bytes, format_percent, format_uptime, source_label};
use crate::icons::Icon;
use crate::state::{AppState, Load, Route};

const HERO_EYEBROW: &str = "System pulse";
const HERO_HEADLINE: &str = "Everything running, one clear glance.";
const HERO_BODY: &str = "Live CPU, memory and disk signals grouped by urgency, with slow package and update scans moved off the first paint so the window is useful the moment it opens.";

#[component]
pub fn OverviewScreen(state: AppState) -> impl IntoView {
    view! {
        <div class="screen screen--dashboard">
            <DashboardHero state />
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
                    <LiveSignalsPanel state />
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
                    <LiveSignalsPanel state />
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
                <p class="dash-eyebrow">
                    <span class="live-dot" aria-hidden="true"></span>
                    {HERO_EYEBROW}
                </p>
                <h1 id="dash-headline" class="dash-headline">{HERO_HEADLINE}</h1>
                <p class="dash-lede">{HERO_BODY}</p>
                <p class="dash-context">{context}</p>
            </div>
            <div class="dash-hero-side">
                <button
                    type="button"
                    class="btn btn--primary dash-cta"
                    disabled=move || state.refreshing.get()
                    on:click=move |_| state.load_all(true)
                >
                    <span class=move || if state.refreshing.get() { "spin" } else { "" }>
                        <Icon name="refresh" size=18 />
                    </span>
                    {move || if state.refreshing.get() { "Refreshing metrics…" } else { "Refresh metrics" }}
                </button>
                <p class="dash-cta-note">"Overview, activity and live signals refresh together."</p>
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

#[derive(Clone)]
struct Signal {
    label: &'static str,
    icon: &'static str,
    percent: u32,
    detail: String,
    level: u8,
}

fn signal_level(percent: u32) -> u8 {
    if percent >= 90 {
        2
    } else if percent >= 75 {
        1
    } else {
        0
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
        detail: format!(
            "{} threads · {} physical cores",
            metrics.cpu_threads, metrics.cpu_physical_cores
        ),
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

    let disk: Option<&DiskInfo> = metrics
        .disks
        .iter()
        .find(|disk| disk.mount_point == "/")
        .or_else(|| metrics.disks.iter().max_by_key(|disk| disk.total_space));
    match disk {
        Some(disk) if disk.total_space > 0 => {
            let used = disk.total_space.saturating_sub(disk.available_space);
            let disk_percent = format_percent(used, disk.total_space);
            signals.push(Signal {
                label: "Disk",
                icon: "hard-drive",
                percent: disk_percent,
                detail: format!(
                    "{} free of {} on {}",
                    format_bytes(disk.available_space),
                    format_bytes(disk.total_space),
                    disk.mount_point
                ),
                level: signal_level(disk_percent),
            });
        }
        _ => signals.push(Signal {
            label: "Disk",
            icon: "hard-drive",
            percent: 0,
            detail: "No mounted filesystem was reported".to_string(),
            level: 0,
        }),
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

fn ready_signals(metrics: SystemMetrics) -> AnyView {
    let signals = build_signals(&metrics);
    let mut attention: Vec<Signal> = signals.iter().filter(|s| s.level > 0).cloned().collect();
    let mut steady: Vec<Signal> = signals.into_iter().filter(|s| s.level == 0).collect();
    attention.sort_by(|a, b| b.percent.cmp(&a.percent));
    steady.sort_by(|a, b| b.percent.cmp(&a.percent));

    let has_attention = !attention.is_empty();
    let attention_count = attention.len();
    let steady_count = steady.len();
    let attention_note = if has_attention {
        format!(
            "{attention_count} of 3 signals above the steady threshold"
        )
    } else {
        String::new()
    };
    let steady_note = if has_attention {
        format!("{steady_count} of 3 signals within normal range")
    } else {
        "CPU, memory and disk are all within normal range".to_string()
    };

    view! {
        <div class="signal-body">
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
                    let title = if has_attention { "Steady" } else { "All steady" };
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

#[component]
fn LiveSignalsPanel(state: AppState) -> impl IntoView {
    view! {
        <section class="panel signal-panel" aria-labelledby="live-signals-title">
            <header class="panel-head">
                <div>
                    <h2 id="live-signals-title">"Live signals"</h2>
                    <p class="panel-sub">"CPU, memory and disk grouped by urgency · refreshed every two seconds"</p>
                </div>
                <span class="live-pill">
                    <span class="live-dot" aria-hidden="true"></span>
                    "Live · 2s"
                </span>
            </header>
            {move || match state.metrics.get() {
                Load::Loading => view! {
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
                Load::Failed(error) => view! {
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
                                on:click=move |_| state.reload_metrics()
                            >
                                <Icon name="refresh" size=16 />
                                "Retry live metrics"
                            </button>
                        </div>
                    </div>
                }
                .into_any(),
                Load::Ready(metrics) => ready_signals(metrics),
            }}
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
    let disk_total = overview.disk_total_bytes;
    let disk_used = overview.disk_used_bytes;
    let disk_free = overview.disk_free_bytes;
    let disk_percent = format_percent(disk_used, disk_total);
    let memory_used = overview
        .memory_total_bytes
        .saturating_sub(overview.memory_available_bytes);
    let memory_percent = format_percent(memory_used, overview.memory_total_bytes);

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
                .filter(|item| !item.is_app)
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
            Load::Ready(payload) => payload.items.len().to_string(),
            Load::Failed(_) => "Retry scan".to_string(),
            Load::Loading => "Scan on open".to_string(),
        })
    };
    let updates_meta = move || {
        state.updates.with(|load| match load {
            Load::Ready(_) => "Review and install",
            Load::Failed(_) => "Last scan failed · open to retry",
            Load::Loading => "Checked on demand when you open Updates",
        })
    };
    let updates_attention =
        move || state.updates.with(|load| matches!(load, Load::Ready(p) if !p.items.is_empty()));

    let swap_value = if overview.swap_total_bytes > 0 {
        format!("{} configured", format_bytes(overview.swap_total_bytes))
    } else {
        "Not configured".to_string()
    };

    view! {
        <section class="pulse-card" aria-label="Storage and memory at a glance">
            <div class="pulse-copy">
                <p class="pulse-label">"Free space on the root filesystem"</p>
                <p class="pulse-big">
                    <span class="pulse-big-value">{format_bytes(disk_free)}</span>
                    <span class="pulse-big-unit">"free"</span>
                </p>
                <p class="pulse-sub">"of " {format_bytes(disk_total)} " on / (" {format_bytes(disk_used)} " used)"</p>
                <div class="pulse-stats">
                    <div class="pulse-stat">
                        <span class="pulse-stat-label">"Memory"</span>
                        <span class="pulse-stat-value">
                            {format_bytes(memory_used)} " of " {format_bytes(overview.memory_total_bytes)}
                        </span>
                        <span class="pulse-bar" aria-hidden="true">
                            <span class="pulse-bar-fill" style=format!("width: {memory_percent}%")></span>
                        </span>
                    </div>
                    <div class="pulse-stat">
                        <span class="pulse-stat-label">"Uptime"</span>
                        <span class="pulse-stat-value">{format_uptime(overview.uptime_seconds)}</span>
                    </div>
                </div>
            </div>
            <div class="pulse-ring-wrap">
                <svg
                    class="pulse-ring"
                    viewBox="0 0 240 240"
                    role="img"
                    aria-label=format!("Root filesystem {disk_percent} percent used")
                >
                    <circle class="pulse-ring-track" cx="120" cy="120" r="100" fill="none" stroke-width="16"></circle>
                    <circle
                        class="pulse-ring-value"
                        cx="120"
                        cy="120"
                        r="100"
                        fill="none"
                        stroke-width="16"
                        stroke-linecap="round"
                        pathLength="100"
                        style=format!("--pulse-value: {disk_percent}")
                    ></circle>
                </svg>
                <div class="pulse-ring-center" aria-hidden="true">
                    <span class="pulse-number">{disk_percent}"%"</span>
                    <span class="pulse-caption">"used"</span>
                </div>
            </div>
        </section>

        <LiveSignalsPanel state />

        <div class="stat-grid">
            <button type="button" class="stat-card" on:click=move |_| state.navigate(Route::Installed)>
                <span class="stat-icon"><Icon name="package" size=22 /></span>
                <span class="stat-label">"Installed apps"</span>
                <span class=move || value_class(installed_ready)()>{apps_value}</span>
                <span class="stat-meta"><span>{installed_meta}</span><Icon name="arrow-right" size=16 /></span>
            </button>
            <button type="button" class="stat-card" on:click=move |_| state.navigate(Route::Installed)>
                <span class="stat-icon"><Icon name="hard-drive" size=22 /></span>
                <span class="stat-label">"System packages"</span>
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
                    <Fact label="Desktop" value=desktop.clone() />
                    <Fact label="Hostname" value=overview.hostname.clone() />
                    <Fact
                        label="Processor"
                        value=format!("{} · {} logical CPUs", overview.cpu_model, overview.cpu_cores)
                    />
                    <Fact
                        label="Memory"
                        value=format!(
                            "{} used of {}",
                            format_bytes(memory_used),
                            format_bytes(overview.memory_total_bytes)
                        )
                    />
                    <Fact label="Swap" value=swap_value />
                </dl>
            </section>
        </div>
    }
    .into_any()
}
