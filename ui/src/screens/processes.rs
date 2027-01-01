use leptos::prelude::*;
use leptos::task::spawn_local;
use serde::Serialize;
use stacer_plus_shared::ProcessItem;

use super::overview::MetricsWarning;
use crate::bridge;
use crate::components::{ErrorPanel, PageHead, SkeletonRows, Spinner};
use crate::format::{format_bytes, format_uptime};
use crate::icons::Icon;
use crate::state::{self, AppState, Load, Route, ToastTone};

#[derive(Clone, Copy, PartialEq, Eq)]
enum SortMode {
    Cpu,
    Memory,
    Name,
    Pid,
}

#[derive(Serialize)]
struct KillArgs {
    pid: u32,
    force: bool,
}

fn display_command(cmd: String) -> String {
    if cmd.trim().is_empty() {
        "Command line unavailable".to_string()
    } else {
        cmd
    }
}

fn process_status(status: &str) -> &'static str {
    match status {
        "Run" => "Running",
        "Sleep" => "Sleeping",
        "Stop" => "Stopped",
        "Tracing" => "Tracing stop",
        "UninterruptibleDiskSleep" => "Waiting for I/O",
        "LockBlocked" => "Waiting for lock",
        "Wakekill" => "Waking to exit",
        "Waking" => "Waking",
        "Idle" => "Idle",
        "Parked" => "Parked",
        "Dead" => "Dead",
        "Zombie" => "Zombie",
        _ => "Unknown",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn process_status_explains_kernel_states() {
        assert_eq!(process_status("Run"), "Running");
        assert_eq!(process_status("Sleep"), "Sleeping");
        assert_eq!(
            process_status("UninterruptibleDiskSleep"),
            "Waiting for I/O"
        );
        assert_eq!(process_status("Unknown(63)"), "Unknown");
    }
}

#[component]
pub fn ProcessesScreen(state: AppState) -> impl IntoView {
    let search = RwSignal::new(String::new());
    let sort = RwSignal::new(SortMode::Cpu);
    let auto = RwSignal::new(true);
    let busy = RwSignal::new(Option::<u32>::None);
    let target = RwSignal::new(Option::<ProcessItem>::None);

    let alive = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(true));
    let alive_cleanup = alive.clone();
    on_cleanup(move || alive_cleanup.store(false, std::sync::atomic::Ordering::Relaxed));
    spawn_local(async move {
        loop {
            gloo_timers::future::TimeoutFuture::new(3_000).await;
            if !alive.load(std::sync::atomic::Ordering::Relaxed) {
                break;
            }
            if state.route.get_untracked() != Route::Processes
                || !auto.get_untracked()
                || busy.get_untracked().is_some()
            {
                continue;
            }
            if let Ok(items) = state::fetch_processes().await {
                state.processes.set(Load::Ready(items));
            }
        }
    });

    let filtered = Memo::new(move |_| {
        let Load::Ready(items) = state.processes.get() else {
            return (Vec::new(), 0usize);
        };
        let query = search.get().trim().to_lowercase();
        let mode = sort.get();
        let total = items.len();
        let mut items: Vec<ProcessItem> = items
            .into_iter()
            .filter(|item| {
                query.is_empty()
                    || item.name.to_lowercase().contains(&query)
                    || item.cmd.to_lowercase().contains(&query)
                    || item.user.to_lowercase().contains(&query)
                    || item.pid.to_string() == query
            })
            .collect();
        match mode {
            SortMode::Cpu => items.sort_by(|a, b| {
                b.cpu_usage
                    .partial_cmp(&a.cpu_usage)
                    .unwrap_or(std::cmp::Ordering::Equal)
                    .then_with(|| b.memory_bytes.cmp(&a.memory_bytes))
            }),
            SortMode::Memory => items.sort_by(|a, b| b.memory_bytes.cmp(&a.memory_bytes)),
            SortMode::Name => items.sort_by(|a, b| {
                a.name
                    .to_lowercase()
                    .cmp(&b.name.to_lowercase())
                    .then_with(|| a.pid.cmp(&b.pid))
            }),
            SortMode::Pid => items.sort_by(|a, b| a.pid.cmp(&b.pid)),
        }
        (items, total)
    });

    let kill = move |pid: u32, name: String, force: bool| {
        if busy.get_untracked().is_some() {
            return;
        }
        target.set(None);
        busy.set(Some(pid));
        spawn_local(async move {
            let payload = KillArgs { pid, force };
            let result = bridge::call_ok("kill_process", bridge::args(&payload)).await;
            busy.set(None);
            match result {
                Ok(()) => {
                    state.toast(
                        format!(
                            "{} sent to {} ({})",
                            if force { "SIGKILL" } else { "SIGTERM" },
                            name,
                            pid
                        ),
                        ToastTone::Success,
                    );
                    state.reload_processes();
                }
                Err(error) => state.toast(error.message, ToastTone::Error),
            }
        });
    };

    view! {
        <div class="screen">
            <PageHead
                title="Processes"
                subtitle="User threads are grouped with their process. Auto-refresh checks every three seconds."
            >
                <button
                    type="button"
                    class=move || format!("btn btn--ghost{}", if auto.get() { " is-pressed" } else { "" })
                    aria-pressed=move || auto.get().to_string()
                    on:click=move |_| auto.update(|value| *value = !*value)
                >
                    {move || if auto.get() { "Auto-refresh: on" } else { "Auto-refresh: off" }}
                </button>
                <button
                    type="button"
                    class="btn btn--ghost"
                    disabled=move || matches!(state.processes.get(), Load::Loading)
                    on:click=move |_| state.reload_processes()
                >
                    <Icon name="refresh" size=18 />
                    "Refresh"
                </button>
            </PageHead>

            {move || target.get().map(|process| {
                view! {
                    <section class="panel confirm-panel" role="alertdialog" aria-label="Confirm ending process">
                        <h2>{format!("End {} (PID {})?", process.name, process.pid)}</h2>
                        <p class="mono-text confirm-command">{display_command(process.cmd)}</p>
                        <p>"Unsaved work in this program will be lost. End asks the process to quit; Force kill stops it immediately."</p>
                        <div class="confirm-actions">
                            <button
                                type="button"
                                class="btn btn--secondary"
                                on:click={
                                    let pid = process.pid;
                                    let name = process.name.clone();
                                    move |_| kill(pid, name.clone(), false)
                                }
                            >
                                "End process"
                            </button>
                            <button
                                type="button"
                                class="btn btn--danger"
                                on:click={
                                    let pid = process.pid;
                                    let name = process.name.clone();
                                    move |_| kill(pid, name.clone(), true)
                                }
                            >
                                "Force kill"
                            </button>
                            <button
                                type="button"
                                class="btn btn--ghost"
                                on:click=move |_| target.set(None)
                            >
                                "Cancel"
                            </button>
                        </div>
                    </section>
                }
            })}

            <MetricsWarning state />
            <div class="panel toolbar-panel">
                <div class="toolbar-row">
                    <div class="search-field">
                        <span class="search-icon" aria-hidden="true"><Icon name="search" size=18 /></span>
                        <input
                            type="search"
                            class="search-input"
                            placeholder="Filter by name, command, user or PID"
                            aria-label="Filter processes"
                            prop:value=move || search.get()
                            on:input=move |event| search.set(event_target_value(&event))
                        />
                    </div>
                    <label class="sort-field">
                    <span class="sort-label">"Sort"</span>
                    <select
                        class="select"
                        prop:value=move || match sort.get() {
                            SortMode::Cpu => "cpu",
                            SortMode::Memory => "memory",
                            SortMode::Name => "name",
                            SortMode::Pid => "pid",
                        }
                        on:change=move |event| {
                            sort.set(match event_target_value(&event).as_str() {
                                "memory" => SortMode::Memory,
                                "name" => SortMode::Name,
                                "pid" => SortMode::Pid,
                                _ => SortMode::Cpu,
                            });
                        }
                    >
                        <option value="cpu">"CPU use"</option>
                        <option value="memory">"Memory use"</option>
                        <option value="name">"Name"</option>
                        <option value="pid">"PID"</option>
                    </select>
                </label>
                </div>
                <div class="toolbar-row toolbar-row--secondary">
                    <span class="result-count">
                        {move || state.processes.with(|load| matches!(load, Load::Ready(_))).then(|| {
                            filtered.with(|(items, total)| format!("{} of {total} processes · ", items.len()))
                        })}
                        {move || state.metrics.with(|sample| match &sample.data {
                            Some(m) => format!("System RAM: {} used of {}", format_bytes(m.used_memory), format_bytes(m.total_memory)),
                            None => "System RAM unavailable".into(),
                        })}
                    </span>
                </div>
                <p class="panel-sub">"Resident memory (RSS) includes shared pages. Adding process values can count the same memory more than once."</p>
            </div>

            {move || match state.processes.get() {
                Load::Loading => view! { <SkeletonRows rows=8 /> }.into_any(),
                Load::Failed(error) => view! {
                    <ErrorPanel
                        title="Could not list processes".to_string()
                        message=error.message.clone()
                        detail=error.detail.clone()
                        on_retry=Callback::new(move |_| state.reload_processes())
                    />
                }
                .into_any(),
                Load::Ready(_) => {
                    let (items, _) = filtered.get();
                    if items.is_empty() {
                        view! {
                            <div class="panel state-panel">
                                <Icon name="activity" size=32 />
                                <h2>"No matching processes"</h2>
                                <p>"No running process matches the current filter."</p>
                            </div>
                        }.into_any()
                    } else {
                        view! {
                            <div class="table-wrap">
                                <table class="data-table">
                                    <thead>
                                        <tr>
                                            <th scope="col" class="pid-col">"PID"</th>
                                            <th scope="col">"Process"</th>
                                            <th scope="col">"User ID"</th>
                                            <th scope="col" class="num" title="100% is one logical CPU. A process can use more than one.">"CPU"</th>
                                            <th scope="col" class="num">"RSS"</th>
                                            <th scope="col">"Status"</th>
                                            <th scope="col">"Uptime"</th>
                                            <th scope="col"><span class="sr-only">"Actions"</span></th>
                                        </tr>
                                    </thead>
                                    <tbody>
                                        {items.into_iter().map(|process| process_row(process, busy, target)).collect::<Vec<_>>()}
                                    </tbody>
                                </table>
                            </div>
                        }.into_any()
                    }
                }
            }}
        </div>
    }
}

fn process_row(
    process: ProcessItem,
    busy: RwSignal<Option<u32>>,
    target: RwSignal<Option<ProcessItem>>,
) -> AnyView {
    let pid = process.pid;
    let is_busy = move || busy.get() == Some(pid);
    let click_process = process.clone();
    let command = display_command(process.cmd);
    view! {
        <tr class=move || if is_busy() { "is-busy" } else { "" }>
            <td class="pid-cell">{pid}</td>
            <td>
                <div class="process-name">
                    <span class="process-title">{process.name.clone()}</span>
                    <span class="process-cmd mono-text" title=command.clone()>{command.clone()}</span>
                </div>
            </td>
            <td class="process-user">{process.user.clone()}</td>
            <td class="num mono-text">{format!("{:.1}%", process.cpu_usage)}</td>
            <td class="num mono-text">{format_bytes(process.memory_bytes)}</td>
            <td><span class="badge badge--soft">{process_status(&process.status)}</span></td>
            <td class="mono-text cell-nowrap">{format_uptime(process.run_time_secs)}</td>
            <td class="row-actions">
                {move || if is_busy() {
                    view! { <Spinner /> }.into_any()
                } else {
                    let chosen = click_process.clone();
                    view! {
                        <button
                            type="button"
                            class="btn btn--ghost btn--sm"
                            disabled=pid <= 1
                            on:click=move |_| target.set(Some(chosen.clone()))
                        >
                            "End"
                        </button>
                    }.into_any()
                }}
            </td>
        </tr>
    }
    .into_any()
}
