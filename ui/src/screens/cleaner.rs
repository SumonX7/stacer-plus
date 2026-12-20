use leptos::prelude::*;
use leptos::task::spawn_local;
use wasm_bindgen::JsCast;
use serde::Serialize;
use stacer_plus_shared::{CleanCategoryScan, CleanResult};

use crate::bridge;
use crate::components::{ErrorPanel, PageHead, SkeletonRows, Spinner};
use crate::format::{format_bytes, pluralize};
use crate::icons::Icon;
use crate::state::{AppState, Load, ToastTone};

#[derive(Serialize)]
struct CleanRequest {
    paths: Vec<String>,
    category_ids: Vec<String>,
}

#[component]
pub fn CleanerScreen(state: AppState) -> impl IntoView {
    let selected = RwSignal::new(Vec::<String>::new());
    let initialised = StoredValue::new(false);
    let confirming = RwSignal::new(false);
    let ram_busy = RwSignal::new(false);

    Effect::new(move |_| {
        let Load::Ready(categories) = state.cleaner.get() else {
            return;
        };
        if !initialised.get_value() {
            initialised.set_value(true);
            selected.set(
                categories
                    .iter()
                    .filter(|category| !category.is_dangerous && category.file_count > 0)
                    .map(|category| category.id.clone())
                    .collect(),
            );
        }
    });

    let ready = move || match state.cleaner.get() {
        Load::Ready(categories) => categories,
        _ => Vec::new(),
    };

    let selected_items = Memo::new(move |_| {
        let chosen = selected.get();
        ready()
            .into_iter()
            .filter(|category| category.file_count > 0 && chosen.contains(&category.id))
            .collect::<Vec<CleanCategoryScan>>()
    });

    let selected_count = Memo::new(move |_| selected_items.get().len());

    let selected_bytes = Memo::new(move |_| {
        selected_items
            .get()
            .iter()
            .map(|category| category.total_bytes)
            .sum::<u64>()
    });

    let selected_file_count = Memo::new(move |_| {
        selected_items
            .get()
            .iter()
            .filter(|category| category.id != "journal_logs")
            .map(|category| category.file_count)
            .sum::<usize>()
    });

    let selected_paths = Memo::new(move |_| {
        selected_items
            .get()
            .into_iter()
            .filter(|category| category.id != "journal_logs")
            .flat_map(|category| category.items.into_iter().map(|item| item.path))
            .collect::<Vec<String>>()
    });

    let toggle = move |id: String, checked: bool| {
        selected.update(|chosen| {
            if checked {
                if !chosen.contains(&id) {
                    chosen.push(id);
                }
            } else {
                chosen.retain(|entry| entry != &id);
            }
        });
    };

    let run_clean = move |_| {
        if state.cleaner_busy.get_untracked() {
            return;
        }
        let items = selected_items.get_untracked();
        let category_ids: Vec<String> = items.iter().map(|c| c.id.clone()).collect();
        let paths = selected_paths.get_untracked();
        let has_journal = category_ids.iter().any(|id| id == "journal_logs");
        if category_ids.is_empty() || (paths.is_empty() && !has_journal) {
            state.toast("Choose at least one category to clean.", ToastTone::Info);
            return;
        }
        confirming.set(false);
        state.cleaner_busy.set(true);
        spawn_local(async move {
            let request = CleanRequest {
                paths,
                category_ids,
            };
            let result = bridge::call::<Vec<CleanResult>>("clean_selected", bridge::args(&request)).await;
            state.cleaner_busy.set(false);
            match result {
                Ok(results) => {
                    let freed: u64 = results.iter().map(|item| item.freed_bytes).sum();
                    let failed: usize = results.iter().map(|item| item.failed_count).sum();
                    if failed > 0 {
                        state.toast(
                            format!(
                                "Freed {}; {} could not be removed.",
                                format_bytes(freed),
                                failed
                            ),
                            ToastTone::Info,
                        );
                    } else {
                        state.toast(format!("Freed {}.", format_bytes(freed)), ToastTone::Success);
                    }
                    state.reload_cleaner();
                }
                Err(error) => {
                    state.toast(error.message, ToastTone::Error);
                }
            }
        });
    };

    let run_ram = move |_| {
        if ram_busy.get_untracked() {
            return;
        }
        ram_busy.set(true);
        spawn_local(async move {
            let result = bridge::call::<String>("clean_ram", bridge::empty_args()).await;
            ram_busy.set(false);
            match result {
                Ok(message) => state.toast(message, ToastTone::Success),
                Err(error) => state.toast(error.message, ToastTone::Error),
            }
        });
    };

    view! {
        <div class="screen">
            <PageHead
                title="System Cleaner"
                subtitle="Find browser caches, package caches, trash, thumbnails and other reclaimable files. Nothing is removed until you confirm."
            >
                <button
                    type="button"
                    class="btn btn--ghost"
                    disabled=move || matches!(state.cleaner.get(), Load::Loading) || state.cleaner_busy.get()
                    on:click=move |_| state.reload_cleaner()
                >
                    <Icon name="refresh" size=18 />
                    "Rescan"
                </button>
            </PageHead>

            <section class="panel cleaner-ram">
                <div class="panel-body cleaner-ram-body">
                    <div>
                        <h2>"Clean RAM"</h2>
                        <p class="panel-sub">"Drops reclaimable page caches and asks the kernel to flush buffers. Open applications are not closed."</p>
                    </div>
                    <button
                        type="button"
                        class="btn btn--secondary"
                        disabled=move || ram_busy.get()
                        on:click=run_ram
                    >
                        {move || if ram_busy.get() {
                            view! { <Spinner /> }.into_any()
                        } else {
                            view! { <Icon name="spark" size=18 /> }.into_any()
                        }}
                        "Clean RAM"
                    </button>
                </div>
            </section>

            {move || match state.cleaner.get() {
                Load::Loading => view! { <SkeletonRows rows=6 /> }.into_any(),
                Load::Failed(error) => view! {
                    <ErrorPanel
                        title="Could not scan for reclaimable files".to_string()
                        message=error.message.clone()
                        detail=error.detail.clone()
                        on_retry=Callback::new(move |_| state.reload_cleaner())
                    />
                }
                .into_any(),
                Load::Ready(categories) => {
                    let total_bytes: u64 = categories.iter().filter(|c| !c.is_dangerous).map(|c| c.total_bytes).sum();
                    let has_items = categories.iter().any(|c| c.file_count > 0);
                    view! {
                        <div class="cleaner-toolbar">
                            <span class="cleaner-summary">
                                {format!(
                                    "{} reclaimable across {}",
                                    format_bytes(total_bytes),
                                    pluralize(categories.iter().filter(|c| c.file_count > 0).count(), "category", "categories"),
                                )}
                            </span>
                            <div class="cleaner-toolbar-actions">
                                <button
                                    type="button"
                                    class="btn btn--ghost"
                                    on:click=move |_| {
                                        selected.set(
                                            ready()
                                                .iter()
                                                .filter(|category| !category.is_dangerous && category.file_count > 0)
                                                .map(|category| category.id.clone())
                                                .collect(),
                                        );
                                    }
                                >
                                    "Select safe"
                                </button>
                                <button
                                    type="button"
                                    class="btn btn--ghost"
                                    on:click=move |_| selected.set(Vec::new())
                                >
                                    "Clear selection"
                                </button>
                                <button
                                    type="button"
                                    class="btn btn--primary"
                                    disabled=move || state.cleaner_busy.get() || selected_count.get() == 0
                                    on:click=move |_| confirming.set(true)
                                >
                                    {move || if state.cleaner_busy.get() {
                                        view! { <Spinner /> }.into_any()
                                    } else {
                                        view! { <Icon name="trash" size=18 /> }.into_any()
                                    }}
                                    {move || format!(
                                        "Clean selected ({})",
                                        format_bytes(selected_bytes.get()),
                                    )}
                                </button>
                            </div>
                        </div>

                        {if !has_items {
                            view! {
                                <div class="panel state-panel">
                                    <Icon name="shield-check" size=32 />
                                    <h2>"Nothing to clean"</h2>
                                    <p>"The common cache and trash locations are already empty."</p>
                                </div>
                            }.into_any()
                        } else {
                            view! {
                                <div class="cleaner-list">
                                    {categories.into_iter().map(|category| {
                                        clean_card(category, selected, toggle)
                                    }).collect::<Vec<_>>()}
                                </div>
                            }.into_any()
                        }}
                    }.into_any()
                }
            }}

            {move || if confirming.get() {
                let count = selected_count.get();
                let file_count = selected_file_count.get();
                let bytes = selected_bytes.get();
                let has_journal = selected_items
                    .get()
                    .iter()
                    .any(|category| category.id == "journal_logs");
                let confirm_btn_label = match (file_count > 0, has_journal) {
                    (true, true) => format!("Delete {} and vacuum logs", pluralize(file_count, "file", "files")),
                    (true, false) => format!("Delete {}", pluralize(file_count, "file", "files")),
                    (false, true) => "Vacuum journal logs".to_string(),
                    (false, false) => "Delete files".to_string(),
                };
                view! {
                    <section class="panel confirm-panel" role="alertdialog" aria-label="Confirm cleaning">
                        <h2>"Remove selected files?"</h2>
                        <p>
                            {format!(
                                "{} in {} will be cleaned. This cannot be undone.",
                                format_bytes(bytes),
                                pluralize(count, "selected category", "selected categories"),
                            )}
                        </p>
                        <div class="confirm-actions">
                            <button
                                type="button"
                                class="btn btn--danger"
                                on:click=run_clean
                            >
                                <Icon name="trash" size=18 />
                                {confirm_btn_label}
                            </button>
                            <button
                                type="button"
                                class="btn btn--ghost"
                                on:click=move |_| confirming.set(false)
                            >
                                "Cancel"
                            </button>
                        </div>
                    </section>
                }.into_any()
            } else {
                ().into_any()
            }}
        </div>
    }
}

fn clean_card(
    category: CleanCategoryScan,
    selected: RwSignal<Vec<String>>,
    toggle: impl Fn(String, bool) + Copy + Send + Sync + 'static,
) -> AnyView {
    let id = category.id.clone();
    let checked = {
        let id = id.clone();
        move || selected.get().contains(&id)
    };
    let id_for_toggle = id.clone();
    let disabled = category.file_count == 0;
    let preview = category
        .items
        .iter()
        .take(3)
        .map(|item| item.name.clone())
        .collect::<Vec<_>>()
        .join(", ");
    let more = category.items.len().saturating_sub(3);
    let preview_text = if preview.is_empty() {
        String::new()
    } else if more > 0 {
        format!("{preview} and {more} more")
    } else {
        preview
    };
    view! {
        <article class=format!("cleaner-card{}", if disabled { " cleaner-card--empty" } else { "" })>
            <label class="cleaner-card-check">
                <input
                    type="checkbox"
                    checked=checked
                    disabled=disabled
                    on:change=move |event| {
                        let checked = event
                            .target()
                            .and_then(|target| target.dyn_into::<web_sys::HtmlInputElement>().ok())
                            .map(|input| input.checked())
                            .unwrap_or(false);
                        toggle(id_for_toggle.clone(), checked);
                    }
                />
                <span class="sr-only">{format!("Select {}", category.name)}</span>
            </label>
            <div class="cleaner-card-main">
                <div class="cleaner-card-head">
                    <h3>{category.name.clone()}</h3>
                    {if category.is_dangerous {
                        view! { <span class="badge badge--warn">"Review carefully"</span> }.into_any()
                    } else {
                        ().into_any()
                    }}
                </div>
                <p class="cleaner-card-desc">{category.description.clone()}</p>
                {if !preview_text.is_empty() {
                    view! { <p class="cleaner-card-preview mono-text">{preview_text}</p> }.into_any()
                } else {
                    ().into_any()
                }}
            </div>
            <div class="cleaner-card-meta">
                <span class="cleaner-card-size">{format_bytes(category.total_bytes)}</span>
                <span class="cleaner-card-count">
                    {format!("{} {}", category.file_count, if category.file_count == 1 { "file" } else { "files" })}
                </span>
            </div>
        </article>
    }
    .into_any()
}
