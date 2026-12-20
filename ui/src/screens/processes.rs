use leptos::prelude::*;
use leptos::task::spawn_local;
use serde::Serialize;
use stacer_plus_shared::ProcessItem;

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
            return (Vec::new(), 0usize, 0u64);
        };
        let query = search.get().trim().to_lowercase();
        let mode = sort.get();
        let total = items.len();
        let total_memory: u64 = items.iter().map(|item| item.memory_bytes).sum();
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
        (items, total, total_memory)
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
                subtitle="Running processes sorted by resource use. Refreshes every three seconds while this page is open."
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
                        <p class="mono-text confirm-command">{process.cmd.clone()}</p>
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
                        {move || {
                            let (items, total, total_memory) = filtered.get();
                            format!(
                                "{} of {} processes · {} memory in use",
                                items.len(),
                                total,
                                format_bytes(total_memory)
                            )
                        }}
                    </span>
                </div>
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
                    let (items, _, _) = filtered.get();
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
                                            <th scope="col">"User"</th>
                                            <th scope="col" class="num">"CPU"</th>
                                            <th scope="col" class="num">"Memory"</th>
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
    view! {
        <tr class=move || if is_busy() { "is-busy" } else { "" }>
            <td class="pid-cell">{pid}</td>
            <td>
                <div class="process-name">
                    <span class="process-title">{process.name.clone()}</span>
                    <span class="process-cmd mono-text">{process.cmd.clone()}</span>
                </div>
            </td>
            <td class="process-user">{process.user.clone()}</td>
            <td class="num mono-text">{format!("{:.1}%", process.cpu_usage)}</td>
            <td class="num mono-text">{format_bytes(process.memory_bytes)}</td>
            <td><span class="badge badge--soft">{process.status.clone()}</span></td>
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
