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
    Active,
    Other,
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
                    ServiceFilter::Active if !running => return false,
                    ServiceFilter::Other if running => return false,
                    _ => {}
                }
                query.is_empty()
                    || service.unit.to_lowercase().contains(&query)
                    || service.unit_file_state.contains(&query)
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
                Err(error) if error.code == "cancelled" => {
                    state.toast(error.message, ToastTone::Info)
                }
                Err(error) => state.toast(error.message, ToastTone::Error),
            }
        });
    };

    view! {
        <div class="screen">
            <PageHead
                title="Services"
                subtitle="Stop, restart and disable actions require confirmation. Changing system services may require administrator permission."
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
                        class:is-active=move || filter.get() == ServiceFilter::Active
                        aria-pressed=move || (filter.get() == ServiceFilter::Active).to_string()
                        on:click=move |_| filter.set(ServiceFilter::Active)
                    >
                        {move || if matches!(state.services.get(), Load::Ready(_)) {
                            format!("Active ({})", counts.get().1)
                        } else { "Active".to_string() }}
                    </button>
                    <button
                        type="button"
                        class="segmented-btn"
                        class:is-active=move || filter.get() == ServiceFilter::Other
                        aria-pressed=move || (filter.get() == ServiceFilter::Other).to_string()
                        on:click=move |_| filter.set(ServiceFilter::Other)
                    >
                        {move || if matches!(state.services.get(), Load::Ready(_)) {
                            format!("Other states ({})", counts.get().0.saturating_sub(counts.get().1))
                        } else { "Other states".to_string() }}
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

fn service_actions(service: &ServiceItem) -> Vec<(&'static str, &'static str)> {
    let mut actions = Vec::new();
    let state = service.unit_file_state.as_str();
    if service.unit.ends_with("@.service") || state == "alias" {
        return actions;
    }
    let active = matches!(service.active.as_str(), "active" | "reloading");
    if active {
        actions.push(("stop", "Stop"));
    }
    if !matches!(service.load.as_str(), "loaded" | "not-loaded")
        || matches!(state, "masked" | "masked-runtime" | "bad")
    {
        return actions;
    }
    if active {
        actions.push(("restart", "Restart"));
    } else if matches!(service.active.as_str(), "inactive" | "failed") {
        actions.push(("start", "Start"));
    }
    match state {
        "enabled" | "enabled-runtime" => actions.push(("disable", "Disable")),
        "disabled" => actions.push(("enable", "Enable")),
        _ => {}
    }
    actions
}

#[test]
fn actions_respect_both_runtime_and_unit_file_states() {
    let mut service = ServiceItem {
        unit: "demo.service".into(),
        load: "not-loaded".into(),
        active: "inactive".into(),
        sub: String::new(),
        description: String::new(),
        is_enabled: false,
        unit_file_state: "disabled".into(),
    };
    let commands = |item: &ServiceItem| {
        service_actions(item)
            .into_iter()
            .map(|(cmd, _)| cmd)
            .collect::<Vec<_>>()
    };
    assert_eq!(commands(&service), ["start", "enable"]);
    for state in ["static", "generated", "indirect", "unknown"] {
        service.unit_file_state = state.into();
        assert_eq!(commands(&service), ["start"]);
    }
    for state in ["masked", "masked-runtime", "alias", "bad"] {
        service.unit_file_state = state.into();
        assert!(commands(&service).is_empty());
    }
    service.load = "loaded".into();
    service.active = "active".into();
    service.unit_file_state = "masked".into();
    assert_eq!(commands(&service), ["stop"]);
    service.unit_file_state = "enabled-runtime".into();
    service.is_enabled = true;
    assert_eq!(commands(&service), ["stop", "restart", "disable"]);
    service.unit = "demo@.service".into();
    assert!(commands(&service).is_empty());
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
    let actions = service_actions(&service);
    let file_tone = match service.unit_file_state.as_str() {
        "masked" | "masked-runtime" | "bad" => "badge badge--warn",
        "enabled" | "enabled-runtime" => "badge badge--info",
        _ => "badge badge--muted",
    };
    let detail = if unit.ends_with("@.service") {
        "Service template".to_string()
    } else if service.unit_file_state == "alias" {
        "Service alias".to_string()
    } else if service.load == "not-loaded" {
        "Not loaded".to_string()
    } else if service.sub.is_empty() {
        "Runtime state unavailable".to_string()
    } else {
        format!("{} · {}", service.load, service.sub)
    };
    view! {
        <article class="card-list-item service-item">
            <div class="service-main">
                <div class="service-head">
                    <h3 class="mono-text">{service.unit.clone()}</h3>
                    {(service.active != "unknown").then(|| view! {
                        <span class=state_tone title="Runtime state">{service.active}</span>
                    })}
                    <span class=file_tone title="Unit file state">
                        {if service.unit_file_state.is_empty() { "unknown".to_string() } else { service.unit_file_state }}
                    </span>
                </div>
                {if !service.description.is_empty() {
                    view! { <p class="service-desc">{service.description.clone()}</p> }.into_any()
                } else {
                    ().into_any()
                }}
                <p class="service-sub">{detail}</p>
            </div>
            <div class="service-actions">
                {move || if is_busy.get() {
                    view! { <Spinner /> }.into_any()
                } else {
                    ().into_any()
                }}
                {actions.into_iter().map(|(action, label)| {
                    let unit = unit.clone();
                    view! {
                        <button
                            type="button"
                            class="btn btn--ghost btn--sm"
                            disabled=move || busy.get().is_some()
                            on:click=move |_| perform(unit.clone(), action)
                        >
                            {label}
                        </button>
                    }
                }).collect::<Vec<_>>()}
            </div>
        </article>
    }
    .into_any()
}
