use leptos::prelude::*;
use leptos::task::spawn_local;
use stacer_plus_shared::{
    ExportResult, InstallReason, InstalledApp, InstalledPayload, PackageSource,
};
use wasm_bindgen::JsCast;

use crate::bridge;
use crate::components::{
    badge_class, AppIcon, EmptyState, ErrorPanel, Fact, PageHead, SkeletonRows, Spinner,
};
use crate::format::{
    format_size_optional, format_timestamp, pluralize, source_full_label, source_label,
};
use crate::icons::Icon;
use crate::state::{AppState, Load, PendingDialog, ToastTone};

use crate::state::InstalledScope as Scope;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Tab {
    System,
    Rpm,
    Flatpak,
    Local,
    Snap,
}

impl Tab {
    fn of(app: &InstalledApp) -> Self {
        match app.source {
            PackageSource::Local => Self::Local,
            PackageSource::Flatpak => Self::Flatpak,
            PackageSource::Snap => Self::Snap,
            PackageSource::Rpm => {
                let group = app.category.as_deref().unwrap_or_default();
                let system_group = group == "System dependency"
                    || group.starts_with("System/")
                    || group.starts_with("Public Keys")
                    || group == "Metapackages"
                    || group.starts_with("Development/Libraries/");
                let system_role = matches!(
                    app.name.as_str(),
                    "gdm"
                        | "gnome-control-center"
                        | "gnome-session"
                        | "gnome-shell"
                        | "mutter"
                        | "nautilus"
                        | "systemd"
                        | "NetworkManager"
                        | "rpm"
                        | "zypper"
                        | "libzypp"
                ) || app.name.starts_with("patterns-")
                    || app.name.starts_with("kernel-");
                if app.protected || system_group || system_role {
                    Self::System
                } else {
                    Self::Rpm
                }
            }
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::System => "System",
            Self::Rpm => "RPM",
            Self::Flatpak => "Flatpak",
            Self::Local => "Local",
            Self::Snap => "Snap",
        }
    }

    fn default_view(self) -> Scope {
        match self {
            Self::Flatpak | Self::Local => Scope::Apps,
            _ => Scope::All,
        }
    }

    fn empty(self) -> (&'static str, &'static str) {
        match self {
            Self::System => (
                "No system records found",
                "Check that the RPM database is available, then reload the list.",
            ),
            Self::Rpm => (
                "No other RPMs found",
                "The System tab lists core RPM packages and their dependencies.",
            ),
            Self::Flatpak => (
                "No Flatpaks found",
                "Apps and runtimes from both user and system installations appear here.",
            ),
            Self::Local => (
                "No local software found",
                "Stacer Plus checks desktop launchers for local executables and missing targets.",
            ),
            Self::Snap => ("No snaps found", "Reload the list after installing a snap."),
        }
    }
}

fn scope_for(tab: Tab, key: &str) -> Option<Scope> {
    view_choices(tab)
        .into_iter()
        .find(|(_, candidate, _)| *candidate == key)
        .map(|(scope, _, _)| scope)
}

fn removal_label(app: &InstalledApp) -> Option<&'static str> {
    if app.read_only || app.protected || Scope::Leftovers.includes(app) {
        return None;
    }
    if app.source != PackageSource::Local {
        return Some("Uninstall");
    }
    if app.id.strip_prefix("local:") != Some(app.name.as_str()) {
        return None;
    }
    if app.launcher_missing {
        return (app.name == "/opt/ML AI Code/mlai-code").then_some("Remove broken launcher");
    }
    let path = std::path::Path::new(&app.name);
    let appimage = path.parent().is_some_and(|p| p.ends_with("Applications"))
        && path
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("appimage"));
    (app.is_app
        && !path.starts_with("/opt")
        && (appimage || path.ends_with(".local/zed.app/bin/zed")))
    .then_some("Move to Trash")
}

fn filtered_indices(
    items: &[InstalledApp],
    tab: Tab,
    scope: Scope,
    query: &str,
    sort: SortMode,
) -> Vec<usize> {
    let query = query.trim().to_lowercase();
    let mut matches: Vec<usize> = items
        .iter()
        .enumerate()
        .filter(|(_, app)| Tab::of(app) == tab && scope.includes(app))
        .filter(|(_, app)| {
            query.is_empty()
                || app.display_name.to_lowercase().contains(&query)
                || app.name.to_lowercase().contains(&query)
                || app.summary.to_lowercase().contains(&query)
                || app.version.to_lowercase().contains(&query)
                || app
                    .repository
                    .as_deref()
                    .unwrap_or_default()
                    .to_lowercase()
                    .contains(&query)
                || app
                    .aliases
                    .iter()
                    .any(|alias| alias.to_lowercase().contains(&query))
                || app.id.to_lowercase().contains(&query)
        })
        .map(|(index, _)| index)
        .collect();
    matches.sort_by(|left, right| {
        let a = &items[*left];
        let b = &items[*right];
        let by_name = || {
            a.display_name
                .to_lowercase()
                .cmp(&b.display_name.to_lowercase())
                .then_with(|| a.name.cmp(&b.name))
        };
        let apps_first = || Scope::Apps.includes(b).cmp(&Scope::Apps.includes(a));
        match sort {
            SortMode::AppsFirst => apps_first().then_with(by_name),
            SortMode::Name => by_name(),
            SortMode::Size => apps_first()
                .then_with(|| b.size_bytes.cmp(&a.size_bytes))
                .then_with(by_name),
            SortMode::Recent => b
                .installed_at
                .unwrap_or(0)
                .cmp(&a.installed_at.unwrap_or(0))
                .then_with(by_name),
        }
    });
    matches
}

fn view_choices(tab: Tab) -> Vec<(Scope, &'static str, &'static str)> {
    match tab {
        Tab::System => vec![
            (Scope::All, "all", "All system records"),
            (Scope::Apps, "apps", "Desktop apps"),
            (Scope::Components, "components", "System components"),
            (Scope::Protected, "protected", "Protected"),
        ],
        Tab::Rpm => vec![
            (Scope::All, "all", "All RPMs"),
            (Scope::Apps, "apps", "Desktop apps"),
            (Scope::Tools, "tools", "Tools & packages"),
            (Scope::Explicit, "explicit", "User installed"),
            (Scope::Automatic, "automatic", "Automatic"),
            (Scope::Protected, "protected", "Protected"),
        ],
        Tab::Flatpak => vec![
            (Scope::All, "all", "All Flatpaks"),
            (Scope::Apps, "apps", "Apps"),
            (Scope::Runtimes, "runtimes", "Runtimes & extensions"),
        ],
        Tab::Local => vec![
            (Scope::All, "all", "All Local records"),
            (Scope::Apps, "apps", "Installed apps"),
            (Scope::Launchers, "launchers", "Launcher only"),
            (Scope::Leftovers, "leftovers", "Leftovers"),
        ],
        Tab::Snap => vec![
            (Scope::All, "all", "All Snaps"),
            (Scope::Apps, "apps", "Apps"),
            (Scope::Tools, "tools", "Tools"),
            (Scope::Runtimes, "runtimes", "Runtimes"),
        ],
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum SortMode {
    AppsFirst,
    Name,
    Size,
    Recent,
}

#[derive(Clone, Copy)]
struct InstalledUi {
    state: AppState,
    search: RwSignal<String>,
    scope: RwSignal<Scope>,
    tab: RwSignal<Tab>,
    sort: RwSignal<SortMode>,
    limit: RwSignal<usize>,
    selected: RwSignal<Option<String>>,
    filtered: Memo<Vec<usize>>,
    selected_app: Memo<Option<InstalledApp>>,
}

pub fn focus_search() {
    focus_element("package-search");
}

fn focus_element(id: &str) {
    if let Some(input) = web_sys::window()
        .and_then(|window| window.document())
        .and_then(|document| document.get_element_by_id(id))
        .and_then(|element| element.dyn_into::<web_sys::HtmlElement>().ok())
    {
        let _ = input.focus();
    }
}

fn close_details(selected: RwSignal<Option<String>>) {
    let row = document()
        .query_selector(".installed-layout .package-row.is-selected")
        .ok()
        .flatten()
        .and_then(|el| el.dyn_into::<web_sys::HtmlElement>().ok());
    selected.set(None);
    request_animation_frame(move || {
        if let Some(row) = row {
            let _ = row.focus();
        }
    });
}

#[component]
pub fn InstalledScreen(state: AppState) -> impl IntoView {
    let search = RwSignal::new(String::new());
    let scope = state.installed_scope;
    let tab = RwSignal::new(match scope.get_untracked() {
        Scope::Automatic | Scope::Explicit | Scope::Tools => Tab::Rpm,
        Scope::Launchers | Scope::Leftovers => Tab::Local,
        Scope::Runtimes => Tab::Flatpak,
        _ => Tab::System,
    });
    let sort = RwSignal::new(SortMode::AppsFirst);
    let limit = RwSignal::new(50usize);
    let selected = RwSignal::new(Option::<String>::None);
    let exporting = RwSignal::new(false);

    Effect::new(move |_| {
        let _ = (search.get(), scope.get(), tab.get(), sort.get());
        limit.set(50);
    });

    let filtered = Memo::new(move |_| {
        let current_tab = tab.get();
        let query = search.get();
        let current_scope = scope.get();
        let current_sort = sort.get();
        state.installed.with(|load| {
            let Load::Ready(payload) = load else {
                return Vec::new();
            };
            filtered_indices(
                &payload.items,
                current_tab,
                current_scope,
                &query,
                current_sort,
            )
        })
    });

    let selected_app = Memo::new(move |_| {
        let id = selected.get()?;
        let visible = limit.get();
        state.installed.with(|load| {
            let Load::Ready(payload) = load else {
                return None;
            };
            filtered.with(|items| {
                items
                    .iter()
                    .take(visible)
                    .filter_map(|&i| payload.items.get(i))
                    .find(|app| app.id == id)
                    .cloned()
            })
        })
    });
    Effect::new(move |_| {
        if selected.get().is_some() && selected_app.get().is_none() {
            selected.set(None);
        }
    });

    let ui = InstalledUi {
        state,
        search,
        scope,
        tab,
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
            let outcome =
                bridge::call::<Option<ExportResult>>("export_inventory", bridge::empty_args())
                    .await;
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
        <div class="screen installed-screen" on:keydown=move |ev: web_sys::KeyboardEvent| {
            if ev.key() == "Escape" && selected.with_untracked(Option::is_some) {
                ev.prevent_default();
                close_details(selected);
            }
        }>
            <style>{include_str!("../../styles/installed.css")}</style>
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
                    disabled=move || state.refreshing.get() || state.installed.with(|l| matches!(l, Load::Loading))
                    on:click=move |_| state.reload_installed()
                >
                    <span class=move || if state.refreshing.get() { "spin" } else { "" }>
                        <Icon name="refresh" size=20 />
                    </span>
                </button>
            </PageHead>

            {move || state.installed.with(|load| match load {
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
            })}
        </div>
    }
}

fn ready_installed(ui: InstalledUi, payload: &InstalledPayload) -> AnyView {
    let state = ui.state;
    let search = ui.search;
    let scope = ui.scope;
    let tab = ui.tab;
    let sort = ui.sort;
    let limit = ui.limit;
    let selected = ui.selected;
    let filtered = ui.filtered;
    let selected_app = ui.selected_app;

    let tabs = [Tab::System, Tab::Rpm, Tab::Flatpak, Tab::Local, Tab::Snap];
    let available = |source| {
        payload
            .sources
            .iter()
            .any(|s| s.source == source && s.available)
    };
    let tab_count = if available(PackageSource::Snap) { 5 } else { 4 };
    let rpm_available = available(PackageSource::Rpm);
    let flatpak_available = available(PackageSource::Flatpak);
    let choose_tab = move |next: Tab| {
        if next != tab.get_untracked() {
            selected.set(None);
            tab.set(next);
            scope.set(next.default_view());
        }
    };
    if tab.get_untracked() == Tab::Snap && tab_count == 4 {
        choose_tab(Tab::System);
    }
    let count = move |view: Scope, wanted: Tab| {
        state.installed.with_untracked(|load| {
            let Load::Ready(data) = load else { return 0 };
            data.items
                .iter()
                .filter(|item| view.includes(item) && Tab::of(item) == wanted)
                .count()
        })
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

    view! {
        <div class="installed-layout" class:has-detail=move || selected_app.with(Option::is_some)>
            <div class="installed-main">
                <div class="panel toolbar-panel">
                    <div class="segmented" role="tablist" aria-label="Installed software">
                        {tabs.into_iter().take(tab_count).enumerate().map(|(index, wanted)| view! {
                            <button type="button" role="tab" class="segmented-btn"
                                id=format!("installed-tab-{}", wanted.label())
                                aria-controls="installed-results"
                                class:is-active=move || tab.get() == wanted
                                aria-selected=move || (tab.get() == wanted).to_string()
                                tabindex=move || if tab.get() == wanted { "0" } else { "-1" }
                                on:click=move |_| choose_tab(wanted)
                                on:keydown=move |ev: web_sys::KeyboardEvent| {
                                    let next = match ev.key().as_str() {
                                        "ArrowRight" => (index + 1) % tab_count,
                                        "ArrowLeft" => (index + tab_count - 1) % tab_count,
                                        "Home" => 0,
                                        "End" => tab_count - 1,
                                        _ => return,
                                    };
                                    ev.prevent_default();
                                    choose_tab(tabs[next]);
                                    focus_element(&format!("installed-tab-{}", tabs[next].label()));
                                }
                            >
                                {wanted.label()} " " <span class="count">{count(Scope::All, wanted)}</span>
                            </button>
                        }).collect::<Vec<_>>()}
                    </div>
                    <div class="toolbar-row">
                        <div class="search-field">
                            <span class="search-icon" aria-hidden="true"><Icon name="search" size=18 /></span>
                            <input
                                id="package-search"
                                type="search"
                                class="search-input"
                                placeholder=move || format!("Search in {}…", tab.get().label())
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
                        <label class="sort-field">
                            <span class="sort-label">"View"</span>
                            <select id="installed-view" class="select" aria-label="Package scope" on:change=move |ev| {
                                scope.set(scope_for(tab.get_untracked(), &event_target_value(&ev)).unwrap_or(Scope::All));
                            }>
                                {move || view_choices(tab.get())
                                    .into_iter()
                                    .map(|(view, key, label)| view! {
                                        <option value=key prop:selected=move || scope.get() == view>
                                            {format!("{label} ({})", count(view, tab.get()))}
                                        </option>
                                    })
                                    .collect::<Vec<_>>()}
                            </select>
                        </label>
                        <label class="sort-field">
                            <span class="sort-label">"Sort"</span>
                            <select
                                class="select"
                                aria-label="Sort packages"
                                on:change=move |ev| {
                                    let value = event_target_value(&ev);
                                    sort.set(match value.as_str() {
                                        "apps" => SortMode::AppsFirst,
                                        "size" => SortMode::Size,
                                        "recent" => SortMode::Recent,
                                        _ => SortMode::Name,
                                    });
                                }
                            >
                                <option value="apps" prop:selected=move || sort.get()==SortMode::AppsFirst>"Apps first"</option>
                                <option value="name" prop:selected=move || sort.get()==SortMode::Name>"Name A–Z"</option>
                                <option value="size" prop:selected=move || sort.get()==SortMode::Size>"Largest first"</option>
                                <option value="recent" prop:selected=move || sort.get()==SortMode::Recent>"Recently installed"</option>
                            </select>
                        </label>
                    </div>
                </div>

                {warnings}

                <div class="panel list-panel" id="installed-results" role="tabpanel"
                    aria-labelledby=move || format!("installed-tab-{}", tab.get().label())>
                    {move || {
                        let total = filtered.with(Vec::len);
                        if total == 0 {
                            let current = tab.get();
                            if count(Scope::All, current) == 0 {
                                let (title, message) = match current {
                                    Tab::System | Tab::Rpm if !rpm_available => ("RPM is unavailable", "Check that rpm is installed, then reload the list."),
                                    Tab::Flatpak if !flatpak_available => ("Flatpak is unavailable", "Install Flatpak to list apps and runtimes here."),
                                    _ => current.empty(),
                                };
                                return view! {
                                    <EmptyState icon="package" title=title message=message>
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
                            let searching = search.with(|s| !s.trim().is_empty());
                            let (title, message) = if searching {
                                ("No matches in this view", "Try a shorter name or clear the search.")
                            } else {
                                match (current, scope.get()) {
                                    (Tab::Flatpak, Scope::Apps) => ("No Flatpak apps installed", "This tab contains only runtimes and extensions."),
                                    (Tab::Local, Scope::Apps) => ("No installed local apps found", "This tab contains only broken launchers or leftover directories."),
                                    (_, Scope::Launchers) => ("No broken launchers found", "No local launchers point to missing executables."),
                                    (_, Scope::Leftovers) => ("No leftover directories found", "No empty installation folders were detected in the checked locations."),
                                    (_, Scope::Runtimes) => ("No runtimes found", "Choose another view to see the apps in this tab."),
                                    _ => ("No records in this view", "Choose another view to see more software in this tab."),
                                }
                            };
                            return view! {
                                <EmptyState icon=if searching { "search" } else { "package" } title=title message=message>
                                    <button
                                        type="button"
                                        class="btn btn--primary"
                                        on:click=move |_| {
                                            if searching {
                                                search.set(String::new());
                                                focus_search();
                                            } else {
                                                scope.set(Scope::All);
                                                focus_element("installed-view");
                                            }
                                        }
                                    >
                                        <Icon name="list-filter" size=18 />
                                        {if searching { "Clear search" } else { "Show all in this tab" }}
                                    </button>
                                </EmptyState>
                            }
                            .into_any();
                        }
                        let shown = limit.get().min(total);
                        let remaining = total - shown;
                        let noun = match (scope.get(), total) {
                            (Scope::Apps, 1) => "app",
                            (Scope::Apps, _) => "apps",
                            (Scope::Launchers, 1) => "launcher",
                            (Scope::Launchers, _) => "launchers",
                            (Scope::Leftovers, 1) => "leftover",
                            (Scope::Leftovers, _) => "leftovers",
                            (Scope::Runtimes, 1) => "runtime or extension",
                            (Scope::Runtimes, _) => "runtimes and extensions",
                            (Scope::All, 1) => "record",
                            (Scope::All, _) => "records",
                            (_, 1) => "package",
                            _ => "packages",
                        };
                        let visible: Vec<InstalledApp> = state.installed.with(|load| {
                            let Load::Ready(data) = load else { return Vec::new() };
                            filtered.with(|indices| indices.iter().take(shown).filter_map(|&i| data.items.get(i)).cloned().collect())
                        });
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
    }
    .into_any()
}

#[component]
fn PackageRow(app: InstalledApp, selected: RwSignal<Option<String>>) -> impl IntoView {
    let id = app.id.clone();
    let dom_id = format!("installed-row-{id}");
    let display_name = app.display_name.clone();
    let summary = if app.summary.trim().is_empty() {
        "No description was provided by the package manager.".to_string()
    } else {
        app.summary.clone()
    };
    let version = match app.source {
        PackageSource::Flatpak => format!(
            "{} · {} · {}",
            app.version,
            app.installation.as_deref().unwrap_or_default(),
            app.id.rsplit('/').next().unwrap_or_default()
        ),
        PackageSource::Rpm => format!(
            "{} · {}",
            app.version,
            app.arch.as_deref().unwrap_or_default()
        ),
        _ => app.version.clone(),
    };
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
            id=dom_id
            class:is-selected=move || selected.get().as_deref() == Some(selected_id.as_str())
            aria-pressed=move || if selected.get().as_deref() == Some(pressed_id.as_str()) { "true" } else { "false" }
            on:click=move |_| {
                selected.set(Some(id.clone()));
                request_animation_frame(|| focus_element("installed-detail-close"));
            }
        >
            <AppIcon id=id.clone() label=display_name.clone() package_fallback=!app.is_app />
            <span class="package-main">
                <span class="package-title">{display_name}</span>
                <span class="package-summary">{summary}</span>
                <span class="package-meta">
                    <span class=badge_class(source)>{source_label(source)}</span>
                    {(app.protected || app.read_only).then(|| view! { <span class=safety_class title=safety_detail>{safety_label}</span> })}
                    {app.install_reason.map(|reason| view! {<span class="meta-item">{if reason==InstallReason::Explicit {"User installed"} else {"Automatic"}}</span>})}
                    {(app.launcher_missing && source == PackageSource::Rpm).then(||view!{<span class="meta-item">"Launcher missing"</span>})}
                    {(!version.is_empty()).then(|| view! { <span class="meta-item">{version}</span> })}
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
    let is_app = Scope::Apps.includes(&app);
    let local = source == PackageSource::Local;
    let launcher_only = Scope::Launchers.includes(&app);
    let leftover = Scope::Leftovers.includes(&app);
    let action = removal_label(&app);
    let blocked = action.is_none();
    let protected_reason = app.protected_reason.clone().unwrap_or_else(|| {
        if leftover {
            "These folders contain no application files. Stacer Plus leaves them untouched."
        } else if local && launcher_only && app.name == "/opt/ML AI Code/mlai-code" {
            "Only this broken launcher can move to Trash. The missing executable and its /opt folder stay in place."
        } else if local {
            "Stacer Plus could not verify that these files can be removed safely."
        } else {
            "Stacer Plus does not remove packages that the desktop, boot process or package manager depends on."
        }.to_string()
    });
    let hint = match source {
        PackageSource::Local if launcher_only => "Only the broken launcher moves to Trash. The folder in /opt stays in place.",
        PackageSource::Local if name.ends_with("/.local/zed.app/bin/zed") => "The Zed bundle, its launcher and any matching command link move to Trash. Projects and settings stay in place.",
        PackageSource::Local => "The AppImage and its launcher move to Trash. Your profile, settings and personal files stay in place.",
        PackageSource::Rpm => "Check affected packages before confirming removal. This may require administrator permission.",
        PackageSource::Flatpak if app.installation.as_deref() == Some("user") => "Runs as your user account; no administrator password is needed. Stacer Plus shows the exact command first.",
        _ => "Review the command before approving the administrator prompt.",
    };
    let app_for_remove = app.clone();
    let safety = stacer_plus_shared::UninstallSafety::for_app(&app);
    let safety_class = format!("safety-badge safety-badge--{}", safety.level);
    let safety_detail = safety.detail;
    let safety_label = safety.label;

    let version = if app.version.is_empty() {
        "Unknown".into()
    } else {
        app.version.clone()
    };
    let source_text = source_full_label(source, app.installation.as_deref());
    let repository = app
        .repository
        .clone()
        .unwrap_or_else(|| "Not reported".to_string());
    let category = app
        .category
        .clone()
        .unwrap_or_else(|| "Uncategorized".to_string());
    let arch = app
        .arch
        .clone()
        .unwrap_or_else(|| "Not reported".to_string());
    let runtime = app.runtime.clone();
    let installed_at = app
        .installed_at
        .map(|secs| format_timestamp(secs.saturating_mul(1000)))
        .unwrap_or_else(|| "Not reported".to_string());
    let size = format_size_optional(app.size_bytes);
    let id = app.id.clone();
    let blocked_label = if leftover {
        "Leftover directories only"
    } else if app.protected {
        "Protected"
    } else if local {
        "Removal unavailable"
    } else if app.read_only {
        "Read only"
    } else {
        "Unavailable"
    };

    view! {
        <button
            type="button"
            class="sheet-backdrop"
            aria-label="Close package details"
            tabindex="-1"
            on:click=move |_| close_details(selected)
        ></button>
        <aside class="detail-panel" aria-labelledby="installed-detail-title"
            on:keydown=move |ev: web_sys::KeyboardEvent| {
                if ev.key() == "Tab" && window().match_media("(max-width: 960px)").ok().flatten().is_some_and(|m| m.matches()) {
                    ev.prevent_default();
                    let close_focused = document().active_element().is_some_and(|e| e.id() == "installed-detail-close");
                    focus_element(if close_focused && action.is_some() { "installed-remove" } else { "installed-detail-close" });
                }
            }>
            <header class="detail-head">
                <AppIcon id=app.id.clone() label=display_name.clone() large=true package_fallback=!is_app />
                <div class="detail-title">
                    <h2 id="installed-detail-title">{display_name.clone()}</h2>
                    <p class="detail-pkg">{name.clone()}</p>
                </div>
                <button
                    type="button"
                    class="icon-btn"
                    id="installed-detail-close"
                    aria-label="Close package details"
                    on:click=move |_| close_details(selected)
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
                {(!launcher_only).then(||view! {<p class="detail-summary">{summary}</p>})}
                {app.launcher_missing.then(|| view! {<p class="detail-hint">{if local { "This desktop launcher points to an executable that is no longer on disk." } else { "A launcher listed by RPM is missing from disk." }}</p>})}

                {if leftover {
                    view! {
                        <div class="protected-note">
                            <Icon name="info" size=20 />
                            <div>
                                <strong>{blocked_label}</strong>
                                <p>{protected_reason}</p>
                            </div>
                        </div>
                    }
                    .into_any()
                } else if launcher_only {
                    view! {
                        <div class="protected-note">
                            <Icon name="info" size=20 />
                            <div><strong>"Launcher only · Executable missing"</strong><p>{protected_reason}</p></div>
                        </div>
                        {action.map(|label| view! {
                            <button
                                type="button"
                                id="installed-remove"
                                class="btn btn--danger btn--block"
                                on:click=move |_| state.pending.set(Some(PendingDialog::Remove(app_for_remove.clone())))
                            >
                                <Icon name="trash" size=18 />
                                {label}
                            </button>
                        })}
                    }.into_any()
                } else if blocked {
                    view! {
                        <div class="protected-note">
                            <Icon name="shield-check" size=20 />
                            <div>
                                <strong>{blocked_label}</strong>
                                <p>{protected_reason}</p>
                            </div>
                        </div>
                        <button type="button" class="btn btn--danger btn--block" disabled=true>
                            <Icon name="lock" size=18 />
                            {blocked_label}
                        </button>
                    }
                    .into_any()
                } else {
                    view! {
                        <button
                            type="button"
                            class="btn btn--danger btn--block"
                            id="installed-remove"
                            on:click=move |_| state.pending.set(Some(PendingDialog::Remove(app_for_remove.clone())))
                        >
                            <Icon name="trash" size=18 />
                            {action.unwrap_or("Unavailable")}
                        </button>
                    }
                    .into_any()
                }}

                {(!blocked).then(||view! {<p class="detail-hint">
                    <Icon name="lock" size=16 />
                    {hint}
                </p>})}

                {(!launcher_only).then(|| view! {<dl class="facts detail-facts">
                    <Fact label="Version" value=version />
                    <Fact label="Source" value=source_text />
                    {(source != PackageSource::Local).then(|| view! {
                        <Fact label=if source==PackageSource::Rpm {"Matching repos"} else {"Repository"} value=repository.clone() />
                    })}
                    {app.install_reason.map(|reason|view! {<Fact label="Install reason" value=if reason==InstallReason::Explicit {"Explicit (Zypper i+)".to_string()} else {"Automatic".to_string()} />})}
                    {(!app.aliases.is_empty()).then(||view!{<Fact label="Also launches" value=app.aliases.join(", ") />})}
                    <Fact label="Category" value=category />
                    <Fact label="Architecture" value=arch />
                    {runtime.map(|value| view! { <Fact label="Runtime" value=value /> })}
                    <Fact label="Installed" value=installed_at />
                    <Fact label="Disk size" value=size />
                    {(source == PackageSource::Local).then(|| view! {
                        <Fact label="Location" value=name.clone() mono=true />
                    })}
                    {(source != PackageSource::Local).then(|| view! {
                        <Fact label="Package id" value=id.clone() mono=true />
                    })}
                </dl>})}
            </div>
        </aside>
    }
    .into_any()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn record(source: PackageSource, name: &str, is_app: bool) -> InstalledApp {
        InstalledApp {
            id: format!("{}:{name}", source.key()),
            name: name.into(),
            display_name: name.into(),
            source,
            is_app,
            summary: String::new(),
            version: String::new(),
            arch: None,
            installation: None,
            repository: None,
            size_bytes: 0,
            installed_at: None,
            install_reason: None,
            aliases: vec![],
            launcher_missing: false,
            category: None,
            runtime: None,
            read_only: false,
            protected: false,
            protected_reason: None,
        }
    }

    #[test]
    fn local_leftovers_are_not_broken_launchers() {
        let mut leftover = record(PackageSource::Local, "/opt/ZCode", false);
        leftover.id = "local-residue:/opt/ZCode".into();
        leftover.read_only = true;
        assert!(!Scope::Launchers.includes(&leftover));
    }

    #[test]
    fn local_missing_target_never_counts_as_an_installed_app() {
        let mut launcher = record(PackageSource::Local, "/opt/missing", true);
        launcher.launcher_missing = true;
        assert!(Scope::Launchers.includes(&launcher));
        assert!(!Scope::Apps.includes(&launcher));
    }

    #[test]
    fn views_are_limited_to_the_selected_tab() {
        for (tab, key, expected) in [
            (Tab::System, "components", Scope::Components),
            (Tab::Rpm, "tools", Scope::Tools),
            (Tab::Flatpak, "runtimes", Scope::Runtimes),
            (Tab::Local, "leftovers", Scope::Leftovers),
            (Tab::Snap, "tools", Scope::Tools),
        ] {
            assert_eq!(scope_for(tab, key), Some(expected));
        }
        assert_eq!(scope_for(Tab::Flatpak, "launchers"), None);
        assert_eq!(scope_for(Tab::Local, "automatic"), None);
    }

    #[test]
    fn selector_choices_include_every_scope_declared_by_each_tab() {
        for (tab, expected) in [
            (
                Tab::System,
                ["all", "apps", "components", "protected"].as_slice(),
            ),
            (
                Tab::Rpm,
                ["all", "apps", "tools", "explicit", "automatic", "protected"].as_slice(),
            ),
            (Tab::Flatpak, ["all", "apps", "runtimes"].as_slice()),
            (
                Tab::Local,
                ["all", "apps", "launchers", "leftovers"].as_slice(),
            ),
            (Tab::Snap, ["all", "apps", "tools", "runtimes"].as_slice()),
        ] {
            let choices = view_choices(tab);
            assert_eq!(
                choices.iter().map(|(_, key, _)| *key).collect::<Vec<_>>(),
                expected
            );
        }
    }

    #[test]
    fn local_broken_launcher_has_a_specific_removal_label() {
        let mut launcher = record(PackageSource::Local, "/opt/example/missing", false);
        launcher.launcher_missing = true;
        assert_eq!(removal_label(&launcher), None);
        let mut launcher = record(PackageSource::Local, "/opt/ML AI Code/mlai-code", false);
        launcher.launcher_missing = true;
        assert_eq!(removal_label(&launcher), Some("Remove broken launcher"));
        launcher.read_only = true;
        assert_eq!(removal_label(&launcher), None);
        let mut residue = record(PackageSource::Local, "/opt/ZCode", false);
        residue.id = "local-residue:/opt/ZCode".into();
        assert_eq!(removal_label(&residue), None);
        residue.read_only = true;
        assert_eq!(removal_label(&residue), None);
    }

    #[test]
    fn local_actions_only_apply_to_verified_apps_and_missing_launchers() {
        let mut app = record(
            PackageSource::Local,
            "/home/example/Applications/Demo.AppImage",
            true,
        );
        assert_eq!(removal_label(&app), Some("Move to Trash"));
        app.protected = true;
        assert_eq!(removal_label(&app), None);
        app.protected = false;
        app.read_only = true;
        assert_eq!(removal_label(&app), None);
        assert_eq!(
            removal_label(&record(PackageSource::Local, "/opt/ZCode/zcode", true)),
            None
        );
        assert_eq!(
            removal_label(&record(PackageSource::Local, "/home/example/unknown", true)),
            None
        );
        assert_eq!(
            removal_label(&record(
                PackageSource::Local,
                "/home/example/.local/zed.app/bin/zed",
                true
            )),
            Some("Move to Trash")
        );
        assert_eq!(
            removal_label(&record(PackageSource::Rpm, "git", false)),
            Some("Uninstall")
        );
    }

    #[test]
    fn missing_executables_sort_after_installed_local_apps() {
        let mut missing = record(PackageSource::Local, "/opt/absent", true);
        missing.launcher_missing = true;
        missing.size_bytes = 200;
        let mut app = record(PackageSource::Local, "/opt/present", true);
        app.size_bytes = 100;
        let items = [missing, app];
        assert_eq!(
            filtered_indices(&items, Tab::Local, Scope::All, "", SortMode::Size),
            [1, 0]
        );
        assert_eq!(
            filtered_indices(&items, Tab::Local, Scope::All, "", SortMode::AppsFirst),
            [1, 0]
        );
    }

    #[test]
    fn automatic_tools_stay_in_rpm_and_system_apps_retain_their_source() {
        let mut tool = record(PackageSource::Rpm, "git", false);
        tool.install_reason = Some(InstallReason::Automatic);
        let mut dependency = record(PackageSource::Rpm, "library", false);
        dependency.category = Some("System dependency".into());
        let desktop = record(PackageSource::Rpm, "nautilus", true);
        let items = [tool, dependency, desktop];
        let rows = |tab, scope| filtered_indices(&items, tab, scope, "", SortMode::Name);
        assert_eq!(rows(Tab::System, Scope::All), [1, 2]);
        assert_eq!(rows(Tab::System, Scope::Apps), [2]);
        assert_eq!(rows(Tab::Rpm, Scope::Automatic), [0]);
        assert_eq!(items[2].source, PackageSource::Rpm);
    }

    #[test]
    fn largest_first_groups_flatpak_apps_before_larger_runtimes() {
        let mut items = [
            record(PackageSource::Flatpak, "SDK", false),
            record(PackageSource::Flatpak, "Editor", true),
            record(PackageSource::Flatpak, "Browser", true),
            record(PackageSource::Flatpak, "Extension", false),
            record(PackageSource::Local, "Editor", true),
        ];
        for (item, bytes) in items.iter_mut().zip([300, 10, 20, 400, 500]) {
            item.size_bytes = bytes;
        }
        items[1].aliases.push("Writer".into());
        let rows =
            |scope, query| filtered_indices(&items, Tab::Flatpak, scope, query, SortMode::Size);
        assert_eq!(rows(Scope::All, ""), [2, 1, 3, 0]);
        assert_eq!(rows(Scope::Runtimes, ""), [3, 0]);
        assert_eq!(rows(Scope::Apps, " WRITER "), [1]);
        assert!(rows(Scope::Runtimes, "editor").is_empty());
    }
}
