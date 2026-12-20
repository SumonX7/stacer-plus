use leptos::prelude::*;
use leptos::task::spawn_local;
use stacer_plus_shared::{ExportResult, InstalledApp, InstalledPayload, PackageSource};

use crate::bridge;
use crate::components::{
    badge_class, AppIcon, EmptyState, ErrorPanel, Fact, PageHead, SkeletonRows, SourceStatusList,
    Spinner,
};
use crate::format::{
    format_size_optional, format_timestamp, pluralize, source_full_label, source_label,
};
use crate::icons::Icon;
use crate::state::{AppState, Load, PendingDialog, ToastTone};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Scope {
    Apps,
    All,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum SortMode {
    Name,
    Size,
    Recent,
}

#[derive(Clone, Copy)]
struct InstalledUi {
    state: AppState,
    search: RwSignal<String>,
    scope: RwSignal<Scope>,
    source: RwSignal<Option<PackageSource>>,
    sort: RwSignal<SortMode>,
    limit: RwSignal<usize>,
    selected: RwSignal<Option<String>>,
    filtered: Memo<Vec<InstalledApp>>,
    selected_app: Memo<Option<InstalledApp>>,
}

pub fn focus_search() {
    if let Some(input) = web_sys::window()
        .and_then(|window| window.document())
        .and_then(|document| document.get_element_by_id("package-search"))
        .and_then(|element| {
            use wasm_bindgen::JsCast;
            element.dyn_into::<web_sys::HtmlElement>().ok()
        })
    {
        let _ = input.focus();
    }
}

#[component]
pub fn InstalledScreen(state: AppState) -> impl IntoView {
    let search = RwSignal::new(String::new());
    let scope = RwSignal::new(Scope::Apps);
    let source = RwSignal::new(Option::<PackageSource>::None);
    let sort = RwSignal::new(SortMode::Name);
    let limit = RwSignal::new(50usize);
    let selected = RwSignal::new(Option::<String>::None);
    let exporting = RwSignal::new(false);

    Effect::new(move |_| {
        let _ = (search.get(), scope.get(), source.get(), sort.get());
        limit.set(50);
    });

    Effect::new(move |_| {
        let Load::Ready(payload) = state.installed.get() else {
            return;
        };
        if let Some(id) = selected.get() {
            if !payload.items.iter().any(|app| app.id == id) {
                selected.set(None);
            }
        }
    });

    let filtered = Memo::new(move |_| {
        let Load::Ready(payload) = state.installed.get() else {
            return Vec::new();
        };
        let query = search.get().trim().to_lowercase();
        let current_scope = scope.get();
        let current_source = source.get();
        let current_sort = sort.get();
        let mut items: Vec<InstalledApp> = payload
            .items
            .into_iter()
            .filter(|app| {
                if current_scope == Scope::Apps && !app.is_app {
                    return false;
                }
                if let Some(wanted) = current_source {
                    if app.source != wanted {
                        return false;
                    }
                }
                if query.is_empty() {
                    return true;
                }
                let display = app.display_name.to_lowercase();
                let name = app.name.to_lowercase();
                let summary = app.summary.to_lowercase();
                let version = app.version.to_lowercase();
                let repository = app.repository.as_deref().unwrap_or("").to_lowercase();
                display.contains(&query)
                    || name.contains(&query)
                    || summary.contains(&query)
                    || version.contains(&query)
                    || repository.contains(&query)
            })
            .collect();
        let by_name = |a: &InstalledApp, b: &InstalledApp| {
            a.display_name
                .to_lowercase()
                .cmp(&b.display_name.to_lowercase())
                .then_with(|| a.name.cmp(&b.name))
        };
        match current_sort {
            SortMode::Name => items.sort_by(by_name),
            SortMode::Size => items.sort_by(|a, b| {
                b.size_bytes
                    .cmp(&a.size_bytes)
                    .then_with(|| by_name(a, b))
            }),
            SortMode::Recent => items.sort_by(|a, b| {
                b.installed_at
                    .unwrap_or(0)
                    .cmp(&a.installed_at.unwrap_or(0))
                    .then_with(|| by_name(a, b))
            }),
        }
        items
    });

    let selected_app = Memo::new(move |_| {
        let id = selected.get()?;
        let Load::Ready(payload) = state.installed.get() else {
            return None;
        };
        payload.items.into_iter().find(|app| app.id == id)
    });

    let ui = InstalledUi {
        state,
        search,
        scope,
        source,
        sort,
        limit,
        selected,
        filtered,
        selected_app,
    };

    let on_export = move |_| {
        if exporting.get_untracked() {
            return;
        }
        exporting.set(true);
        spawn_local(async move {
            let outcome = bridge::call::<Option<ExportResult>>("export_inventory", bridge::empty_args()).await;
            exporting.set(false);
            match outcome {
                Ok(Some(result)) => state.toast(
                    format!(
                        "Exported {} to {}",
                        pluralize(result.rows, "package", "packages"),
                        result.path
                    ),
                    ToastTone::Success,
                ),
                Ok(None) => {}
                Err(error) => state.toast(error.message, ToastTone::Error),
            }
        });
    };

    view! {
        <div class="screen">
            <PageHead
                title="Installed software"
                subtitle="Search, inspect and remove apps and packages. Nothing runs until you confirm."
            >
                <button
                    type="button"
                    class="btn btn--ghost"
                    disabled=move || exporting.get() || state.refreshing.get()
                    on:click=on_export
                >
                    {move || if exporting.get() {
                        view! { <Spinner /> "Exporting…" }.into_any()
                    } else {
                        view! { <Icon name="download" size=18 /> "Export CSV" }.into_any()
                    }}
                </button>
                <button
                    type="button"
                    class="icon-btn icon-btn--bordered"
                    aria-label="Reload installed software"
                    title="Reload installed software"
                    disabled=move || state.refreshing.get() || matches!(state.installed.get(), Load::Loading)
                    on:click=move |_| state.reload_installed()
                >
                    <span class=move || if state.refreshing.get() { "spin" } else { "" }>
                        <Icon name="refresh" size=20 />
                    </span>
                </button>
            </PageHead>

            {move || match state.installed.get() {
                Load::Loading => view! {
                    <div class="panel list-panel">
                        <SkeletonRows rows=8 />
                    </div>
                }
                .into_any(),
                Load::Failed(error) => view! {
                    <ErrorPanel
                        title="Could not list installed software".to_string()
                        message=error.message.clone()
                        detail=error.detail.clone()
                        on_retry=Callback::new(move |_| state.reload_installed())
                    />
                }
                .into_any(),
                Load::Ready(payload) => ready_installed(ui, payload),
            }}
        </div>
    }
}

fn ready_installed(ui: InstalledUi, payload: InstalledPayload) -> AnyView {
    let state = ui.state;
    let search = ui.search;
    let scope = ui.scope;
    let source = ui.source;
    let sort = ui.sort;
    let limit = ui.limit;
    let selected = ui.selected;
    let filtered = ui.filtered;
    let selected_app = ui.selected_app;
    let sort_select: NodeRef<leptos::html::Select> = NodeRef::new();

    let apps_total = move || match state.installed.get() {
        Load::Ready(payload) => payload.items.iter().filter(|app| app.is_app).count(),
        _ => 0,
    };
    let all_total = move || match state.installed.get() {
        Load::Ready(payload) => payload.items.len(),
        _ => 0,
    };
    let scope_total = move || match scope.get() {
        Scope::Apps => apps_total(),
        Scope::All => all_total(),
    };
    let source_count = move |wanted: PackageSource| -> usize {
        let Load::Ready(payload) = state.installed.get() else {
            return 0;
        };
        let current_scope = scope.get();
        payload
            .items
            .iter()
            .filter(|app| app.source == wanted && (current_scope == Scope::All || app.is_app))
            .count()
    };

    let warnings = (!payload.warnings.is_empty()).then(|| {
        let lines = payload.warnings.clone();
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
    });

    let sources_for_empty = payload.sources.clone();
    let has_any_tool = payload.sources.iter().any(|status| status.available);

    view! {
        <div class="installed-layout" class:has-detail=move || selected_app.get().is_some()>
            <div class="installed-main">
                <div class="panel toolbar-panel">
                    <div class="toolbar-row">
                        <div class="search-field">
                            <span class="search-icon" aria-hidden="true"><Icon name="search" size=18 /></span>
                            <input
                                id="package-search"
                                type="search"
                                class="search-input"
                                placeholder="Search apps, packages, repositories…"
                                aria-label="Search installed software"
                                autocomplete="off"
                                spellcheck="false"
                                prop:value=move || search.get()
                                on:input=move |ev| search.set(event_target_value(&ev))
                            />
                            {move || (!search.get().is_empty()).then(|| view! {
                                <button
                                    type="button"
                                    class="search-clear"
                                    aria-label="Clear search"
                                    on:click=move |_| {
                                        search.set(String::new());
                                        focus_search();
                                    }
                                >
                                    <Icon name="x" size=16 />
                                </button>
                            })}
                        </div>
                        <div class="segmented" role="group" aria-label="Package scope">
                            <button
                                type="button"
                                class="segmented-btn"
                                class:is-active=move || scope.get() == Scope::Apps
                                aria-pressed=move || if scope.get() == Scope::Apps { "true" } else { "false" }
                                on:click=move |_| scope.set(Scope::Apps)
                            >
                                "Apps"
                                <span class="count">{move || apps_total()}</span>
                            </button>
                            <button
                                type="button"
                                class="segmented-btn"
                                class:is-active=move || scope.get() == Scope::All
                                aria-pressed=move || if scope.get() == Scope::All { "true" } else { "false" }
                                on:click=move |_| scope.set(Scope::All)
                            >
                                "All packages"
                                <span class="count">{move || all_total()}</span>
                            </button>
                        </div>
                    </div>
                    <div class="toolbar-row toolbar-row--secondary">
                        <div class="chips" role="group" aria-label="Package source">
                            <button
                                type="button"
                                class="chip"
                                class:is-active=move || source.get().is_none()
                                aria-pressed=move || if source.get().is_none() { "true" } else { "false" }
                                on:click=move |_| source.set(None)
                            >
                                "All sources"
                                <span class="count">{move || scope_total()}</span>
                            </button>
                            {[PackageSource::Rpm, PackageSource::Flatpak, PackageSource::Snap]
                                .into_iter()
                                .map(|wanted| view! {
                                    <button
                                        type="button"
                                        class="chip"
                                        class:is-active=move || source.get() == Some(wanted)
                                        aria-pressed=move || if source.get() == Some(wanted) { "true" } else { "false" }
                                        on:click=move |_| source.set(Some(wanted))
                                    >
                                        {source_label(wanted)}
                                        <span class="count">{move || source_count(wanted)}</span>
                                    </button>
                                })
                                .collect::<Vec<_>>()}
                        </div>
                        <label class="sort-field">
                            <span class="sort-label">"Sort"</span>
                            <select
                                node_ref=sort_select
                                class="select"
                                aria-label="Sort packages"
                                on:change=move |ev| {
                                    let value = event_target_value(&ev);
                                    sort.set(match value.as_str() {
                                        "size" => SortMode::Size,
                                        "recent" => SortMode::Recent,
                                        _ => SortMode::Name,
                                    });
                                }
                            >
                                <option value="name">"Name A–Z"</option>
                                <option value="size">"Largest first"</option>
                                <option value="recent">"Recently installed"</option>
                            </select>
                        </label>
                    </div>
                </div>

                {warnings}

                <div class="panel list-panel">
                    {move || {
                        let items = filtered.get();
                        let total = items.len();
                        if total == 0 {
                            if all_total() == 0 && !has_any_tool {
                                return view! {
                                    <EmptyState
                                        icon="package"
                                        title="No package tools found"
                                        message="Stacer Plus looks for zypper and rpm, Flatpak and Snap. None of them answered on this system, so there is nothing to list yet."
                                    >
                                        <button
                                            type="button"
                                            class="btn btn--primary"
                                            on:click=move |_| state.reload_installed()
                                        >
                                            <Icon name="refresh" size=18 />
                                            "Check again"
                                        </button>
                                    </EmptyState>
                                    <SourceStatusList statuses=sources_for_empty.clone() />
                                }
                                .into_any();
                            }
                            if all_total() == 0 {
                                return view! {
                                    <EmptyState
                                        icon="package"
                                        title="Nothing installed yet"
                                        message="zypper, Flatpak and Snap reported no packages. Install software with your usual tools and it will appear here."
                                    >
                                        <button
                                            type="button"
                                            class="btn btn--primary"
                                            on:click=move |_| state.reload_installed()
                                        >
                                            <Icon name="refresh" size=18 />
                                            "Check again"
                                        </button>
                                    </EmptyState>
                                }
                                .into_any();
                            }
                            return view! {
                                <EmptyState
                                    icon="search"
                                    title="No matches in this view"
                                    message="Try a shorter name, another source, or clear the filters to see all packages again."
                                >
                                    <button
                                        type="button"
                                        class="btn btn--primary"
                                        on:click=move |_| {
                                            search.set(String::new());
                                            source.set(None);
                                            scope.set(Scope::All);
                                            sort.set(SortMode::Name);
                                            if let Some(element) = sort_select.get() {
                                                element.set_value("name");
                                            }
                                            focus_search();
                                        }
                                    >
                                        <Icon name="list-filter" size=18 />
                                        "Clear filters"
                                    </button>
                                </EmptyState>
                            }
                            .into_any();
                        }
                        let shown = limit.get().min(total);
                        let remaining = total - shown;
                        let noun = match scope.get() {
                            Scope::Apps => "apps",
                            Scope::All => "packages",
                        };
                        let visible: Vec<InstalledApp> = items.into_iter().take(shown).collect();
                        view! {
                            <p class="result-count" role="status" aria-live="polite">
                                "Showing " <strong>{shown}</strong> " of " <strong>{total}</strong> " " {noun}
                            </p>
                            <ul class="package-list">
                                {visible
                                    .into_iter()
                                    .map(|app| view! {
                                        <li class="package-item">
                                            <PackageRow app=app selected=selected />
                                        </li>
                                    })
                                    .collect::<Vec<_>>()}
                            </ul>
                            {(remaining > 0).then(|| view! {
                                <div class="list-more">
                                    <button
                                        type="button"
                                        class="btn btn--ghost"
                                        on:click=move |_| limit.update(|n| *n += 60)
                                    >
                                        "Show " {remaining.min(60)} " more"
                                    </button>
                                    <span class="muted-note">{format!("{remaining} more below")}</span>
                                </div>
                            })}
                        }
                        .into_any()
                    }}
                </div>
            </div>

            {move || selected_app.get().map(|app| detail_panel(ui, app))}
        </div>
        <div class="sr-only" aria-live="polite">{move || all_total().to_string()}</div>
    }
    .into_any()
}

#[component]
fn PackageRow(app: InstalledApp, selected: RwSignal<Option<String>>) -> impl IntoView {
    let id = app.id.clone();
    let display_name = app.display_name.clone();
    let summary = if app.summary.trim().is_empty() {
        "No description was provided by the package manager.".to_string()
    } else {
        app.summary.clone()
    };
    let version = app.version.clone();
    let repository = app.repository.clone();
    let source = app.source;
    let size = app.size_bytes;
    let safety = stacer_plus_shared::UninstallSafety::for_app(&app);
    let safety_class = format!("safety-badge safety-badge--{}", safety.level);
    let safety_detail = safety.detail;
    let safety_label = safety.label;
    let selected_id = id.clone();
    let pressed_id = id.clone();

    view! {
        <button
            type="button"
            class="package-row"
            class:is-selected=move || selected.get().as_deref() == Some(selected_id.as_str())
            aria-pressed=move || if selected.get().as_deref() == Some(pressed_id.as_str()) { "true" } else { "false" }
            on:click=move |_| selected.set(Some(id.clone()))
        >
            <AppIcon id=id.clone() label=display_name.clone() />
            <span class="package-main">
                <span class="package-title">{display_name}</span>
                <span class="package-summary">{summary}</span>
                <span class="package-meta">
                    <span class=badge_class(source)>{source_label(source)}</span>
                    <span class=safety_class title=safety_detail>{safety_label}</span>
                    <span class="meta-item">{version}</span>
                    {repository.map(|repo| view! { <span class="meta-item meta-repo">{repo}</span> })}
                </span>
            </span>
            <span class="package-side">
                <span class="package-size">{format_size_optional(size)}</span>
                <span class="package-chevron" aria-hidden="true"><Icon name="chevron-right" size=18 /></span>
            </span>
        </button>
    }
}

fn detail_panel(ui: InstalledUi, app: InstalledApp) -> AnyView {
    let state = ui.state;
    let selected = ui.selected;
    let display_name = app.display_name.clone();
    let name = app.name.clone();
    let summary = if app.summary.trim().is_empty() {
        "No description was provided by the package manager.".to_string()
    } else {
        app.summary.clone()
    };
    let source = app.source;
    let is_app = app.is_app;
    let protected = app.protected;
    let protected_reason = app.protected_reason.clone().unwrap_or_else(|| {
        "Stacer Plus does not remove packages that the desktop, boot process or package manager depends on."
            .to_string()
    });
    let admin_required = match source {
        PackageSource::Flatpak => app.installation.as_deref() != Some("user"),
        _ => true,
    };
    let app_for_remove = app.clone();
    let safety = stacer_plus_shared::UninstallSafety::for_app(&app);
    let safety_class = format!("safety-badge safety-badge--{}", safety.level);
    let safety_detail = safety.detail;
    let safety_label = safety.label;

    let version = app.version.clone();
    let source_text = source_full_label(source, app.installation.as_deref());
    let repository = app
        .repository
        .clone()
        .unwrap_or_else(|| "Not reported".to_string());
    let category = app
        .category
        .clone()
        .unwrap_or_else(|| "Uncategorized".to_string());
    let arch = app.arch.clone().unwrap_or_else(|| "Not reported".to_string());
    let runtime = app.runtime.clone();
    let installed_at = app
        .installed_at
        .map(|secs| format_timestamp(secs.saturating_mul(1000)))
        .unwrap_or_else(|| "Not reported".to_string());
    let size = format_size_optional(app.size_bytes);
    let id = app.id.clone();

    view! {
        <button
            type="button"
            class="sheet-backdrop"
            aria-label="Close package details"
            tabindex="-1"
            on:click=move |_| selected.set(None)
        ></button>
        <aside class="detail-panel" aria-label="Package details">
            <header class="detail-head">
                <AppIcon id=app.id.clone() label=display_name.clone() large=true />
                <div class="detail-title">
                    <h2>{display_name.clone()}</h2>
                    <p class="detail-pkg">{name}</p>
                </div>
                <button
                    type="button"
                    class="icon-btn"
                    aria-label="Close package details"
                    on:click=move |_| selected.set(None)
                >
                    <Icon name="x" size=20 />
                </button>
            </header>
            <div class="detail-body">
                <div class="detail-badges">
                    <span class=badge_class(source)>{source_label(source)}</span>
                    <span class=safety_class title=safety_detail>{safety_label}</span>
                    {is_app.then(|| view! { <span class="badge badge--soft">"Desktop app"</span> })}
                </div>
                <p class="detail-summary">{summary}</p>

                {if protected {
                    view! {
                        <div class="protected-note">
                            <Icon name="shield-check" size=20 />
                            <div>
                                <strong>"Protected system package"</strong>
                                <p>{protected_reason}</p>
                            </div>
                        </div>
                        <button type="button" class="btn btn--danger btn--block" disabled=true>
                            <Icon name="lock" size=18 />
                            "Protected package"
                        </button>
                    }
                    .into_any()
                } else {
                    view! {
                        <button
                            type="button"
                            class="btn btn--danger btn--block"
                            on:click=move |_| state.pending.set(Some(PendingDialog::Remove(app_for_remove.clone())))
                        >
                            <Icon name="trash" size=18 />
                            "Uninstall"
                        </button>
                    }
                    .into_any()
                }}

                <p class="detail-hint">
                    <Icon name="lock" size=16 />
                    {if admin_required {
                        "Stacer Plus shows the exact command first, then openSUSE asks for an administrator password."
                    } else {
                        "Runs as your user account; no administrator password is needed. Stacer Plus shows the exact command first."
                    }}
                </p>

                <dl class="facts detail-facts">
                    <Fact label="Version" value=version />
                    <Fact label="Source" value=source_text />
                    <Fact label="Repository" value=repository />
                    <Fact label="Category" value=category />
                    <Fact label="Architecture" value=arch />
                    {runtime.map(|value| view! { <Fact label="Runtime" value=value /> })}
                    <Fact label="Installed" value=installed_at />
                    <Fact label="Disk size" value=size />
                    <Fact label="Package id" value=id mono=true />
                </dl>
            </div>
        </aside>
    }
    .into_any()
}
