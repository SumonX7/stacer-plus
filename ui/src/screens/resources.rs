use leptos::prelude::*;
use stacer_plus_shared::{CpuCoreInfo, DiskInfo, NetworkStats, SystemMetrics};

use super::overview::{
    cpu_topology, disk_percent, primary_disk, signal_level, MetricsWarning, THRESHOLDS,
};
use crate::components::{ErrorPanel, PageHead, SkeletonRows};
use crate::format::{format_bytes, format_percent, format_uptime, pluralize};
use crate::icons::Icon;
use crate::state::{AppState, LastSample};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_rate_is_distinct_from_a_measured_idle_link() {
        assert_eq!(format_rate(None), "Unavailable");
        assert_eq!(format_rate(Some(0)), "0 B/s");
        assert_eq!(format_rate(Some(1024)), "1.0 KiB/s");
    }

    #[test]
    fn both_resources_indicators_match_dashboard_thresholds() {
        for (percent, tone) in [
            (70, ""),
            (74, ""),
            (75, "--warm"),
            (89, "--warm"),
            (90, "--hot"),
        ] {
            let bar = meter_fill_class(percent);
            let pill = pill_tone_class(percent);
            assert_eq!(
                bar.split_whitespace()
                    .nth(1)
                    .unwrap_or_default()
                    .contains("--"),
                !tone.is_empty()
            );
            assert!(bar.ends_with(tone));
            assert_eq!(
                pill.split_whitespace()
                    .nth(1)
                    .unwrap_or_default()
                    .contains("--"),
                !tone.is_empty()
            );
            assert!(pill.ends_with(tone));
            assert_eq!(core_tone_class(percent).contains("--"), !tone.is_empty());
            assert!(core_tone_class(percent).ends_with(tone));
        }
    }
}

#[component]
pub fn ResourcesScreen(state: AppState) -> impl IntoView {
    view! {
        <div class="screen res-screen">
            <PageHead
                title="Resources"
                subtitle=format!("Sampling every two seconds. {THRESHOLDS}.")
            >
                <button
                    type="button"
                    class="btn btn--ghost"
                    disabled=move || state.metrics_busy.get()
                    on:click=move |_| state.reload_metrics()
                >
                    <Icon name="refresh" size=18 />
                    "Refresh"
                </button>
            </PageHead>
            <MetricsWarning state />
            {move || match state.metrics.get() {
                LastSample { data: None, error: None } => view! { <SkeletonRows rows=6 /> }.into_any(),
                LastSample { data: None, error: Some(error) } => view! {
                    <ErrorPanel
                        title="Could not read live resources".to_string()
                        message=error.message.clone()
                        detail=error.detail.clone()
                        on_retry=Callback::new(move |_| state.reload_metrics())
                    />
                }
                .into_any(),
                LastSample { data: Some(metrics), .. } => ready_resources(metrics),
            }}
        </div>
    }
}

fn clamp_percent(value: f32) -> u32 {
    if value.is_finite() {
        value.round().clamp(0.0, 100.0) as u32
    } else {
        0
    }
}

fn format_rate(bytes: Option<u64>) -> String {
    bytes
        .map(|value| format!("{}/s", format_bytes(value)))
        .unwrap_or_else(|| "Unavailable".into())
}

fn meter_fill_class(percent: u32) -> &'static str {
    match signal_level(percent) {
        2 => "res-bar-fill res-bar-fill--hot",
        1 => "res-bar-fill res-bar-fill--warm",
        _ => "res-bar-fill",
    }
}

fn pill_tone_class(percent: u32) -> &'static str {
    match signal_level(percent) {
        2 => "res-pill res-pill--hot",
        1 => "res-pill res-pill--warm",
        _ => "res-pill",
    }
}

fn core_tone_class(percent: u32) -> &'static str {
    match signal_level(percent) {
        2 => "res-core-pct res-core-pct--hot",
        1 => "res-core-pct res-core-pct--warm",
        _ => "res-core-pct",
    }
}

fn progress_bar(label: String, percent: u32, compact: bool) -> impl IntoView {
    let track_class = if compact {
        "res-bar res-bar--sm"
    } else {
        "res-bar"
    };
    view! {
        <div
            class=track_class
            role="progressbar"
            aria-label=label
            aria-valuemin="0"
            aria-valuemax="100"
            aria-valuenow=percent.to_string()
        >
            <span class=meter_fill_class(percent) style=format!("width: {}%", percent.min(100))></span>
        </div>
    }
}

fn core_card(core: CpuCoreInfo) -> impl IntoView {
    let percent = clamp_percent(core.usage);
    let freq_text =
        (core.frequency > 0).then(|| format!("{:.2} GHz", core.frequency as f64 / 1000.0));
    let aria_label = format!("{} usage", core.name);
    let pct_class = core_tone_class(percent);
    view! {
        <div class="res-core">
            <div class="res-core-head">
                <span class="res-core-name">{core.name}</span>
                <span class="res-core-readout">
                    <span class=pct_class>{format!("{percent}%")}</span>
                    {freq_text.map(|freq| view! { <span class="res-core-freq">{freq}</span> })}
                </span>
            </div>
            {progress_bar(aria_label, percent, true)}
        </div>
    }
}

fn disk_card(disk: DiskInfo) -> impl IntoView {
    let percent = disk_percent(&disk);
    let title = format!(
        "{}{}",
        disk.name,
        if disk.is_removable {
            " (removable)"
        } else {
            ""
        }
    );
    let aria_label = format!("{} usage", disk.mount_point);
    view! {
        <div class="res-disk">
            <div class="res-disk-head">
                <div class="res-disk-id">
                    <span class="res-disk-dev mono-text">{title}</span>
                    <span class="res-disk-mount">
                        <span class="mono-text">{disk.mount_point}</span>
                        <span class="res-fs-tag">{disk.file_system}</span>
                    </span>
                </div>
                <div class="res-disk-stats">
                    <span class="res-disk-pct">{format!("{percent}%")}</span>
                    <span class="res-disk-space">
                        {format!("{} used of {}", format_bytes(disk.used_space), format_bytes(disk.total_space))}
                    </span>
                </div>
            </div>
            {progress_bar(aria_label, percent, false)}
            <span class="res-sum-sub">{format!("{} available · {} reserved",
                format_bytes(disk.available_space), format_bytes(disk.reserved_space))}</span>
        </div>
    }
}

fn network_row(net: NetworkStats) -> impl IntoView {
    let is_active = net.is_active;
    let row_class = if is_active {
        "res-net-row"
    } else {
        "res-net-row res-net-row--idle"
    };
    view! {
        <li class=row_class>
            <div class="res-net-id">
                <span class="res-net-name mono-text">{net.interface_name}</span>
                <span class=if is_active { "res-net-state res-net-state--active" } else { "res-net-state" }>
                    {if is_active { "Active" } else { "Idle" }}
                </span>
            </div>
            <div class="res-net-totals">
                <span>{format!("↓ {}", format_bytes(net.rx_bytes))}</span>
                <span>{format!("↑ {}", format_bytes(net.tx_bytes))}</span>
            </div>
            <span class="res-net-packets">
                {format!("{} rx, {} tx packets", net.rx_packets, net.tx_packets)}
            </span>
        </li>
    }
}

fn ready_resources(metrics: SystemMetrics) -> AnyView {
    let cpu_percent = clamp_percent(metrics.cpu_overall_usage);
    let mem_percent = format_percent(metrics.used_memory, metrics.total_memory);
    let swap_percent = format_percent(metrics.used_swap, metrics.total_swap);
    let uptime = format_uptime(metrics.uptime_secs);
    let core_count = metrics.cpu_cores.len();
    let disk_count = metrics.disks.len();
    let net_count = metrics.networks.len();
    let active_net_count = metrics.networks.iter().filter(|net| net.is_active).count();

    let storage_disk = primary_disk(&metrics.disks);
    let net_summary_sub = if net_count == 0 {
        "No network interfaces".to_string()
    } else if active_net_count == 0 {
        format!(
            "0 active of {}",
            pluralize(net_count, "interface", "interfaces")
        )
    } else if active_net_count == net_count {
        pluralize(net_count, "active interface", "active interfaces")
    } else {
        format!("{active_net_count} active of {net_count} interfaces")
    };

    let topology = cpu_topology(metrics.cpu_physical_cores, metrics.cpu_threads);
    let cpu_panel_sub = format!("{} · {topology}", metrics.cpu_model);

    let summary_strip = view! {
        <section class="panel res-summary" aria-label="Resource summary">
            <div class="res-sum-cell">
                <span class="res-sum-label">"Processor"</span>
                <div class="res-sum-main">
                    <span class="res-sum-value">{format!("{cpu_percent}%")}</span>
                    <span class="res-sum-side">{format!("Up {uptime}")}</span>
                </div>
                {progress_bar("Processor usage".to_string(), cpu_percent, true)}
                <span class="res-sum-sub">{topology}</span>
            </div>
            <div class="res-sum-cell">
                <span class="res-sum-label">"Memory"</span>
                <div class="res-sum-main">
                    <span class="res-sum-value">{format!("{mem_percent}%")}</span>
                    <span class="res-sum-side">{format!("{} / {}", format_bytes(metrics.used_memory), format_bytes(metrics.total_memory))}</span>
                </div>
                {progress_bar("Memory usage".to_string(), mem_percent, true)}
                <span class="res-sum-sub">{format!("{} available", format_bytes(metrics.available_memory))}</span>
            </div>
            <div class="res-sum-cell">
                {match storage_disk {
                    Some(disk) => {
                        let percent = disk_percent(disk);
                        view! {
                            <span class="res-sum-label">{format!("Storage on {}", disk.mount_point)}</span>
                            <div class="res-sum-main">
                                <span class="res-sum-value">{format!("{percent}%")}</span>
                                <span class="res-sum-side">{format!("{} / {}", format_bytes(disk.used_space), format_bytes(disk.total_space))}</span>
                            </div>
                            {progress_bar(format!("{} storage usage", disk.mount_point), percent, true)}
                            <span class="res-sum-sub">{format!("{} available · {} reserved",
                                format_bytes(disk.available_space), format_bytes(disk.reserved_space))}</span>
                        }.into_any()
                    }
                    None => view! {
                        <span class="res-sum-label">"Storage"</span>
                        <span class="res-sum-sub">"Unavailable"</span>
                    }.into_any(),
                }}
            </div>
            <div class="res-sum-cell">
                <span class="res-sum-label">"Network"</span>
                <div class="res-sum-rates">
                    <span class="res-sum-rate">
                        <span class="res-rate-dir">"↓"</span>
                        <span>{format_rate(metrics.current_download_speed)}</span>
                    </span>
                    <span class="res-sum-rate">
                        <span class="res-rate-dir">"↑"</span>
                        <span>{format_rate(metrics.current_upload_speed)}</span>
                    </span>
                </div>
                <span class="res-sum-sub">{net_summary_sub.clone()}</span>
            </div>
        </section>
    };

    let cpu_panel = view! {
        <section class="panel res-panel">
            <header class="panel-head">
                <div>
                    <h2>"Processor"</h2>
                    <p class="panel-sub">{cpu_panel_sub}</p>
                </div>
                <span class=pill_tone_class(cpu_percent)>{format!("{cpu_percent}% overall")}</span>
            </header>
            <div class="res-body">
                {if core_count == 0 {
                    view! { <p class="muted-note">"Usage per logical CPU is unavailable."</p> }.into_any()
                } else {
                    view! {
                        <div class="res-core-grid">
                            {metrics.cpu_cores.into_iter().map(core_card).collect::<Vec<_>>()}
                        </div>
                    }
                    .into_any()
                }}
            </div>
        </section>
    };

    let memory_panel = view! {
        <section class="panel res-panel">
            <header class="panel-head">
                <div>
                    <h2>"Memory and swap"</h2>
                    <p class="panel-sub">"Physical RAM and swap reported by the kernel"</p>
                </div>
                <span class=pill_tone_class(mem_percent)>{format!("{mem_percent}%")}</span>
            </header>
            <div class="res-body res-body--memory">
                <div class="res-mem-block">
                    <div class="res-mem-head">
                        <span class="res-mem-title">"RAM"</span>
                        <span class="res-mem-val">{format!("{} of {}", format_bytes(metrics.used_memory), format_bytes(metrics.total_memory))}</span>
                    </div>
                    {progress_bar("RAM usage".to_string(), mem_percent, false)}
                    <dl class="res-mem-stats">
                        <div class="res-mem-stat">
                            <dt>"Used"</dt>
                            <dd>{format_bytes(metrics.used_memory)}</dd>
                        </div>
                        <div class="res-mem-stat">
                            <dt>"Available"</dt>
                            <dd>{format_bytes(metrics.available_memory)}</dd>
                        </div>
                        <div class="res-mem-stat">
                            <dt>"Total"</dt>
                            <dd>{format_bytes(metrics.total_memory)}</dd>
                        </div>
                    </dl>
                </div>
                <div class="res-mem-block res-mem-block--swap">
                    <div class="res-mem-head">
                        <span class="res-mem-title">"Swap"</span>
                        <span class="res-mem-val">
                            {if metrics.total_swap > 0 {
                                format!("{} of {}", format_bytes(metrics.used_swap), format_bytes(metrics.total_swap))
                            } else {
                                "Not configured".to_string()
                            }}
                        </span>
                    </div>
                    {(metrics.total_swap > 0).then(|| view! {
                        {progress_bar("Swap usage".to_string(), swap_percent, false)}
                        <dl class="res-mem-stats">
                            <div class="res-mem-stat">
                                <dt>"Used"</dt>
                                <dd>{format_bytes(metrics.used_swap)}</dd>
                            </div>
                            <div class="res-mem-stat">
                                <dt>"Free"</dt>
                                <dd>{format_bytes(metrics.free_swap)}</dd>
                            </div>
                            <div class="res-mem-stat">
                                <dt>"Total"</dt>
                                <dd>{format_bytes(metrics.total_swap)}</dd>
                            </div>
                        </dl>
                    })}
                </div>
            </div>
        </section>
    };

    let network_panel = view! {
        <section class="panel res-panel">
            <header class="panel-head">
                <div>
                    <h2>"Network"</h2>
                    <p class="panel-sub">"Rates and totals count physical interfaces only. Counters can reset when a link reconnects."</p>
                </div>
            </header>
            <div class="res-body res-body--network">
                <div class="res-net-summary">
                    <div class="res-net-box">
                        <span class="res-net-box-label">"Download"</span>
                        <span class="res-net-box-val">{format_rate(metrics.current_download_speed)}</span>
                        <span class="res-net-box-sub">{metrics.total_received_bytes.map(|n| format!("{} received", format_bytes(n))).unwrap_or_else(|| "Total unavailable".into())}</span>
                    </div>
                    <div class="res-net-box">
                        <span class="res-net-box-label">"Upload"</span>
                        <span class="res-net-box-val">{format_rate(metrics.current_upload_speed)}</span>
                        <span class="res-net-box-sub">{metrics.total_transmitted_bytes.map(|n| format!("{} sent", format_bytes(n))).unwrap_or_else(|| "Total unavailable".into())}</span>
                    </div>
                </div>
                {if net_count == 0 {
                    view! { <p class="muted-note">"No network interfaces were reported."</p> }.into_any()
                } else {
                    view! {
                        <ul class="res-net-list">
                            {metrics.networks.into_iter().map(network_row).collect::<Vec<_>>()}
                        </ul>
                    }
                    .into_any()
                }}
            </div>
        </section>
    };

    let disk_grid_class = if disk_count == 1 {
        "res-disk-grid res-disk-grid--single"
    } else {
        "res-disk-grid"
    };
    let disks_panel = view! {
        <section class="panel res-panel">
            <header class="panel-head">
                <div>
                    <h2>"Storage"</h2>
                    <p class="panel-sub">{format!("{} reported (subvolumes grouped per volume)", pluralize(disk_count, "volume", "volumes"))}</p>
                </div>
            </header>
            <div class="res-body">
                {if disk_count == 0 {
                    view! { <p class="muted-note">"No mounted volumes were reported."</p> }.into_any()
                } else {
                    view! {
                        <div class=disk_grid_class>
                            {metrics.disks.into_iter().map(disk_card).collect::<Vec<_>>()}
                        </div>
                    }
                    .into_any()
                }}
            </div>
        </section>
    };

    view! {
        {summary_strip}
        {cpu_panel}
        <div class="res-pair">
            {memory_panel}
            {network_panel}
        </div>
        {disks_panel}
    }
    .into_any()
}
