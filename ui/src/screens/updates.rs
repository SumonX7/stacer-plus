use leptos::prelude::*;
use stacer_plus_shared::{PackageSource, UpdateAction, UpdateItem, UpdatesPayload};

use crate::components::{
    badge_class, AppIcon, EmptyState, ErrorPanel, PageHead, SkeletonRows, SourceStatusList,
};
use crate::format::{download_mb, download_total, format_timestamp, source_label};
use crate::icons::Icon;
use crate::state::{AppState, Load, PendingDialog};

const SOURCES: [PackageSource; 3] = [
    PackageSource::Rpm,
    PackageSource::Flatpak,
    PackageSource::Snap,
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filter_combines_source_and_package_metadata() {
        let item = UpdateItem {
            id: "rpm:demo:x86_64:2".into(),
            name: "demo".into(),
            display_name: "Photo editor".into(),
            summary: "Adjust contrast".into(),
            current_version: Some("1.0".into()),
            available_version: Some("2.0".into()),
            arch: Some("x86_64".into()),
            source: PackageSource::Rpm,
            installation: None,
            repository: Some("Main Repo".into()),
            kind: Some("package".into()),
            security: false,
            size_bytes: None,
        };
        for needle in [
            "",
            "demo",
            "photo",
            "contrast",
            "1.0",
            "2.0",
            "main repo",
            "x86_64",
        ] {
            assert!(matches_update(&item, "rpm", needle));
            assert!(matches_update(&item, "", needle));
            assert!(!matches_update(&item, "flatpak", needle));
        }
        assert!(!matches_update(&item, "", "missing"));
    }
}

fn matches_update(item: &UpdateItem, source: &str, query: &str) -> bool {
    if !source.is_empty() && item.source.key() != source {
        return false;
    }
    query.is_empty()
        || [
            Some(item.name.as_str()),
            Some(item.display_name.as_str()),
            Some(item.summary.as_str()),
            item.repository.as_deref(),
            item.current_version.as_deref(),
            item.available_version.as_deref(),
            item.arch.as_deref(),
            item.kind.as_deref(),
            item.installation.as_deref(),
        ]
        .into_iter()
        .flatten()
        .any(|field| field.to_lowercase().contains(query))
}

#[component]
pub fn UpdatesScreen(state: AppState) -> impl IntoView {
    let checking =
        move || state.refreshing.get() || state.updates.with(|load| matches!(load, Load::Loading));
    let dialog_blocked = move || checking() || state.pending.get().is_some();
    let search = RwSignal::new(String::new());
    let source = RwSignal::new(String::new());

    view! {
        <div class="screen">
            <PageHead
                title="Updates"
                subtitle="RPM checks use local data. Refresh metadata to fetch the latest repository lists."
            >
                <button
                    type="button"
                    class="btn btn--ghost"
                    disabled=dialog_blocked
                    on:click=move |_| state.reload_updates()
                >
                    <span class=move || if checking() { "spin" } else { "" }>
                        <Icon name="refresh" size=18 />
                    </span>
                    {move || if checking() {"Checking…"} else {"Check again"}}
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

            <super::mirrors::Mirrors state />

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
                Load::Ready(payload) => ready_updates(state, payload, search, source),
            }}
        </div>
    }
}

fn warnings_block(state: AppState, payload: &UpdatesPayload) -> Option<AnyView> {
    let mut lines = payload.warnings.clone();
    if payload.reboot_needed == Some(true) {
        lines.insert(
            0,
            "Reboot required. Save your work and restart your computer.".into(),
        );
    }
    let incomplete = !payload.incomplete_sources.is_empty();
    if incomplete {
        let names = payload
            .incomplete_sources
            .iter()
            .map(|s| s.label())
            .collect::<Vec<_>>()
            .join(", ");
        lines.push(format!("Incomplete check: {names}. Actions for these sources are disabled until the check succeeds."));
    }
    if lines.is_empty() {
        return None;
    }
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
                {incomplete.then(|| view! {
                    <div class="toolbar-row">
                        <button type="button" class="btn btn--ghost"
                            disabled=move || state.refreshing.get() || state.pending.get().is_some()
                            on:click=move |_| state.reload_updates()>
                            <Icon name="refresh" size=16 /> "Retry update check"
                        </button>
                    </div>
                })}
            </div>
        }
        .into_any(),
    )
}

fn ready_updates(
    state: AppState,
    payload: UpdatesPayload,
    search: RwSignal<String>,
    source: RwSignal<String>,
) -> AnyView {
    let incomplete = !payload.incomplete_sources.is_empty();
    let checked = format!(
        "{} {}",
        if incomplete {
            "Last attempt"
        } else {
            "Last checked"
        },
        format_timestamp(payload.checked_at_ms)
    );
    let warnings = warnings_block(state, &payload);
    let sources = payload.sources;
    let items = payload.items;
    let available = |kind| sources.iter().any(|s| s.source == kind && s.available);
    let rpm = available(PackageSource::Rpm);
    let flatpak = available(PackageSource::Flatpak);
    let actions = (rpm || flatpak).then(|| view! {
        <div class="toolbar-row">
            {rpm.then(|| review_button(state, "Review full distribution upgrade", false, move || {
                let kind = source.get_untracked();
                let query = search.get_untracked().trim().to_lowercase();
                let (visible, listed) = state.updates.with_untracked(|load| {
                    let Load::Ready(scan) = load else { return (0, 0) };
                    let rpms = scan.items.iter().filter(|item| item.source == PackageSource::Rpm);
                    (rpms.clone().filter(|item| matches_update(item, &kind, &query)).count(), rpms.count())
                });
                PendingDialog::Update { action: UpdateAction::DistUpgrade, visible, listed }
            }))}
            {flatpak.then(|| review_button(state, "Review unused Flatpak runtimes", false, || PendingDialog::Cleanup))}
        </div>
    });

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
            <p class="result-count">{checked}</p>
            {warnings}
            <EmptyState
                icon=if incomplete {"alert"} else {"check"}
                title=if incomplete {"Update check incomplete"} else {"No pending updates found"}
                message=if incomplete {"Some sources could not be checked. Try again after resolving the error above."} else {"Available sources reported no updates. RPM results use local repository metadata."}
            >
                {actions}
            </EmptyState>
        }
        .into_any();
    }

    let total = items.len();
    let download = download_total(items.iter().map(|item| item.size_bytes));
    let source_sizes = SOURCES.map(|source| {
        download_total(
            items
                .iter()
                .filter(|i| i.source == source)
                .map(|i| i.size_bytes),
        )
    });
    let totals = SOURCES.map(|kind| {
        (
            kind,
            items.iter().filter(|item| item.source == kind).count(),
        )
    });
    let options = totals.into_iter().map(|(kind,count)| {
        let available = available(kind);
        let label = if !available {format!("{} · unavailable", kind.label())}
            else if payload.incomplete_sources.contains(&kind) {format!("{} · incomplete", kind.label())}
            else {format!("{} ({count})",kind.label())};
        view!{<option value=kind.key() disabled=!available prop:selected=move || source.get()==kind.key()>{label}</option>}
    }).collect::<Vec<_>>();
    let filter = Memo::new(move |_| (source.get(), search.get().trim().to_lowercase()));
    let filtered = Memo::new(move |_| {
        let (kind, query) = filter.get();
        items
            .iter()
            .filter(|item| matches_update(item, &kind, &query))
            .cloned()
            .collect::<Vec<_>>()
    });
    let shown = move || filtered.with(Vec::len);

    let groups: Vec<AnyView> = totals
        .into_iter()
        .zip(source_sizes)
        .filter_map(|((kind, count), size)| {
            (count > 0).then(|| update_group(state, kind, count, size, filtered))
        })
        .collect();

    view! {
        <section class="panel toolbar-panel" aria-label="Filter updates">
            <div class="toolbar-row">
                <div class="search-field">
                    <span class="search-icon"><Icon name="search" size=18 /></span>
                    <input type="search" class="search-input" id="update-search" aria-label="Search updates"
                        placeholder="Search packages, versions or repositories…" autocomplete="off" spellcheck="false"
                        prop:value=move || search.get() on:input=move |ev| search.set(event_target_value(&ev)) />
                    {move || (!search.get().is_empty()).then(|| view! {
                        <button class="search-clear" aria-label="Clear search" on:click=move |_| search.set(String::new())><Icon name="x" size=16 /></button>
                    })}
                </div>
                <label class="sort-field"><span class="sort-label">"Source"</span>
                    <select aria-label="Update source" class="select" on:change=move |ev| source.set(event_target_value(&ev))>
                        <option value="" prop:selected=move || source.get().is_empty()>"All sources"</option>
                        {options}
                    </select>
                </label>
            </div>
            <div class="toolbar-row toolbar-row--secondary result-count">
                <span role="status">{move || format!("Showing {} of {}", shown(), crate::format::pluralize(total, "update", "updates"))}</span>
                <span>{format!("All listed downloads: {download}")}</span>
                <span>{checked}</span>
            </div>
        </section>
        {warnings}
        {actions}
        {move || (shown()==0).then(|| view! {
            <EmptyState icon="search" title="No matching updates" message="Try a different name, version or source.">
                <button class="btn btn--ghost" on:click=move |_| {search.set(String::new());source.set(String::new());}>"Clear filters"</button>
            </EmptyState>
        })}
        <div class="update-groups">{groups}</div>
    }
    .into_any()
}

fn review_button(
    state: AppState,
    label: &'static str,
    primary: bool,
    pending: impl Fn() -> PendingDialog + Copy + 'static,
) -> AnyView {
    let allowed = state
        .updates
        .with_untracked(|scan| pending().scan_allows(scan));
    view! {
        <button type="button" class=if primary { "btn btn--primary" } else { "btn btn--ghost" }
            disabled=move || !allowed || state.refreshing.get() || state.pending.get().is_some()
            on:click=move |_| state.pending.set(Some(pending()))>
            <Icon name="search" size=18 /> {label}
        </button>
    }
    .into_any()
}

fn update_group(
    state: AppState,
    source: PackageSource,
    count: usize,
    size: String,
    filtered: Memo<Vec<UpdateItem>>,
) -> AnyView {
    let group = Memo::new(move |_| {
        filtered.with(|items| {
            items
                .iter()
                .filter(|item| item.source == source)
                .cloned()
                .collect::<Vec<_>>()
        })
    });
    let shown = move || group.with(Vec::len);
    let (title, action, button_label) = match source {
        PackageSource::Local => return ().into_any(),
        PackageSource::Rpm => ("RPM packages", UpdateAction::Rpm, "Review RPM updates"),
        PackageSource::Flatpak => (
            "Flatpak apps and runtimes",
            UpdateAction::Flatpak,
            "Review Flatpak updates",
        ),
        PackageSource::Snap => ("Snap packages", UpdateAction::Snap, "Review Snap refresh"),
    };
    view! {
        <section class="panel update-group" hidden=move || shown()==0 aria-label=format!("{title} updates")>
            <header class="update-group-head">
                <div class="update-group-title">
                    <h2>
                        <span>{title}</span>
                        <span class="count-pill">{shown}</span>
                    </h2>
                    <p class="muted-note">{format!("Listed downloads for this source: {size}")}</p>
                    {move || (shown() < count).then(|| view! {
                        <p class="muted-note">{format!("Showing {} of {count}. The review includes updates hidden by filters.", shown())}</p>
                    })}
                </div>
                {review_button(state, button_label, true, move || PendingDialog::Update {
                    action, visible: group.with_untracked(Vec::len), listed: count,
                })}
            </header>
            {(action == UpdateAction::Rpm).then(|| view! {
                <p class="group-note">
                    <Icon name="info" size=16 />
                    <span>"RPM updates use zypper update. A full distribution upgrade uses zypper dup and can remove or downgrade packages."</span>
                </p>
            })}
            <ul class="update-list">
                <For each=move || group.get() key=|item| item.id.clone() let:item>
                    <li class="update-item"><UpdateRow item=item /></li>
                </For>
            </ul>
        </section>
    }
    .into_any()
}

#[component]
fn UpdateRow(item: UpdateItem) -> impl IntoView {
    let display_name = item.display_name.clone();
    let package_name = (item.name != display_name).then_some(item.name);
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
        .map(download_mb)
        .unwrap_or_else(|| "unknown".into());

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
            <AppIcon id=item.id label=display_name.clone() package_fallback=true />
            <div class="update-main">
                <div class="update-title-line">
                    <h3 class="update-title">{display_name}</h3>
                    {package_name.map(|name|view! {<span class="meta-item">{name}</span>})}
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
                    {item.arch.map(|arch|view!{<span class="meta-item">{arch}</span>})}
                    {version_shift}
                    {repository.map(|repo| view! { <span class="meta-item meta-repo">{repo}</span> })}
                    {kind.map(|value| view! { <span class="meta-item">{value}</span> })}
                    <span class="meta-item">{format!("Download: {size}")}</span>
                </div>
            </div>
        </article>
    }
}
