use leptos::prelude::*;
use stacer_plus_shared::{
    PackageSource, UpdateItem, UpdatesPayload,
};

use crate::components::{badge_class, EmptyState, ErrorPanel, PageHead, SkeletonRows, SourceStatusList};
use crate::format::{format_bytes, monogram, source_label, tone_for};
use crate::icons::Icon;
use crate::state::{AppState, Load, PendingDialog};

const SOURCES: [PackageSource; 3] = [PackageSource::Rpm, PackageSource::Flatpak, PackageSource::Snap];

#[component]
pub fn UpdatesScreen(state: AppState) -> impl IntoView {
    let dialog_blocked = move || state.refreshing.get() || state.pending.get().is_some();

    view! {
        <div class="screen">
            <PageHead
                title="Updates"
                subtitle="Pending updates from zypper, Flatpak and Snap. Nothing installs until you confirm."
            >
                <button
                    type="button"
                    class="btn btn--ghost"
                    disabled=move || state.refreshing.get() || matches!(state.updates.get(), Load::Loading)
                    on:click=move |_| state.reload_updates()
                >
                    <span class=move || if state.refreshing.get() || matches!(state.updates.get(), Load::Loading) { "spin" } else { "" }>
                        <Icon name="refresh" size=18 />
                    </span>
                    "Reload list"
                </button>
                <button
                    type="button"
                    class="btn btn--primary"
                    disabled=dialog_blocked
                    on:click=move |_| state.pending.set(Some(PendingDialog::Refresh))
                >
                    <Icon name="lock" size=18 />
                    "Refresh metadata"
                </button>
            </PageHead>

            {move || match state.updates.get() {
                Load::Loading => view! {
                    <div class="panel list-panel">
                        <SkeletonRows rows=5 />
                    </div>
                }
                .into_any(),
                Load::Failed(error) => view! {
                    <ErrorPanel
                        title="Could not check for updates".to_string()
                        message=error.message.clone()
                        detail=error.detail.clone()
                        on_retry=Callback::new(move |_| state.reload_updates())
                    />
                }
                .into_any(),
                Load::Ready(payload) => ready_updates(state, payload),
            }}
        </div>
    }
}

fn warnings_block(warnings: &[String]) -> Option<AnyView> {
    if warnings.is_empty() {
        return None;
    }
    let lines = warnings.to_vec();
    Some(
        view! {
            <div class="warnings" role="status">
                {lines
                    .into_iter()
                    .map(|line| {
                        view! {
                            <p class="warning-line">
                                <Icon name="info" size=16 />
                                <span>{line}</span>
                            </p>
                        }
                    })
                    .collect::<Vec<_>>()}
            </div>
        }
        .into_any(),
    )
}

fn ready_updates(state: AppState, payload: UpdatesPayload) -> AnyView {
    let warnings = warnings_block(&payload.warnings);
    let sources = payload.sources;
    let items = payload.items;

    if items.is_empty() {
        let any_tool = sources.iter().any(|status| status.available);
        if !any_tool {
            return view! {
                {warnings}
                <EmptyState
                    icon="package"
                    title="No package tools found"
                    message="Stacer Plus could not reach zypper, Flatpak or Snap, so it cannot check for updates on this system."
                >
                    <button
                        type="button"
                        class="btn btn--primary"
                        on:click=move |_| state.reload_updates()
                    >
                        <Icon name="refresh" size=18 />
                        "Check again"
                    </button>
                </EmptyState>
                <SourceStatusList statuses=sources />
            }
            .into_any();
        }
        return view! {
            {warnings}
            <EmptyState
                icon="check"
                title="Everything is current"
                message="zypper, Flatpak and Snap report no pending updates. Refresh repository metadata to look for newer package lists."
            >
                <button
                    type="button"
                    class="btn btn--primary"
                    disabled=move || state.refreshing.get() || state.pending.get().is_some()
                    on:click=move |_| state.pending.set(Some(PendingDialog::Refresh))
                >
                    <Icon name="lock" size=18 />
                    "Refresh metadata"
                </button>
                <button
                    type="button"
                    class="btn btn--ghost"
                    disabled=move || state.refreshing.get() || matches!(state.updates.get(), Load::Loading)
                    on:click=move |_| state.reload_updates()
                >
                    <Icon name="refresh" size=18 />
                    "Reload list"
                </button>
            </EmptyState>
        }
        .into_any();
    }

    let total = items.len();
    let security = items.iter().filter(|item| item.security).count();
    let present_sources = SOURCES
        .iter()
        .filter(|source| items.iter().any(|item| item.source == **source))
        .count();

    let groups: Vec<AnyView> = SOURCES
        .into_iter()
        .filter_map(|source| {
            let group: Vec<UpdateItem> = items
                .iter()
                .filter(|item| item.source == source)
                .cloned()
                .collect();
            (!group.is_empty()).then(|| update_group(state, source, group))
        })
        .collect();

    view! {
        {warnings}
        <section class="update-summary" aria-label="Update summary">
            <div class="summary-stat">
                <span class="summary-value">{total}</span>
                <span class="summary-label">{if total == 1 { "update waiting" } else { "updates waiting" }}</span>
            </div>
            <div class="summary-stat" class:summary-stat--security=(security > 0)>
                <span class="summary-value">{security}</span>
                <span class="summary-label">{if security == 1 { "security update" } else { "security updates" }}</span>
            </div>
            <div class="summary-stat">
                <span class="summary-value">{present_sources}</span>
                <span class="summary-label">{if present_sources == 1 { "source" } else { "sources" }}</span>
            </div>
        </section>
        <div class="update-groups">{groups}</div>
    }
    .into_any()
}

fn update_button_label(source: PackageSource, count: usize) -> String {
    match source {
        PackageSource::Rpm => {
            if count == 1 {
                "Install 1 update".to_string()
            } else {
                format!("Install {count} updates")
            }
        }
        PackageSource::Flatpak => {
            if count == 1 {
                "Update 1 Flatpak app".to_string()
            } else {
                format!("Update {count} Flatpak apps")
            }
        }
        PackageSource::Snap => {
            if count == 1 {
                "Refresh 1 snap".to_string()
            } else {
                format!("Refresh {count} snaps")
            }
        }
    }
}

fn update_group(state: AppState, source: PackageSource, items: Vec<UpdateItem>) -> AnyView {
    let count = items.len();
    let (title, description, note) = match source {
        PackageSource::Rpm => (
            "RPM packages",
            "Updates published by the zypper repositories configured on this system.",
            Some("Runs zypper update. This is not a full Tumbleweed snapshot upgrade (zypper dup)."),
        ),
        PackageSource::Flatpak => (
            "Flatpak apps",
            "Updates from the Flatpak remotes configured for this system.",
            None,
        ),
        PackageSource::Snap => (
            "Snap packages",
            "Updates from the Snap store.",
            None,
        ),
    };
    let button_label = update_button_label(source, count);
    view! {
        <section class="panel update-group" aria-label=format!("{title} updates")>
            <header class="update-group-head">
                <div class="update-group-title">
                    <h2>
                        <span>{title}</span>
                        <span class="count-pill">{count}</span>
                    </h2>
                    <p class="muted-note">{description}</p>
                </div>
                <button
                    type="button"
                    class="btn btn--primary"
                    disabled=move || state.refreshing.get() || state.pending.get().is_some()
                    on:click=move |_| state.pending.set(Some(PendingDialog::Update { source, count }))
                >
                    <Icon name="download" size=18 />
                    {button_label}
                </button>
            </header>
            {note.map(|text| view! {
                <p class="group-note">
                    <Icon name="info" size=16 />
                    <span>{text}</span>
                </p>
            })}
            <ul class="update-list">
                {items
                    .into_iter()
                    .map(|item| view! { <li class="update-item"><UpdateRow item=item /></li> })
                    .collect::<Vec<_>>()}
            </ul>
        </section>
    }
    .into_any()
}

#[component]
fn UpdateRow(item: UpdateItem) -> impl IntoView {
    let tier = tone_for(&item.name);
    let display_name = item.display_name.clone();
    let summary = if item.summary.trim().is_empty() {
        "No description was provided by the package manager.".to_string()
    } else {
        item.summary.clone()
    };
    let source = item.source;
    let repository = item.repository.clone();
    let kind = item.kind.clone();
    let security = item.security;
    let current = item.current_version.clone();
    let available = item.available_version.clone();
    let size = item
        .size_bytes
        .filter(|bytes| *bytes > 0)
        .map(format_bytes);

    let version_shift = match (current, available) {
        (Some(current), Some(available)) => view! {
            <span class="version-shift">
                <span class="version-current">{current}</span>
                <Icon name="arrow-right" size=14 />
                <span class="version-next">{available}</span>
            </span>
        }
        .into_any(),
        (Some(current), None) => view! {
            <span class="version-shift">
                <span class="version-current">{current}</span>
                <Icon name="arrow-right" size=14 />
                <span class="version-next">"newer"</span>
            </span>
        }
        .into_any(),
        (None, Some(available)) => view! {
            <span class="version-shift">
                <span class="version-next">{available}</span>
            </span>
        }
        .into_any(),
        (None, None) => view! { <span></span> }.into_any(),
    };

    view! {
        <article class="update-row">
            <span class=format!("mono tone-{tier}") aria-hidden="true">{monogram(&display_name)}</span>
            <div class="update-main">
                <div class="update-title-line">
                    <h3 class="update-title">{display_name}</h3>
                    {security.then(|| view! {
                        <span class="badge badge--security">
                            <Icon name="shield-alert" size=14 />
                            "Security"
                        </span>
                    })}
                </div>
                <p class="update-summary">{summary}</p>
                <div class="update-meta">
                    <span class=badge_class(source)>{source_label(source)}</span>
                    {version_shift}
                    {repository.map(|repo| view! { <span class="meta-item meta-repo">{repo}</span> })}
                    {kind.map(|value| view! { <span class="meta-item">{value}</span> })}
                    {size.map(|value| view! { <span class="meta-item">{format!("Download {value}")}</span> })}
                </div>
            </div>
        </article>
    }
}
