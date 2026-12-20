use std::cell::Cell;
use std::rc::Rc;

use gloo_timers::future::TimeoutFuture;
use leptos::html;
use leptos::prelude::*;
use leptos::task::spawn_local;
use serde::Serialize;
use stacer_plus_shared::{
    OperationResult, PackageSource, RefreshRequest, RemoveRequest, SnapshotRequest, UpdateRequest,
};
use wasm_bindgen::JsValue;

use crate::bridge;
use crate::components::Spinner;
use crate::format::now_ms;
use crate::icons::{Icon, Logo};
use crate::state::{fetch_operation_log, AppState, HelpKind, Load, PendingDialog, ToastTone};

#[derive(Serialize)]
struct RequestArgs<T> {
    request: T,
}

#[derive(Clone, PartialEq)]
enum Phase {
    Idle,
    Running,
    Done(OperationResult),
    Failed {
        message: String,
        result: Option<OperationResult>,
    },
}

fn dialog_ref(dialog: &NodeRef<html::Dialog>) -> Option<web_sys::HtmlDialogElement> {
    dialog.get()
}

fn pending_title(pending: &PendingDialog) -> String {
    match pending {
        PendingDialog::Remove(app) => format!("Uninstall {}?", app.display_name),
        PendingDialog::Update { source, count } => match source {
            PackageSource::Rpm => format!("Install {} RPM updates?", crate::format::pluralize(*count, "pending update", "pending updates")),
            PackageSource::Flatpak => format!("Update {}?", crate::format::pluralize(*count, "Flatpak app", "Flatpak apps")),
            PackageSource::Snap => format!("Refresh {}?", crate::format::pluralize(*count, "snap", "snaps")),
        },
        PendingDialog::Refresh => "Refresh repository metadata?".to_string(),
        PendingDialog::Rollback(snapshot) => format!("Roll back to snapshot #{}?", snapshot.id),
    }
}

fn icon_for(pending: &PendingDialog) -> &'static str {
    match pending {
        PendingDialog::Remove(_) => "trash",
        PendingDialog::Update { .. } => "download",
        PendingDialog::Refresh => "refresh",
        PendingDialog::Rollback(_) => "history",
    }
}

fn confirm_label(pending: &PendingDialog) -> &'static str {
    match pending {
        PendingDialog::Remove(_) => "Uninstall",
        PendingDialog::Update { source, .. } => match source {
            PackageSource::Rpm => "Install updates",
            PackageSource::Flatpak => "Update Flatpak apps",
            PackageSource::Snap => "Refresh snaps",
        },
        PendingDialog::Refresh => "Refresh repositories",
        PendingDialog::Rollback(_) => "Roll back",
    }
}

fn needs_admin(pending: &PendingDialog) -> bool {
    match pending {
        PendingDialog::Remove(app) => match app.source {
            PackageSource::Flatpak => app.installation.as_deref() != Some("user"),
            PackageSource::Rpm | PackageSource::Snap => true,
        },
        PendingDialog::Update { source, .. } => match source {
            PackageSource::Flatpak | PackageSource::Rpm | PackageSource::Snap => true,
        },
        PendingDialog::Refresh => true,
        PendingDialog::Rollback(_) => true,
    }
}

fn command_preview(pending: &PendingDialog, remove_unused_deps: bool, delete_data: bool) -> String {
    match pending {
        PendingDialog::Remove(app) => match app.source {
            PackageSource::Rpm => {
                let mut command = String::from("pkexec zypper --non-interactive remove");
                if remove_unused_deps {
                    command.push_str(" --clean-deps");
                }
                command.push(' ');
                command.push_str(&app.name);
                command
            }
            PackageSource::Flatpak => {
                let scope = app.installation.as_deref().unwrap_or("system");
                let mut command = if scope == "user" {
                    String::from("flatpak uninstall --noninteractive --user")
                } else {
                    String::from("pkexec flatpak uninstall --noninteractive --system")
                };
                if delete_data {
                    command.push_str(" --delete-data");
                }
                command.push(' ');
                command.push_str(&app.name);
                command
            }
            PackageSource::Snap => format!("pkexec snap remove {}", app.name),
        },
        PendingDialog::Update { source, .. } => match source {
            PackageSource::Rpm => {
                "pkexec zypper --non-interactive --auto-agree-with-licenses update".to_string()
            }
            PackageSource::Flatpak => {
                "pkexec flatpak update --noninteractive --system\nflatpak update --noninteractive --user".to_string()
            }
            PackageSource::Snap => "pkexec snap refresh".to_string(),
        },
        PendingDialog::Refresh => "pkexec zypper --non-interactive refresh".to_string(),
        PendingDialog::Rollback(snapshot) => format!("pkexec snapper rollback {}", snapshot.id),
    }
}

fn start_operation(
    state: AppState,
    phase: RwSignal<Phase>,
    logs: RwSignal<Vec<String>>,
    pending: PendingDialog,
    remove_unused_deps: bool,
    delete_data: bool,
) {
    let operation_id = format!(
        "op-{:x}-{:x}",
        now_ms() as u64,
        (js_sys::Math::random() * 1_000_000_000.0) as u64
    );

    let (command, payload): (&'static str, JsValue) = match &pending {
        PendingDialog::Remove(app) => {
            let request = RemoveRequest {
                operation_id: operation_id.clone(),
                id: app.id.clone(),
                remove_unused_deps,
                delete_data,
            };
            let args = bridge::args(&RequestArgs { request });
            ("remove_app", args)
        }
        PendingDialog::Update { source, .. } => {
            let request = UpdateRequest {
                operation_id: operation_id.clone(),
                source: *source,
            };
            let args = bridge::args(&RequestArgs { request });
            ("apply_updates", args)
        }
        PendingDialog::Refresh => {
            let request = RefreshRequest {
                operation_id: operation_id.clone(),
            };
            let args = bridge::args(&RequestArgs { request });
            ("refresh_repositories", args)
        }
        PendingDialog::Rollback(snapshot) => {
            let request = SnapshotRequest {
                operation_id: operation_id.clone(),
                id: snapshot.id,
            };
            let args = bridge::args(&RequestArgs { request });
            ("rollback_snapshot", args)
        }
    };

    phase.set(Phase::Running);
    logs.set(Vec::new());

    let stop = Rc::new(Cell::new(false));
    let poll_stop = stop.clone();
    let poll_id = operation_id.clone();
    spawn_local(async move {
        loop {
            TimeoutFuture::new(320).await;
            if poll_stop.get() {
                break;
            }
            if let Ok(log) = fetch_operation_log().await {
                if log.operation_id.as_deref() == Some(poll_id.as_str())
                    && logs.get_untracked() != log.lines
                {
                    logs.set(log.lines);
                }
            }
        }
    });

    let done_stop = stop.clone();
    spawn_local(async move {
        let result = bridge::call::<OperationResult>(command, payload).await;
        done_stop.set(true);
        match result {
            Ok(result) => {
                logs.set(result.log.clone());
                if result.success {
                    phase.set(Phase::Done(result));
                } else {
                    let message = result.summary.clone();
                    phase.set(Phase::Failed {
                        message,
                        result: Some(result),
                    });
                }
                state.load_all(false);
            }
            Err(error) => {
                phase.set(Phase::Failed {
                    message: error.message,
                    result: None,
                });
            }
        }
    });
}

fn log_block(logs: RwSignal<Vec<String>>) -> AnyView {
    view! {
        <div class="dialog-log">
            {move || {
                let lines = logs.get();
                if lines.is_empty() {
                    view! { <p class="log-empty">"Waiting for output…"</p> }.into_any()
                } else {
                    view! { <pre class="log" tabindex="0">{lines.join("\n")}</pre> }.into_any()
                }
            }}
        </div>
    }
    .into_any()
}

#[component]
pub fn OperationDialog(state: AppState) -> impl IntoView {
    let dialog: NodeRef<html::Dialog> = NodeRef::new();
    let phase = RwSignal::new(Phase::Idle);
    let logs = RwSignal::new(Vec::<String>::new());
    let remove_unused_deps = RwSignal::new(false);
    let delete_data = RwSignal::new(false);
    let was_open = StoredValue::new(false);

    Effect::new(move |_| {
        let pending = state.pending.get();
        let is_open = was_open.get_value();
        match pending {
            Some(_) if !is_open => {
                phase.set(Phase::Idle);
                logs.set(Vec::new());
                remove_unused_deps.set(false);
                delete_data.set(false);
                if let Some(el) = dialog_ref(&dialog) {
                    if !el.open() {
                        let _ = el.show_modal();
                    }
                }
                was_open.set_value(true);
            }
            None if is_open => {
                if let Some(el) = dialog_ref(&dialog) {
                    if el.open() {
                        el.close();
                    }
                }
                was_open.set_value(false);
                phase.set(Phase::Idle);
                logs.set(Vec::new());
            }
            _ => {}
        }
    });

    let on_confirm = move |_| {
        if let Some(pending) = state.pending.get_untracked() {
            start_operation(
                state,
                phase,
                logs,
                pending,
                remove_unused_deps.get_untracked(),
                delete_data.get_untracked(),
            );
        }
    };

    view! {
        <dialog
            node_ref=dialog
            class="dialog"
            aria-labelledby="operation-dialog-title"
            on:cancel=move |ev: leptos::ev::Event| {
                if matches!(phase.get_untracked(), Phase::Running) {
                    ev.prevent_default();
                } else {
                    state.pending.set(None);
                }
            }
            on:close=move |_| {
                if !matches!(phase.get_untracked(), Phase::Running)
                    && state.pending.get_untracked().is_some()
                {
                    state.pending.set(None);
                }
            }
            on:click=move |ev| {
                let on_backdrop = ev
                    .target()
                    .and_then(|target| {
            use wasm_bindgen::JsCast;
            target.dyn_into::<web_sys::HtmlDialogElement>().ok()
        })
                    .is_some();
                if on_backdrop && !matches!(phase.get_untracked(), Phase::Running) {
                    state.pending.set(None);
                }
            }
        >
            <div class="dialog-card">
                {move || {
                    let Some(pending) = state.pending.get() else {
                        return view! { <span></span> }.into_any();
                    };
                    let current = phase.get();
                    match current {
                        Phase::Idle => idle_view(
                            state,
                            remove_unused_deps,
                            delete_data,
                            pending,
                            on_confirm,
                        )
                        .into_any(),
                        Phase::Running => running_view(&pending, logs).into_any(),
                        Phase::Done(result) => {
                            done_view(state, dialog, &result, logs).into_any()
                        }
                        Phase::Failed { message, result } => {
                            failed_view(state, logs, pending, message, result, on_confirm)
                                .into_any()
                        }
                    }
                }}
            </div>
        </dialog>
    }
}

fn idle_view(
    state: AppState,
    remove_unused_deps: RwSignal<bool>,
    delete_data: RwSignal<bool>,
    pending: PendingDialog,
    on_confirm: impl Fn(leptos::ev::MouseEvent) + Copy + 'static,
) -> AnyView {
    let title = pending_title(&pending);
    let icon = icon_for(&pending);
    let label = confirm_label(&pending);
    let is_remove = matches!(pending, PendingDialog::Remove(_));
    let admin = needs_admin(&pending);

    let description = match &pending {
        PendingDialog::Remove(app) => format!(
            "This removes the {} package {} and the files it owns. To bring it back later, run {} {} in a terminal.",
            app.source.label(),
            app.name,
            app.source.install_hint(),
            app.name
        ),
        PendingDialog::Update { source, count } => match source {
            PackageSource::Rpm => format!(
                "Stacer Plus runs zypper update, which installs the {} listed on the Updates screen.",
                crate::format::pluralize(*count, "pending RPM update", "pending RPM updates")
            ),
            PackageSource::Flatpak => format!(
                "Stacer Plus runs flatpak update for the system installation, and for your user installation if it also has {}.",
                crate::format::pluralize(*count, "pending update", "pending updates")
            ),
            PackageSource::Snap => format!(
                "Stacer Plus runs snap refresh, which installs the {}.",
                crate::format::pluralize(*count, "pending snap update", "pending snap updates")
            ),
        },
        PendingDialog::Refresh => {
            "Stacer Plus runs zypper refresh so the next update check sees the newest repository metadata. Installed packages are not changed.".to_string()
        }
        PendingDialog::Rollback(snapshot) => format!(
            "Stacer Plus runs snapper rollback {} on the root configuration. The current system state is saved as a snapshot and the next boot starts from snapshot #{}. Reboot to apply the change.",
            snapshot.id, snapshot.id
        ),
    };

    let options = match &pending {
        PendingDialog::Remove(app) => match app.source {
            PackageSource::Rpm => view! {
                <label class="check">
                    <input
                        type="checkbox"
                        prop:checked=move || remove_unused_deps.get()
                        on:change=move |ev| remove_unused_deps.set(event_target_checked(&ev))
                    />
                    <span class="check-body">
                        <span class="check-title">"Also remove unused dependencies"</span>
                        <span class="check-help">"Adds --clean-deps so libraries nothing else needs are removed too."</span>
                    </span>
                </label>
            }
            .into_any(),
            PackageSource::Flatpak => view! {
                <label class="check">
                    <input
                        type="checkbox"
                        prop:checked=move || delete_data.get()
                        on:change=move |ev| delete_data.set(event_target_checked(&ev))
                    />
                    <span class="check-body">
                        <span class="check-title">"Delete app data"</span>
                        <span class="check-help">"Also deletes this app's settings and saved data. This cannot be undone."</span>
                    </span>
                </label>
            }
            .into_any(),
            PackageSource::Snap => view! { <span></span> }.into_any(),
        },
        _ => view! { <span></span> }.into_any(),
    };

    let rpm_upgrade_note = matches!(
        pending,
        PendingDialog::Update {
            source: PackageSource::Rpm,
            ..
        }
    );

    view! {
        <header class="dialog-head">
            <span class="dialog-icon dialog-icon--danger-soft"><Icon name=icon size=22 /></span>
            <h2 id="operation-dialog-title">{title}</h2>
        </header>
        <div class="dialog-body">
            <p class="dialog-lead">{description}</p>
            {options}
            {rpm_upgrade_note.then(|| view! {
                <p class="dialog-note">
                    <Icon name="info" size=18 />
                    <span>"A full Tumbleweed snapshot upgrade is separate: run "<code>"sudo zypper dup"</code>" in a terminal when you want it."</span>
                </p>
            })}
            <div class="command-block">
                <span class="field-label">"Command Stacer Plus will run"</span>
                <pre class="command-preview"><code>{move || command_preview(&pending, remove_unused_deps.get(), delete_data.get())}</code></pre>
            </div>
            {if admin {
                view! {
                    <p class="dialog-note">
                        <Icon name="lock" size=18 />
                        <span>"openSUSE will ask for an administrator password in a system dialog before the command runs."</span>
                    </p>
                }.into_any()
            } else {
                view! {
                    <p class="dialog-note">
                        <Icon name="info" size=18 />
                        <span>"This runs as your user account. No administrator password is needed."</span>
                    </p>
                }.into_any()
            }}
        </div>
        <footer class="dialog-foot">
            <button type="button" class="btn btn--ghost" autofocus=true on:click=move |_| state.pending.set(None)>
                "Cancel"
            </button>
            <button
                type="button"
                class=if is_remove { "btn btn--danger" } else { "btn btn--primary" }
                on:click=move |ev| on_confirm(ev)
            >
                <Icon name=icon size=18 />
                {label}
            </button>
        </footer>
    }
    .into_any()
}

fn running_view(pending: &PendingDialog, logs: RwSignal<Vec<String>>) -> AnyView {
    let title = pending_title(pending);
    view! {
        <header class="dialog-head dialog-head--plain">
            <Spinner class="spinner--lg" />
            <h2 id="operation-dialog-title">{title}</h2>
        </header>
        <div class="dialog-body">
            <p class="dialog-lead">"Running the command… You may be asked for an administrator password."</p>
            <p class="dialog-hint">"Keep Stacer Plus open until it finishes."</p>
            {log_block(logs)}
        </div>
        <footer class="dialog-foot">
            <span class="dialog-progress-note"><Spinner /> "Working…"</span>
        </footer>
    }
    .into_any()
}

fn done_view(
    state: AppState,
    dialog: NodeRef<html::Dialog>,
    result: &OperationResult,
    logs: RwSignal<Vec<String>>,
) -> AnyView {
    let title = result.title.clone();
    let summary = result.summary.clone();
    let duration = crate::format::format_duration_ms(result.duration_ms);
    view! {
        <header class="dialog-head dialog-head--plain">
            <span class="dialog-icon dialog-icon--ok"><Icon name="check" size=22 /></span>
            <h2 id="operation-dialog-title">{title}</h2>
        </header>
        <div class="dialog-body">
            <p class="dialog-lead">{summary}</p>
            <p class="dialog-hint">"Finished in " {duration} " · recorded in Activity."</p>
            {log_block(logs)}
        </div>
        <footer class="dialog-foot">
            <button type="button" class="btn btn--primary" autofocus=true on:click=move |_| {
                if let Some(el) = dialog_ref(&dialog) {
                    el.close();
                } else {
                    state.pending.set(None);
                }
            }>
                "Close"
            </button>
        </footer>
    }
    .into_any()
}

fn failed_view(
    state: AppState,
    logs: RwSignal<Vec<String>>,
    pending: PendingDialog,
    message: String,
    result: Option<OperationResult>,
    on_confirm: impl Fn(leptos::ev::MouseEvent) + Copy + 'static,
) -> AnyView {
    let title = result
        .as_ref()
        .map(|result| result.title.clone())
        .unwrap_or_else(|| pending_title(&pending));
    view! {
        <header class="dialog-head dialog-head--plain">
            <span class="dialog-icon dialog-icon--error"><Icon name="alert" size=22 /></span>
            <h2 id="operation-dialog-title">{title}</h2>
        </header>
        <div class="dialog-body">
            <p class="dialog-lead">{message}</p>
            {log_block(logs)}
        </div>
        <footer class="dialog-foot">
            <button type="button" class="btn btn--ghost" autofocus=true on:click=move |_| state.pending.set(None)>
                "Close"
            </button>
            <button type="button" class="btn btn--primary" on:click=move |ev| on_confirm(ev)>
                <Icon name="refresh" size=18 />
                "Try again"
            </button>
        </footer>
    }
    .into_any()
}

#[component]
pub fn HelpDialog(state: AppState) -> impl IntoView {
    let dialog: NodeRef<html::Dialog> = NodeRef::new();
    let was_open = StoredValue::new(false);

    Effect::new(move |_| {
        let help = state.help.get();
        let is_open = was_open.get_value();
        match help {
            Some(_) if !is_open => {
                if let Some(el) = dialog_ref(&dialog) {
                    if !el.open() {
                        let _ = el.show_modal();
                    }
                }
                was_open.set_value(true);
            }
            None if is_open => {
                if let Some(el) = dialog_ref(&dialog) {
                    if el.open() {
                        el.close();
                    }
                }
                was_open.set_value(false);
            }
            _ => {}
        }
    });

    const SHORTCUTS: [(&str, &str, &str); 14] = [
        ("Ctrl+R", "Refresh", "Reload system details, packages and updates"),
        ("Alt+1", "Dashboard", "Open the system pulse"),
        ("Alt+2", "System Cleaner", "Find and remove reclaimable files"),
        ("Alt+3", "Startup Apps", "Manage programs that launch at login"),
        ("Alt+4", "Services", "Start, stop and enable systemd units"),
        ("Alt+5", "Processes", "See and end running processes"),
        ("Alt+6", "Resources", "Watch live CPU, memory, disk and network use"),
        ("Alt+7", "Installed software", "Browse and search installed packages"),
        ("Alt+8", "Updates", "See pending package updates"),
        ("Alt+9", "Activity", "Review every change Stacer Plus made"),
        ("/", "Search", "Jump to the search box on Installed software"),
        ("Ctrl+/ or ?", "Shortcuts", "Show this list"),
        ("F1", "About", "About Stacer Plus"),
        ("Ctrl+Q", "Quit", "Close Stacer Plus"),
    ];

    view! {
        <dialog
            node_ref=dialog
            class="dialog dialog--help"
            aria-labelledby="help-dialog-title"
            on:cancel=move |_: leptos::ev::Event| state.help.set(None)
            on:close=move |_| {
                if state.help.get_untracked().is_some() {
                    state.help.set(None);
                }
            }
            on:click=move |ev| {
                let on_backdrop = ev
                    .target()
                    .and_then(|target| {
            use wasm_bindgen::JsCast;
            target.dyn_into::<web_sys::HtmlDialogElement>().ok()
        })
                    .is_some();
                if on_backdrop {
                    state.help.set(None);
                }
            }
        >
            <div class="dialog-card">
                {move || match state.help.get() {
                    Some(HelpKind::About) => view! {
                        <header class="dialog-head dialog-head--plain">
                            <span class="dialog-icon dialog-icon--brand"><Logo class="logo logo--sm" /></span>
                            <h2 id="help-dialog-title">"About Stacer Plus"</h2>
                        </header>
                        <div class="dialog-body about-body">
                            <p class="about-name">"Stacer Plus"</p>
                            <p class="about-version">"Version 1.2.2 · openSUSE system optimizer"</p>
                            <p class="dialog-lead">
                                "A calm system optimizer, cleaner and app manager for openSUSE Tumbleweed with GNOME. Watch live resources, clean caches and logs, manage startup apps, services and processes, and review installed packages and updates in one place."
                            </p>
                            <ul class="about-list">
                                <li><Icon name="shield-check" size=18 /><span>"Runs entirely on this computer with Rust, Tauri 2 and Leptos. No remote content, no shell plugin."</span></li>
                                <li><Icon name="lock" size=18 /><span>"Every system change is shown first as the exact command and runs through pkexec."</span></li>
                                <li><Icon name="package" size=18 /><span>"Works with zypper (RPM), Flatpak and Snap. Protected system packages cannot be removed."</span></li>
                            </ul>
                        </div>
                        <footer class="dialog-foot">
                            <button type="button" class="btn btn--primary" autofocus=true on:click=move |_| state.help.set(None)>
                                "Close"
                            </button>
                        </footer>
                    }.into_any(),
                    Some(HelpKind::Shortcuts) | None => view! {
                        <header class="dialog-head dialog-head--plain">
                            <span class="dialog-icon dialog-icon--neutral"><Icon name="keyboard" size=22 /></span>
                            <h2 id="help-dialog-title">"Keyboard shortcuts"</h2>
                            <button type="button" class="icon-btn dialog-x" aria-label="Close shortcuts" on:click=move |_| state.help.set(None)>
                                <Icon name="x" size=20 />
                            </button>
                        </header>
                        <div class="dialog-body">
                            <dl class="shortcut-list">
                                {SHORTCUTS.iter().map(|(keys, name, detail)| view! {
                                    <div class="shortcut-row">
                                        <dt><kbd>{*keys}</kbd></dt>
                                        <dd>
                                            <span class="shortcut-name">{*name}</span>
                                            <span class="shortcut-detail">{*detail}</span>
                                        </dd>
                                    </div>
                                }).collect::<Vec<_>>()}
                            </dl>
                        </div>
                        <footer class="dialog-foot">
                            <button type="button" class="btn btn--primary" autofocus=true on:click=move |_| state.help.set(None)>
                                "Close"
                            </button>
                        </footer>
                    }.into_any(),
                }}
            </div>
        </dialog>
    }
}

#[component]
pub fn ClearActivityDialog(state: AppState) -> impl IntoView {
    let dialog: NodeRef<html::Dialog> = NodeRef::new();
    let busy = RwSignal::new(false);
    let error = RwSignal::new(Option::<String>::None);
    let was_open = StoredValue::new(false);

    Effect::new(move |_| {
        let confirm = state.clear_activity_confirm.get();
        let is_open = was_open.get_value();
        match confirm {
            true if !is_open => {
                error.set(None);
                busy.set(false);
                if let Some(el) = dialog_ref(&dialog) {
                    if !el.open() {
                        let _ = el.show_modal();
                    }
                }
                was_open.set_value(true);
            }
            false if is_open => {
                if let Some(el) = dialog_ref(&dialog) {
                    if el.open() {
                        el.close();
                    }
                }
                was_open.set_value(false);
                error.set(None);
            }
            _ => {}
        }
    });

    let confirm = move |_| {
        if busy.get_untracked() {
            return;
        }
        busy.set(true);
        error.set(None);
        spawn_local(async move {
            match bridge::call::<serde_json::Value>("clear_activity", bridge::empty_args()).await {
                Ok(_) => {
                    busy.set(false);
                    state.activity.set(Load::Ready(Vec::new()));
                    state.clear_activity_confirm.set(false);
                    state.toast("Activity history cleared.", ToastTone::Success);
                }
                Err(failure) => {
                    busy.set(false);
                    error.set(Some(failure.message));
                }
            }
        });
    };

    view! {
        <dialog
            node_ref=dialog
            class="dialog dialog--sm"
            aria-labelledby="clear-dialog-title"
            on:cancel=move |ev: leptos::ev::Event| {
                if busy.get_untracked() {
                    ev.prevent_default();
                } else {
                    state.clear_activity_confirm.set(false);
                }
            }
            on:close=move |_| {
                if !busy.get_untracked() && state.clear_activity_confirm.get_untracked() {
                    state.clear_activity_confirm.set(false);
                }
            }
            on:click=move |ev| {
                let on_backdrop = ev
                    .target()
                    .and_then(|target| {
            use wasm_bindgen::JsCast;
            target.dyn_into::<web_sys::HtmlDialogElement>().ok()
        })
                    .is_some();
                if on_backdrop && !busy.get_untracked() {
                    state.clear_activity_confirm.set(false);
                }
            }
        >
            <div class="dialog-card">
                <header class="dialog-head dialog-head--plain">
                    <span class="dialog-icon dialog-icon--danger-soft"><Icon name="history" size=22 /></span>
                    <h2 id="clear-dialog-title">"Clear activity history?"</h2>
                </header>
                <div class="dialog-body">
                    <p class="dialog-lead">
                        "This deletes Stacer Plus's local record of past uninstalls, updates and refreshes. Installed software is not affected."
                    </p>
                    {move || error.get().map(|message| view! {
                        <p class="inline-error" role="alert"><Icon name="alert" size=18 /><span>{message}</span></p>
                    })}
                </div>
                <footer class="dialog-foot">
                    <button type="button" class="btn btn--ghost" autofocus=true disabled=move || busy.get() on:click=move |_| state.clear_activity_confirm.set(false)>
                        "Cancel"
                    </button>
                    <button type="button" class="btn btn--danger" disabled=move || busy.get() on:click=confirm>
                        {move || if busy.get() { view! { <Spinner /> "Clearing…" }.into_any() } else { view! { <Icon name="trash" size=18 /> "Clear history" }.into_any() }}
                    </button>
                </footer>
            </div>
        </dialog>
    }
}
