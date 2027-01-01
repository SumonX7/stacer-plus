use leptos::prelude::*;
use leptos::task::spawn_local;
use serde::Serialize;
use stacer_plus_shared::{CleanCategoryScan, CleanResult, MAX_CLEAN_PATHS};
use wasm_bindgen::JsCast;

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

fn clean_batches(
    paths: Vec<String>,
    category_ids: Vec<String>,
) -> impl Iterator<Item = CleanRequest> {
    let batches = paths.len().div_ceil(MAX_CLEAN_PATHS).max(1);
    let mut paths = paths.into_iter();
    (0..batches).map(move |index| {
        let mut category_ids = category_ids.clone();
        if index + 1 < batches {
            category_ids.retain(|id| id != "journal_logs");
        }
        CleanRequest {
            paths: paths.by_ref().take(MAX_CLEAN_PATHS).collect(),
            category_ids,
        }
    })
}

fn safe_selection(categories: &[CleanCategoryScan]) -> Vec<String> {
    categories
        .iter()
        .filter(|c| !c.is_dangerous && c.id != "trash" && c.file_count > 0)
        .map(|c| c.id.clone())
        .collect()
}

fn clean_feedback(results: &[CleanResult]) -> (String, ToastTone) {
    let mut freed = 0;
    let mut skipped = 0;
    let mut failed = 0;
    let mut succeeded = 0;
    for result in results {
        if result.category_id == "skipped" {
            skipped += result.failed_count;
        } else {
            freed += result.freed_bytes;
            failed += result.failed_count;
            succeeded += result.success_count;
        }
    }
    let mut message = if freed == 0 {
        "No space freed.".to_string()
    } else if results.iter().any(|r| r.category_id == "journal_logs") {
        format!("Estimated space freed: {}.", format_bytes(freed))
    } else {
        format!("Freed {}.", format_bytes(freed))
    };
    if skipped > 0 {
        message.push_str(&format!(
            " Skipped {}.",
            pluralize(skipped, "item", "items")
        ));
    }
    if failed > 0 {
        message.push_str(&format!(" {} failed.", pluralize(failed, "item", "items")));
    }
    let tone = if succeeded == 0 && failed > 0 {
        ToastTone::Error
    } else if skipped > 0 || failed > 0 || succeeded == 0 || freed == 0 {
        ToastTone::Info
    } else {
        ToastTone::Success
    };
    (message, tone)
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
        confirming.set(false);
        if !initialised.get_value() {
            initialised.set_value(true);
            selected.set(safe_selection(&categories));
        } else {
            // A rescan may contain newly discarded files that were never reviewed.
            selected.update(|ids| ids.retain(|id| id != "trash"));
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
            let mut results = Vec::new();
            let mut stopped = None;
            for request in clean_batches(paths, category_ids) {
                match bridge::call::<Vec<CleanResult>>("clean_selected", bridge::args(&request))
                    .await
                {
                    Ok(batch) => results.extend(batch),
                    Err(error) => {
                        stopped = Some(error.message);
                        break;
                    }
                }
            }
            state.cleaner_busy.set(false);
            let (message, tone) = clean_feedback(&results);
            match stopped {
                Some(error) if results.is_empty() => state.toast(error, ToastTone::Error),
                Some(error) => state.toast(
                    format!("Cleaning stopped. {message} {error}"),
                    ToastTone::Error,
                ),
                None => state.toast(message, tone),
            }
            state.reload_cleaner();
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
                        <p class="panel-sub">"Clears system file caches after confirmation. Apps stay open and may slow down while caches refill."</p>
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
                    let has_items = categories.iter().any(|c| c.file_count > 0);
                    view! {
                        <div class="cleaner-toolbar">
                            <span class="cleaner-summary">
                                {move || format!(
                                    "Estimated savings: {} across {}",
                                    format_bytes(selected_bytes.get()),
                                    pluralize(selected_count.get(), "category", "categories"),
                                )}
                            </span>
                            <div class="cleaner-toolbar-actions">
                                <button
                                    type="button"
                                    class="btn btn--ghost"
                                    on:click=move |_| selected.set(safe_selection(&ready()))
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
                                    "Clean selected"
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
                let items = selected_items.get();
                let has_journal = items.iter().any(|category| category.id == "journal_logs");
                let has_trash = items.iter().any(|category| category.id == "trash");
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
                                "Estimated savings: {} across {}. This cannot be undone.",
                                format_bytes(bytes),
                                pluralize(count, "selected category", "selected categories"),
                            )}
                        </p>
                        {has_trash.then(|| view! { <p>"Selected Trash items will be permanently deleted."</p> })}
                        {has_journal.then(|| view! { <p>"Only archived logs can be removed. Actual savings may be lower."</p> })}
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
                    prop:checked=checked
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
                    {if category.id == "journal_logs" {
                        "Estimate".to_string()
                    } else {
                        pluralize(category.file_count, "file", "files")
                    }}
                </span>
            </div>
        </article>
    }
    .into_any()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn batches_keep_trash_consent_and_run_the_journal_once() {
        let categories = vec!["trash".to_string(), "journal_logs".to_string()];
        for count in [0, 1, 2_000, 2_001, 4_001] {
            let paths: Vec<_> = (0..count).map(|i| i.to_string()).collect();
            let batches: Vec<_> = clean_batches(paths.clone(), categories.clone()).collect();
            assert_eq!(batches.len(), paths.len().div_ceil(2_000).max(1));
            assert_eq!(
                batches
                    .iter()
                    .filter(|b| b.category_ids.contains(&categories[1]))
                    .count(),
                1
            );
            assert!(batches
                .iter()
                .all(|b| b.paths.len() <= 2_000 && b.category_ids.contains(&categories[0])));
            assert_eq!(
                batches
                    .into_iter()
                    .flat_map(|b| b.paths)
                    .collect::<Vec<_>>(),
                paths
            );
        }
    }

    #[test]
    fn safe_selection_requires_separate_consent_for_trash() {
        let cache = CleanCategoryScan {
            id: "dev_cache".into(),
            name: String::new(),
            description: String::new(),
            file_count: 1,
            total_bytes: 42,
            items: vec![],
            is_dangerous: false,
        };
        let trash = CleanCategoryScan {
            id: "trash".into(),
            ..cache.clone()
        };
        assert_eq!(safe_selection(&[cache, trash]), ["dev_cache"]);
    }

    #[test]
    fn skipped_items_never_produce_a_success_toast() {
        let mut results = vec![CleanResult {
            category_id: "skipped".into(),
            success_count: 0,
            failed_count: 3,
            freed_bytes: 0,
        }];
        let (message, tone) = clean_feedback(&results);
        assert_ne!(tone, ToastTone::Success);
        assert!(message.contains("3") && message.to_lowercase().contains("skipped"));
        results.push(CleanResult {
            category_id: "files".into(),
            success_count: 1,
            failed_count: 0,
            freed_bytes: 42,
        });
        let (message, tone) = clean_feedback(&results);
        assert_ne!(tone, ToastTone::Success);
        assert!(message.contains("42 B") && message.contains("3"));
        assert_eq!(clean_feedback(&results[1..]).1, ToastTone::Success);
    }
}
