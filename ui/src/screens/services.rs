use leptos::prelude::*;
use leptos::task::spawn_local;
use serde::Serialize;
use stacer_plus_shared::ServiceItem;

use crate::bridge;
use crate::components::{ErrorPanel, PageHead, SkeletonRows, Spinner};
use crate::icons::Icon;
use crate::state::{AppState, Load, ToastTone};

#[derive(Clone, Copy, PartialEq, Eq)]
enum ServiceFilter {
    All,
    Running,
    Stopped,
}

#[derive(Serialize)]
struct ServiceAction {
    unit: String,
    action: String,
}

#[component]
pub fn ServicesScreen(state: AppState) -> impl IntoView {
    let search = RwSignal::new(String::new());
    let filter = RwSignal::new(ServiceFilter::All);
    let busy = RwSignal::new(Option::<String>::None);

    let filtered = Memo::new(move |_| {
        let Load::Ready(items) = state.services.get() else {
            return Vec::new();
        };
        let query = search.get().trim().to_lowercase();
        let current = filter.get();
        items
            .into_iter()
            .filter(|service| {
                let running = service.active == "active";
                match current {
                    ServiceFilter::All => {}
                    ServiceFilter::Running if !running => return false,
                    ServiceFilter::Stopped if running => return false,
                    _ => {}
                }
                query.is_empty()
                    || service.unit.to_lowercase().contains(&query)
                    || service.description.to_lowercase().contains(&query)
            })
            .collect::<Vec<ServiceItem>>()
    });

    let counts = Memo::new(move |_| {
        let Load::Ready(items) = state.services.get() else {
            return (0usize, 0usize);
        };
        let running = items.iter().filter(|item| item.active == "active").count();
        (items.len(), running)
    });

    let perform = move |unit: String, action: &'static str| {
        if busy.get_untracked().is_some() {
            return;
        }
        busy.set(Some(unit.clone()));
        spawn_local(async move {
            let payload = ServiceAction {
                unit: unit.clone(),
                action: action.to_string(),
            };
            let result = bridge::call::<String>("toggle_service", bridge::args(&payload)).await;
            busy.set(None);
            match result {
                Ok(message) => {
                    state.toast(message, ToastTone::Success);
                    state.reload_services();
                }
                Err(error) => state.toast(error.message, ToastTone::Error),
            }
        });
    };

    view! {
        <div class="screen">
            <PageHead
                title="Services"
                subtitle="Start, stop, enable or disable systemd services. Changing system units asks for administrator permission."
            >
                <button
                    type="button"
                    class="btn btn--ghost"
                    disabled=move || matches!(state.services.get(), Load::Loading)
                    on:click=move |_| state.reload_services()
                >
                    <Icon name="refresh" size=18 />
                    "Refresh"
                </button>
            </PageHead>

            <div class="panel toolbar-panel">
                <div class="toolbar-row">
                    <div class="search-field">
                        <span class="search-icon" aria-hidden="true"><Icon name="search" size=18 /></span>
                        <input
                            type="search"
                            class="search-input"
                            placeholder="Filter services"
                            aria-label="Filter services"
                            prop:value=move || search.get()
                            on:input=move |event| search.set(event_target_value(&event))
                        />
                    </div>
                    <div class="segmented" role="group" aria-label="Filter by state">
                    <button
                        type="button"
                        class="segmented-btn"
                        class:is-active=move || filter.get() == ServiceFilter::All
                        aria-pressed=move || (filter.get() == ServiceFilter::All).to_string()
                        on:click=move |_| filter.set(ServiceFilter::All)
                    >
                        "All"
                    </button>
                    <button
                        type="button"
                        class="segmented-btn"
                        class:is-active=move || filter.get() == ServiceFilter::Running
                        aria-pressed=move || (filter.get() == ServiceFilter::Running).to_string()
                        on:click=move |_| filter.set(ServiceFilter::Running)
                    >
                        {move || format!("Running ({})", counts.get().1)}
                    </button>
                    <button
                        type="button"
                        class="segmented-btn"
                        class:is-active=move || filter.get() == ServiceFilter::Stopped
                        aria-pressed=move || (filter.get() == ServiceFilter::Stopped).to_string()
                        on:click=move |_| filter.set(ServiceFilter::Stopped)
                    >
                        {move || format!("Stopped ({})", counts.get().0.saturating_sub(counts.get().1))}
                    </button>
                    </div>
                </div>
            </div>

            {move || match state.services.get() {
                Load::Loading => view! { <SkeletonRows rows=8 /> }.into_any(),
                Load::Failed(error) => view! {
                    <ErrorPanel
                        title="Could not list services".to_string()
                        message=error.message.clone()
                        detail=error.detail.clone()
                        on_retry=Callback::new(move |_| state.reload_services())
                    />
                }
                .into_any(),
                Load::Ready(_) => {
                    let items = filtered.get();
                    if items.is_empty() {
                        view! {
                            <div class="panel state-panel">
                                <Icon name="settings" size=32 />
                                <h2>"No services"</h2>
                                <p>"No systemd services match the current filter."</p>
                            </div>
                        }.into_any()
                    } else {
                        view! {
                            <div class="card-list">
                                {items.into_iter().map(|service| {
                                    service_row(service, busy, perform)
                                }).collect::<Vec<_>>()}
                            </div>
                        }.into_any()
                    }
                }
            }}
        </div>
    }
}

fn service_row(
    service: ServiceItem,
    busy: RwSignal<Option<String>>,
    perform: impl Fn(String, &'static str) + Copy + Send + Sync + 'static,
) -> AnyView {
    let unit = service.unit.clone();
    let is_busy = Memo::new({
        let unit = unit.clone();
        move |_| busy.get().as_deref() == Some(unit.as_str())
    });
    let running = service.active == "active";
    let failed = service.active == "failed" || service.sub == "failed";
    let state_tone = if failed {
        "badge badge--danger"
    } else if running {
        "badge badge--ok"
    } else {
        "badge badge--muted"
    };
    let unit_start = unit.clone();
    let unit_stop = unit.clone();
    let unit_restart = unit.clone();
    let unit_enable = unit.clone();
    let unit_disable = unit.clone();
    view! {
        <article class="card-list-item service-item">
            <div class="service-main">
                <div class="service-head">
                    <h3 class="mono-text">{service.unit.clone()}</h3>
                    <span class=state_tone>{service.active.clone()}</span>
                    {if service.is_enabled {
                        view! { <span class="badge badge--info">"Enabled"</span> }.into_any()
                    } else {
                        view! { <span class="badge badge--muted">"Disabled"</span> }.into_any()
                    }}
                </div>
                {if !service.description.is_empty() {
                    view! { <p class="service-desc">{service.description.clone()}</p> }.into_any()
                } else {
                    ().into_any()
                }}
                <p class="service-sub">{format!("{} · {}", service.load, service.sub)}</p>
            </div>
            <div class="service-actions">
                {move || if is_busy.get() {
                    view! { <Spinner /> }.into_any()
                } else {
                    ().into_any()
                }}
                {if running {
                    view! {
                        <button
                            type="button"
                            class="btn btn--ghost btn--sm"
                            disabled=move || is_busy.get()
                            on:click=move |_| perform(unit_stop.clone(), "stop")
                        >
                            "Stop"
                        </button>
                        <button
                            type="button"
                            class="btn btn--ghost btn--sm"
                            disabled=move || is_busy.get()
                            on:click=move |_| perform(unit_restart.clone(), "restart")
                        >
                            "Restart"
                        </button>
                    }.into_any()
                } else {
                    view! {
                        <button
                            type="button"
                            class="btn btn--ghost btn--sm"
                            disabled=move || is_busy.get()
                            on:click=move |_| perform(unit_start.clone(), "start")
                        >
                            "Start"
                        </button>
                    }.into_any()
                }}
                {if service.is_enabled {
                    view! {
                        <button
                            type="button"
                            class="btn btn--ghost btn--sm"
                            disabled=move || is_busy.get()
                            on:click=move |_| perform(unit_disable.clone(), "disable")
                        >
                            "Disable"
                        </button>
                    }.into_any()
                } else {
                    view! {
                        <button
                            type="button"
                            class="btn btn--ghost btn--sm"
                            disabled=move || is_busy.get()
                            on:click=move |_| perform(unit_enable.clone(), "enable")
                        >
                            "Enable"
                        </button>
                    }.into_any()
                }}
            </div>
        </article>
    }
    .into_any()
}
