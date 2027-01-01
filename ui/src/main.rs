mod bridge;
mod components;
mod dialogs;
mod format;
mod icons;
mod screens;
mod state;

use leptos::prelude::*;
use state::{AppState, HelpKind, Load, Route, Theme, ToastTone};

use crate::dialogs::{ClearActivityDialog, HelpDialog, OperationDialog};
use crate::icons::{Icon, Logo};
use crate::screens::{
    ActivityScreen, CleanerScreen, InstalledScreen, OverviewScreen, ProcessesScreen,
    ResourcesScreen, ServicesScreen, SnapshotsScreen, StartupScreen, UpdatesScreen,
};

fn main() {
    console_error_panic_hook::set_once();
    let state = AppState::new();
    leptos::mount::mount_to_body(move || {
        view! { <AppShell state /> }
    });
    state.bootstrap();
    install_bridge(state);
    install_keyboard(state);
}

#[component]
fn AppShell(state: AppState) -> impl IntoView {
    view! {
        <div class="app-shell">
            <a class="skip-link" href="#main-content">"Skip to content"</a>
            <Sidebar state />
            <main id="main-content" class="main" tabindex="-1">
                {move || match state.route.get() {
                    Route::Dashboard => view! { <OverviewScreen state /> }.into_any(),
                    Route::Cleaner => view! { <CleanerScreen state /> }.into_any(),
                    Route::Startup => view! { <StartupScreen state /> }.into_any(),
                    Route::Services => view! { <ServicesScreen state /> }.into_any(),
                    Route::Processes => view! { <ProcessesScreen state /> }.into_any(),
                    Route::Resources => view! { <ResourcesScreen state /> }.into_any(),
                    Route::Installed => view! { <InstalledScreen state /> }.into_any(),
                    Route::Updates => view! { <UpdatesScreen state /> }.into_any(),
                    Route::Snapshots => view! { <SnapshotsScreen state /> }.into_any(),
                    Route::Activity => view! { <ActivityScreen state /> }.into_any(),
                }}
            </main>
            <ToastHost state />
        </div>
        <OperationDialog state />
        <HelpDialog state />
        <ClearActivityDialog state />
    }
}

#[component]
fn Sidebar(state: AppState) -> impl IntoView {
    let items = [
        (
            Route::Dashboard,
            "gauge",
            "Dashboard",
            "System pulse and health",
        ),
        (
            Route::Cleaner,
            "spark",
            "System Cleaner",
            "Caches, trash and RAM",
        ),
        (
            Route::Startup,
            "rocket",
            "Startup Apps",
            "Programs that run at login",
        ),
        (
            Route::Services,
            "settings",
            "Services",
            "Start, stop and enable units",
        ),
        (
            Route::Processes,
            "activity",
            "Processes",
            "Running programs and resource use",
        ),
        (
            Route::Resources,
            "cpu",
            "Resources",
            "Live CPU, memory, disk and network",
        ),
        (
            Route::Installed,
            "package",
            "Installed",
            "Apps and packages",
        ),
        (
            Route::Updates,
            "download",
            "Updates",
            "Packages and mirrors",
        ),
        (
            Route::Snapshots,
            "history",
            "Snapshots",
            "Roll back with Snapper",
        ),
        (Route::Activity, "history", "Activity", "Recent operations"),
    ];
    view! {
        <aside class="sidebar">
            <div class="sidebar-brand">
                <Logo class="logo logo--sm" />
                <div class="sidebar-brand-text">
                    <span class="sidebar-name">"Stacer Plus"</span>
                    <span class="sidebar-sub">"System optimizer"</span>
                </div>
            </div>
            <nav class="sidebar-nav" aria-label="Main navigation">
                {items
                    .into_iter()
                    .map(|(route, icon, label, hint)| {
                        view! {
                            <NavButton
                                state
                                route
                                icon
                                label
                                hint
                            />
                        }
                    })
                    .collect::<Vec<_>>()}
            </nav>
            <div class="sidebar-foot">
                <button
                    type="button"
                    class="btn btn--ghost"
                    on:click=move |_| state.toggle_theme()
                >
                    <span class="sidebar-theme-icon">
                        {move || if state.theme.get() == Theme::Light {
                            view! { <Icon name="moon" size=18 /> }.into_any()
                        } else {
                            view! { <Icon name="sun" size=18 /> }.into_any()
                        }}
                    </span>
                    {move || if state.theme.get() == Theme::Light {
                        "Dark"
                    } else {
                        "Light"
                    }}
                </button>
                <button
                    type="button"
                    class="btn btn--ghost"
                    on:click=move |_| state.help.set(Some(HelpKind::Shortcuts))
                >
                    <Icon name="keyboard" size=18 />
                    "Shortcuts"
                </button>
            </div>
        </aside>
    }
}

#[component]
fn NavButton(
    state: AppState,
    route: Route,
    icon: &'static str,
    label: &'static str,
    hint: &'static str,
) -> impl IntoView {
    view! {
        <button
            type="button"
            class="nav-btn"
            class:is-active=move || state.route.get() == route
            aria-current=move || if state.route.get() == route { "page" } else { "" }
            on:click=move |_| state.navigate(route)
        >
            <Icon name=icon size=20 />
            <span class="nav-btn-text">
                <span class="nav-btn-label">{label}</span>
                <span class="nav-btn-hint">{hint}</span>
            </span>
            {move || {
                let count = match state.updates.get() {
                    Load::Ready(p) if !p.items.is_empty() => Some(p.items.len()),
                    _ => None,
                };
                match (route, count) {
                    (Route::Updates, Some(n)) => {
                        view! { <span class="count-pill">{n}</span> }.into_any()
                    }
                    _ => ().into_any(),
                }
            }}
        </button>
    }
}

#[component]
fn ToastHost(state: AppState) -> impl IntoView {
    view! {
        <div class="toast-host" aria-live="polite">
            {move || match state.toast.get() {
                Some(toast) => {
                    let tone = toast.tone.as_str();
                    let icon = match toast.tone {
                        ToastTone::Success => "check",
                        ToastTone::Error => "alert",
                        ToastTone::Info => "info",
                    };
                    view! {
                        <div class=format!("toast toast--{tone}") role="status">
                            <Icon name=icon size=18 />
                            <span class="toast-text">{toast.message.clone()}</span>
                            <button
                                type="button"
                                class="icon-btn"
                                aria-label="Dismiss notification"
                                on:click=move |_| state.toast.set(None)
                            >
                                <Icon name="x" size=14 />
                            </button>
                        </div>
                    }
                        .into_any()
                }
                None => ().into_any(),
            }}
        </div>
    }
}

fn install_bridge(state: AppState) {
    bridge::install_bridge(move |channel, payload| match channel.as_str() {
        "navigate" => {
            if let Some(route) = Route::from_key(payload.as_str()) {
                state.navigate(route);
            }
        }
        "refresh" => state.load_all(true),
        "help" => match payload.as_str() {
            "about" => state.help.set(Some(HelpKind::About)),
            _ => state.help.set(Some(HelpKind::Shortcuts)),
        },
        "close-blocked" => state.toast(
            "An operation is still running. Please wait for it to finish.",
            ToastTone::Info,
        ),
        _ => {}
    });
}

fn install_keyboard(state: AppState) {
    use wasm_bindgen::prelude::*;
    use wasm_bindgen::JsCast;

    let handler = Closure::<dyn FnMut(_)>::new(move |event: web_sys::KeyboardEvent| {
        let key = event.key();
        let in_text_field = event
            .target()
            .and_then(|t| t.dyn_into::<web_sys::HtmlElement>().ok())
            .map(|el| {
                matches!(
                    el.tag_name().to_lowercase().as_str(),
                    "input" | "textarea" | "select"
                )
            })
            .unwrap_or(false);

        let mut handled = true;
        if event.alt_key() {
            match key.as_str() {
                "1" => state.navigate(Route::Dashboard),
                "2" => state.navigate(Route::Cleaner),
                "3" => state.navigate(Route::Startup),
                "4" => state.navigate(Route::Services),
                "5" => state.navigate(Route::Processes),
                "6" => state.navigate(Route::Resources),
                "7" => state.navigate(Route::Installed),
                "8" => state.navigate(Route::Updates),
                "9" => state.navigate(Route::Activity),
                _ => handled = false,
            }
        } else if event.ctrl_key() && key == "r" {
            state.load_all(true);
        } else if event.ctrl_key() && (key == "/" || key == "?") {
            state.help.set(Some(HelpKind::Shortcuts));
        } else if key == "/" && !in_text_field {
            state.navigate(Route::Installed);
            screens::focus_installed_search();
        } else if key == "?" && !in_text_field {
            state.help.set(Some(HelpKind::Shortcuts));
        } else {
            handled = false;
        }

        if handled {
            event.prevent_default();
        }
    });

    if let Some(window) = web_sys::window() {
        let _ =
            window.add_event_listener_with_callback("keydown", handler.as_ref().unchecked_ref());
    }
    handler.forget();
}
