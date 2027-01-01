use leptos::prelude::*;
use stacer_plus_shared::SnapshotItem;

use crate::components::{EmptyState, ErrorPanel, PageHead, SkeletonRows};
use crate::format::pluralize;
use crate::icons::Icon;
use crate::state::{AppState, Load, Route};

#[component]
pub fn SnapshotsScreen(state: AppState) -> impl IntoView {
    let is_loading = move || matches!(state.snapshots.get(), Load::Loading);

    view! {
        <div class="screen">
            <PageHead
                title="Snapshots"
                subtitle="Btrfs snapshots from Snapper. Roll back to a known-good state after a bad update."
            >
                <button
                    type="button"
                    class="btn btn--ghost"
                    disabled=move || is_loading()
                    on:click=move |_| state.reload_snapshots()
                >
                    <Icon name="refresh" size=18 />
                    "Refresh snapshots"
                </button>
            </PageHead>

            {move || match state.snapshots.get() {
                Load::Loading => view! {
                    <div class="panel list-panel">
                        <SkeletonRows rows=4 />
                    </div>
                }
                .into_any(),
                Load::Failed(error) => view! {
                    <ErrorPanel
                        title="Could not load snapshots".to_string()
                        message=error.message.clone()
                        detail=error.detail.clone()
                        on_retry=Callback::new(move |_| state.reload_snapshots())
                    />
                }
                .into_any(),
                Load::Ready(items) => ready_snapshots(state, items),
            }}
        </div>
    }
}

fn ready_snapshots(state: AppState, items: Vec<SnapshotItem>) -> AnyView {
    if items.is_empty() {
        return view! {
            <EmptyState
                icon="history"
                title="No snapshots yet"
                message="Snapper has not recorded any snapshots for the root configuration. Create one from a terminal with sudo snapper create --description before-update."
            >
                <button
                    type="button"
                    class="btn btn--primary"
                    on:click=move |_| state.navigate(Route::Updates)
                >
                    <Icon name="download" size=18 />
                    "Open updates"
                </button>
            </EmptyState>
        }
        .into_any();
    }

    let count = items.len();
    view! {
        <p class="result-count">{pluralize(count, "snapshot", "snapshots")} " found, newest first"</p>
        <ul class="snapshot-list">
            {items
                .into_iter()
                .map(|item| view! {
                    <li class="snapshot-item">
                        <SnapshotCard state item />
                    </li>
                })
                .collect::<Vec<_>>()}
        </ul>
    }
    .into_any()
}

#[component]
fn SnapshotCard(state: AppState, item: SnapshotItem) -> impl IntoView {
    let id = item.id;
    let is_active = item.is_active;
    let snapshot_type = if item.snapshot_type.is_empty() {
        "single".to_string()
    } else {
        item.snapshot_type.clone()
    };
    let date = if item.date.is_empty() {
        "Unknown date".to_string()
    } else {
        item.date.clone()
    };
    let user = item.user.clone();
    let cleanup = item.cleanup.clone();
    let description = if item.description.trim().is_empty() {
        "No description".to_string()
    } else {
        item.description.clone()
    };
    let pending_item = item.clone();

    view! {
        <article class="snapshot-card" class:snapshot-card--active=is_active>
            <span class="snapshot-id" aria-hidden="true">"#" {id}</span>
            <div class="snapshot-main">
                <div class="snapshot-head-line">
                    <h2 class="snapshot-title">{format!("Snapshot {id}")}</h2>
                    {is_active.then(|| view! { <span class="badge badge--ok">"Active"</span> })}
                </div>
                <p class="snapshot-description">{description}</p>
                <div class="snapshot-meta">
                    <span class="meta-item">
                        <Icon name="clock" size=14 />
                        {date}
                    </span>
                    {(!user.is_empty()).then(|| view! { <span class="meta-item">{format!("by {user}")}</span> })}
                    <span class="meta-item">{format!("type: {snapshot_type}")}</span>
                    {(!cleanup.is_empty()).then(|| view! { <span class="meta-item">{format!("cleanup: {cleanup}")}</span> })}
                </div>
            </div>
            <div class="snapshot-actions">
                {if is_active {
                    view! { <span class="muted-note">"Already active"</span> }.into_any()
                } else {
                    view! {
                        <button
                            type="button"
                            class="btn btn--primary"
                            on:click=move |_| state.pending.set(Some(crate::state::PendingDialog::Rollback(pending_item.clone())))
                        >
                            <Icon name="history" size=18 />
                            "Roll back"
                        </button>
                    }
                    .into_any()
                }}
            </div>
        </article>
    }
}
