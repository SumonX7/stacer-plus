use leptos::prelude::*;
use leptos::task::spawn_local;
use serde::Serialize;
use stacer_plus_shared::StartupAppItem;

use crate::bridge;
use crate::components::{ErrorPanel, PageHead, SkeletonRows, Spinner};
use crate::icons::Icon;
use crate::state::{AppState, Load, ToastTone};

#[derive(Serialize)]
struct ToggleStartup {
    file_path: String,
    enable: bool,
}

#[derive(Serialize)]
struct DeleteStartup {
    file_path: String,
    restore_default: bool,
}

#[derive(Serialize)]
struct AddStartup {
    name: String,
    exec: String,
    comment: String,
}

#[component]
pub fn StartupScreen(state: AppState) -> impl IntoView {
    let search = RwSignal::new(String::new());
    let busy = RwSignal::new(Option::<String>::None);
    let confirming_delete = RwSignal::new(Option::<(String, bool)>::None);
    let add_open = RwSignal::new(false);
    let add_busy = RwSignal::new(false);
    let new_name = RwSignal::new(String::new());
    let new_exec = RwSignal::new(String::new());
    let new_comment = RwSignal::new(String::new());

    let filtered = Memo::new(move |_| {
        let Load::Ready(items) = state.startup.get() else {
            return Vec::new();
        };
        let query = search.get().trim().to_lowercase();
        let mut items: Vec<StartupAppItem> = items
            .into_iter()
            .filter(|item| {
                query.is_empty()
                    || item.name.to_lowercase().contains(&query)
                    || item.exec.to_lowercase().contains(&query)
                    || item.comment.to_lowercase().contains(&query)
            })
            .collect();
        items.sort_by(|a, b| {
            b.enabled
                .cmp(&a.enabled)
                .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
        });
        items
    });

    let toggle = move |item: StartupAppItem| {
        confirming_delete.set(None);
        if busy.get_untracked().is_some() {
            return;
        }
        let target = item.file_path.clone();
        busy.set(Some(target.clone()));
        let enable = !item.enabled;
        spawn_local(async move {
            let payload = ToggleStartup {
                file_path: target.clone(),
                enable,
            };
            let result = bridge::call_ok("toggle_startup_app", bridge::args(&payload)).await;
            busy.set(None);
            match result {
                Ok(()) => {
                    state.toast(
                        format!(
                            "{} {} at startup.",
                            item.name,
                            if enable { "enabled" } else { "disabled" }
                        ),
                        ToastTone::Success,
                    );
                    state.reload_startup();
                }
                Err(error) => state.toast(error.message, ToastTone::Error),
            }
        });
    };

    let remove = move |item: StartupAppItem| {
        confirming_delete.set(None);
        if busy.get_untracked().is_some() {
            return;
        }
        busy.set(Some(item.file_path.clone()));
        spawn_local(async move {
            let payload = DeleteStartup {
                file_path: item.file_path.clone(),
                restore_default: item.is_override,
            };
            let result = bridge::call_ok("delete_startup_app", bridge::args(&payload)).await;
            busy.set(None);
            match result {
                Ok(()) => {
                    let message = if item.is_override {
                        format!("Restored the system default for {}.", item.name)
                    } else {
                        format!("Removed {} from startup apps.", item.name)
                    };
                    state.toast(message, ToastTone::Success);
                    state.reload_startup();
                }
                Err(error) => state.toast(error.message, ToastTone::Error),
            }
        });
    };

    let submit_add = move |_| {
        if add_busy.get_untracked() {
            return;
        }
        let name = new_name.get_untracked().trim().to_string();
        let exec = new_exec.get_untracked().trim().to_string();
        let comment = new_comment.get_untracked().trim().to_string();
        if name.is_empty() || exec.is_empty() {
            state.toast("A startup app needs a name and a command.", ToastTone::Info);
            return;
        }
        add_busy.set(true);
        spawn_local(async move {
            let payload = AddStartup {
                name: name.clone(),
                exec,
                comment,
            };
            let result = bridge::call_ok("add_startup_app", bridge::args(&payload)).await;
            add_busy.set(false);
            match result {
                Ok(()) => {
                    state.toast(
                        format!("Added {} to startup apps.", name),
                        ToastTone::Success,
                    );
                    new_name.set(String::new());
                    new_exec.set(String::new());
                    new_comment.set(String::new());
                    add_open.set(false);
                    state.reload_startup();
                }
                Err(error) => state.toast(error.message, ToastTone::Error),
            }
        });
    };

    view! {
        <div class="screen">
            <PageHead
                title="Startup Apps"
                subtitle="Startup apps for this desktop. Switching a system-wide app on or off only affects your account."
            >
                <button
                    type="button"
                    class="btn btn--ghost"
                    disabled=move || matches!(state.startup.get(), Load::Loading)
                    on:click=move |_| state.reload_startup()
                >
                    <Icon name="refresh" size=18 />
                    "Refresh"
                </button>
                <button
                    type="button"
                    class="btn btn--primary"
                    on:click=move |_| add_open.update(|open| *open = !*open)
                >
                    <Icon name="plus" size=18 />
                    "Add startup app"
                </button>
            </PageHead>

            {move || if add_open.get() {
                view! {
                    <section class="panel add-form" aria-label="Add startup app">
                        <h2>"New startup app"</h2>
                        <div class="form-grid">
                            <label class="form-field">
                                <span>"Name"</span>
                                <input
                                    type="text"
                                    placeholder="My helper"
                                    prop:value=move || new_name.get()
                                    on:input=move |event| new_name.set(event_target_value(&event))
                                />
                            </label>
                            <label class="form-field">
                                <span>"Command"</span>
                                <input
                                    type="text"
                                    placeholder="/usr/bin/my-helper --quiet"
                                    prop:value=move || new_exec.get()
                                    on:input=move |event| new_exec.set(event_target_value(&event))
                                />
                            </label>
                            <label class="form-field form-field--wide">
                                <span>"Comment (optional)"</span>
                                <input
                                    type="text"
                                    placeholder="What this program does"
                                    prop:value=move || new_comment.get()
                                    on:input=move |event| new_comment.set(event_target_value(&event))
                                />
                            </label>
                        </div>
                        <div class="form-actions">
                            <button
                                type="button"
                                class="btn btn--primary"
                                disabled=move || add_busy.get()
                                on:click=submit_add
                            >
                                {move || if add_busy.get() {
                                    view! { <Spinner /> }.into_any()
                                } else {
                                    view! { <Icon name="plus" size=18 /> }.into_any()
                                }}
                                "Create entry"
                            </button>
                            <button
                                type="button"
                                class="btn btn--ghost"
                                on:click=move |_| add_open.set(false)
                            >
                                "Cancel"
                            </button>
                        </div>
                    </section>
                }.into_any()
            } else {
                ().into_any()
            }}

            <div class="panel toolbar-panel">
                <div class="toolbar-row">
                    <div class="search-field">
                        <span class="search-icon" aria-hidden="true"><Icon name="search" size=18 /></span>
                        <input
                            type="search"
                            class="search-input"
                            placeholder="Filter startup apps"
                            aria-label="Filter startup apps"
                            prop:value=move || search.get()
                            on:input=move |event| search.set(event_target_value(&event))
                        />
                    </div>
                </div>
            </div>

            {move || match state.startup.get() {
                Load::Loading => view! { <SkeletonRows rows=6 /> }.into_any(),
                Load::Failed(error) => view! {
                    <ErrorPanel
                        title="Could not read startup apps".to_string()
                        message=error.message.clone()
                        detail=error.detail.clone()
                        on_retry=Callback::new(move |_| state.reload_startup())
                    />
                }
                .into_any(),
                Load::Ready(_) => {
                    let items = filtered.get();
                    if items.is_empty() {
                        view! {
                            <div class="panel state-panel">
                                <Icon name="rocket" size=32 />
                                <h2>"No startup apps"</h2>
                                <p>"No autostart entries match the current filter."</p>
                            </div>
                        }.into_any()
                    } else {
                        view! {
                            <div class="card-list">
                                {items.into_iter().map(|item| {
                                    startup_row(item, busy, confirming_delete, toggle, remove)
                                }).collect::<Vec<_>>()}
                            </div>
                        }.into_any()
                    }
                }
            }}
        </div>
    }
}

fn startup_row(
    item: StartupAppItem,
    busy: RwSignal<Option<String>>,
    confirming_delete: RwSignal<Option<(String, bool)>>,
    toggle: impl Fn(StartupAppItem) + Copy + Send + Sync + 'static,
    remove: impl Fn(StartupAppItem) + Copy + Send + Sync + 'static,
) -> AnyView {
    let file_path = item.file_path.clone();
    let is_busy = Memo::new({
        let file_path = file_path.clone();
        move |_| busy.get().as_deref() == Some(file_path.as_str())
    });
    let restore = item.is_override;
    let action = if restore {
        "Restore system default"
    } else {
        "Remove"
    };
    let deleting = Memo::new({
        let file_path = file_path.clone();
        move |_| {
            confirming_delete
                .get()
                .is_some_and(|(path, intent)| path == file_path && intent == restore)
        }
    });
    let item_toggle = item.clone();
    let item_delete = item.clone();
    let name = item.name.clone();
    let tier = crate::format::tone_for(&item.name);
    view! {
        <article class="card-list-item startup-item">
            <div class="startup-main">
                <span class=format!("mono tone-{tier}") aria-hidden="true">
                    {crate::format::monogram(&item.name)}
                </span>
                <div class="startup-text">
                    <h3>{item.name.clone()}</h3>
                    <p class="startup-exec mono-text">{item.exec.clone()}</p>
                    {if !item.comment.is_empty() {
                        view! { <p class="startup-comment">{item.comment.clone()}</p> }.into_any()
                    } else {
                        ().into_any()
                    }}
                    <p class="startup-path mono-text">{item.file_path.clone()}</p>
                </div>
            </div>
            <div class="startup-actions">
                <span class=format!("badge {}", if item.enabled { "badge--ok" } else { "badge--muted" })>
                    {if item.enabled { "Enabled" } else { "Disabled" }}
                </span>
                {if item.is_system_wide {
                    view! { <span class="badge badge--warn">"System-wide"</span> }.into_any()
                } else if restore {
                    view! { <span class="badge badge--info">"User override"</span> }.into_any()
                } else {
                    ().into_any()
                }}
                <button
                    type="button"
                    class=format!("switch{}", if item.enabled { " switch--on" } else { "" })
                    role="switch"
                    aria-checked=item.enabled.to_string()
                    aria-label=format!("Toggle {}", item.name)
                    disabled=move || is_busy.get()
                    on:click=move |_| toggle(item_toggle.clone())
                >
                    {move || if is_busy.get() {
                        view! { <Spinner /> }.into_any()
                    } else {
                        ().into_any()
                    }}
                </button>
                {move || if item.is_system_wide {
                    ().into_any()
                } else if deleting.get() {
                    let item_for_remove = item_delete.clone();
                    let question = if restore {
                        format!("Delete your override for {name}? The system entry may start the app at your next login.")
                    } else {
                        format!("Remove {name} from startup apps?")
                    };
                    view! {
                        <div class="inline-confirm" role="group" aria-label=action>
                            <span>{question}</span>
                            <button
                                type="button"
                                class="btn btn--danger btn--sm"
                                on:click=move |_| remove(item_for_remove.clone())
                            >
                                {action}
                            </button>
                            <button
                                type="button"
                                class="btn btn--ghost btn--sm"
                                on:click=move |_| confirming_delete.set(None)
                            >
                                "Cancel"
                            </button>
                        </div>
                    }.into_any()
                } else {
                    let path = file_path.clone();
                    let label = format!("{action}: {name}");
                    view! {
                        <button
                            type="button"
                            class="btn btn--ghost btn--sm"
                            aria-label=label
                            disabled=move || is_busy.get()
                            on:click=move |_| confirming_delete.set(Some((path.clone(), restore)))
                        >
                            {action}
                        </button>
                    }.into_any()
                }}
            </div>
        </article>
    }
    .into_any()
}
